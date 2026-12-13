use std::collections::{BTreeMap, VecDeque};

use crate::{
    error::{DomainError, DomainResult, ErrorKind, ValidationCode},
    migration::MigrationId,
    ports::CancellationToken,
    resource_lock::{
        ResourceLock, ResourceLockGuard, ResourceLockManager, WslcResourceKind, conflicts,
    },
    task::{
        CancellationKind, TASK_HISTORY_LIMIT, TaskHistory, TaskId, TaskKind, TaskProgress,
        TaskRecord, TaskState, TaskTarget,
    },
};

#[derive(Clone, Debug)]
pub struct TaskRequest {
    kind: TaskKind,
    target: TaskTarget,
    locks: Vec<ResourceLock>,
    parent_id: Option<TaskId>,
    migration_id: Option<MigrationId>,
}

impl TaskRequest {
    pub fn new(kind: TaskKind, target: TaskTarget) -> Self {
        Self {
            kind,
            target,
            locks: Vec::new(),
            parent_id: None,
            migration_id: None,
        }
    }

    pub fn with_locks(mut self, locks: impl IntoIterator<Item = ResourceLock>) -> Self {
        self.locks.extend(locks);
        self
    }

    pub fn with_parent(mut self, id: TaskId) -> Self {
        self.parent_id = Some(id);
        self
    }
    pub fn with_migration_transaction(mut self, id: MigrationId) -> Self {
        self.migration_id = Some(id);
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum TaskLane {
    WslDisk,
    Configuration,
    WslcTransfer(String),
    Elevation,
    AutoStartBatch,
    AutoStartChild(TaskId),
}

struct TaskEntry {
    record: TaskRecord,
    lane: TaskLane,
    locks: Vec<ResourceLock>,
    token: CancellationToken,
    guard: Option<ResourceLockGuard>,
    pending_result: Option<DomainResult<()>>,
}

pub struct TaskLaunch {
    id: TaskId,
    token: CancellationToken,
}

impl TaskLaunch {
    pub fn id(&self) -> TaskId {
        self.id
    }
    pub fn cancellation(&self) -> &CancellationToken {
        &self.token
    }
}

pub struct TaskEngine {
    locks: ResourceLockManager,
    next_id: u64,
    entries: BTreeMap<TaskId, TaskEntry>,
    history: VecDeque<TaskRecord>,
}

impl TaskEngine {
    pub fn new(locks: ResourceLockManager) -> Self {
        Self {
            locks,
            next_id: 1,
            entries: BTreeMap::new(),
            history: VecDeque::new(),
        }
    }

    pub fn submit(&mut self, request: TaskRequest, now: u64) -> DomainResult<TaskId> {
        if request.migration_id.is_some() && request.kind != TaskKind::DistroMigration {
            return Err(invalid_task());
        }
        let lane = self.lane(&request)?;
        let mut locks = request.locks;
        match (&lane, &request.target) {
            (TaskLane::WslDisk | TaskLane::AutoStartChild(_), TaskTarget::WslDistro(name)) => {
                locks.push(ResourceLock::WslDistroExclusive(name.clone()))
            }
            (TaskLane::WslcTransfer(session), _) => {
                locks.push(ResourceLock::WslcSessionShared(session.clone()))
            }
            (
                TaskLane::AutoStartChild(_),
                TaskTarget::WslcSession(session) | TaskTarget::WslcResource { session, .. },
            ) => locks.push(if request.kind == TaskKind::WslcSessionStart {
                ResourceLock::WslcSessionExclusive(session.clone())
            } else {
                ResourceLock::WslcSessionShared(session.clone())
            }),
            _ => {}
        }
        if matches!(
            request.kind,
            TaskKind::WslUpdate | TaskKind::OptimizeVhdCompact
        ) {
            locks.push(ResourceLock::WslGlobalExclusive);
        }
        if let (TaskLane::WslcTransfer(_), TaskTarget::WslcResource { session, id }) =
            (&lane, &request.target)
        {
            locks.push(ResourceLock::WslcResourceExclusive(
                session.clone(),
                WslcResourceKind::Image,
                id.clone(),
            ));
        }
        if let (TaskLane::AutoStartChild(_), TaskTarget::WslcResource { session, id }) =
            (&lane, &request.target)
        {
            locks.push(ResourceLock::WslcResourceExclusive(
                session.clone(),
                WslcResourceKind::Container,
                id.clone(),
            ));
        }
        self.locks.check(locks.clone())?;
        if let Some(holder) = self.entries.values().find(|entry| {
            entry.record.state == TaskState::Queued
                && locks.iter().any(|requested| {
                    entry
                        .locks
                        .iter()
                        .any(|queued| conflicts(requested, queued))
                })
        }) {
            return Err(DomainError::new(ErrorKind::ResourceLocked {
                holder_task_id: holder.record.id,
                holder_kind: holder.record.kind,
            }));
        }
        let id = TaskId::new(self.next_id);
        self.next_id = self.next_id.checked_add(1).expect("task ids exhausted");
        let mut record = TaskRecord::new(id, request.kind, request.target);
        record.created_at = now;
        record.parent_id = request.parent_id;
        record.migration_id = request.migration_id;
        record.cancellation = match request.kind {
            TaskKind::WslImport
            | TaskKind::DistroMigration
            | TaskKind::DiskCompaction
            | TaskKind::EnableWslFeatures
            | TaskKind::WslUpdate
            | TaskKind::ConfigWrite
            | TaskKind::ConfigRead
            | TaskKind::OptimizeVhdCompact => CancellationKind::NonInterruptible,
            _ => CancellationKind::Cancellable,
        };
        self.entries.insert(
            id,
            TaskEntry {
                record,
                lane,
                locks,
                token: CancellationToken::default(),
                guard: None,
                pending_result: None,
            },
        );
        Ok(id)
    }

    fn lane(&self, request: &TaskRequest) -> DomainResult<TaskLane> {
        if let Some(parent) = request.parent_id {
            let parent = self.entries.get(&parent).ok_or_else(invalid_task)?;
            if parent.record.kind != TaskKind::WorkloadAutoStart
                || parent.token.is_cancelled()
                || !matches!(
                    request.kind,
                    TaskKind::WslStart
                        | TaskKind::WslcStart
                        | TaskKind::WslcSessionStart
                        | TaskKind::WorkloadAutoStart
                )
            {
                return Err(invalid_task());
            }
            if matches!(request.kind, TaskKind::WslcSessionStart)
                && !matches!(request.target, TaskTarget::WslcSession(_))
                || matches!(request.kind, TaskKind::WslcStart)
                    && !matches!(request.target, TaskTarget::WslcResource { .. })
            {
                return Err(invalid_task());
            }
            return Ok(TaskLane::AutoStartChild(parent.record.id));
        }
        match request.kind {
            TaskKind::WslInstall
            | TaskKind::WslImport
            | TaskKind::WslExport
            | TaskKind::WslClone
            | TaskKind::DistroMigration
            | TaskKind::DiskCompaction => {
                if !matches!(request.target, TaskTarget::WslDistro(_)) {
                    return Err(invalid_task());
                }
                Ok(TaskLane::WslDisk)
            }
            TaskKind::WslcPull
            | TaskKind::WslcPush
            | TaskKind::WslcSave
            | TaskKind::WslcLoad
            | TaskKind::WslcRun => {
                let session = match &request.target {
                    TaskTarget::WslcSession(session) | TaskTarget::WslcResource { session, .. } => {
                        session
                    }
                    _ => return Err(invalid_task()),
                };
                Ok(TaskLane::WslcTransfer(session.clone()))
            }
            TaskKind::EnableWslFeatures | TaskKind::WslUpdate | TaskKind::OptimizeVhdCompact => {
                Ok(TaskLane::Elevation)
            }
            TaskKind::WorkloadAutoStart => Ok(TaskLane::AutoStartBatch),
            TaskKind::ConfigWrite | TaskKind::ConfigRead => Ok(TaskLane::Configuration),
            _ => Err(invalid_task()),
        }
    }

    pub fn schedule(&mut self, now: u64) -> Vec<TaskLaunch> {
        let mut started = Vec::new();
        let queued: Vec<_> = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.record.state == TaskState::Queued)
            .map(|(id, _)| *id)
            .collect();
        for id in queued {
            let entry = &self.entries[&id];
            let limit = match entry.lane {
                TaskLane::WslcTransfer(_) | TaskLane::AutoStartChild(_) => 2,
                TaskLane::AutoStartBatch | TaskLane::Configuration => usize::MAX,
                _ => 1,
            };
            let running = self
                .entries
                .values()
                .filter(|other| {
                    other.lane == entry.lane && other.record.state == TaskState::Running
                })
                .count();
            if running >= limit {
                continue;
            }
            if let TaskLane::AutoStartChild(parent) = entry.lane
                && self
                    .entries
                    .get(&parent)
                    .is_none_or(|parent| parent.record.state != TaskState::Running)
            {
                continue;
            }
            let Ok(guard) = self
                .locks
                .try_acquire(id, entry.record.kind, entry.locks.clone())
            else {
                continue;
            };
            let entry = self.entries.get_mut(&id).expect("queued task exists");
            entry.guard = Some(guard);
            entry.record.state = TaskState::Running;
            entry.record.started_at = Some(now);
            started.push(TaskLaunch {
                id,
                token: entry.token.clone(),
            });
        }
        started
    }

    pub fn record(&self, id: TaskId) -> Option<&TaskRecord> {
        self.entries
            .get(&id)
            .map(|entry| &entry.record)
            .or_else(|| self.history.iter().find(|record| record.id == id))
    }

    pub fn records(&self) -> Vec<TaskRecord> {
        self.entries
            .values()
            .map(|entry| entry.record.clone())
            .chain(self.history.iter().cloned())
            .collect()
    }

    pub fn set_progress(&mut self, id: TaskId, progress: TaskProgress) -> DomainResult<bool> {
        let entry = self.running(id)?;
        if entry.record.progress == progress {
            return Ok(false);
        }
        entry.record.progress = progress;
        Ok(true)
    }
    pub fn set_outcome(
        &mut self,
        id: TaskId,
        outcome: crate::task::TaskOutcome,
    ) -> DomainResult<()> {
        self.running(id)?.record.outcome = Some(outcome);
        Ok(())
    }

    pub fn enter_non_interruptible(&mut self, id: TaskId) -> DomainResult<()> {
        let entry = self.running(id)?;
        if entry.token.is_cancelled() {
            return Err(DomainError::new(ErrorKind::Cancelled));
        }
        if !matches!(entry.record.kind, TaskKind::WslClone | TaskKind::WslInstall) {
            return Err(invalid_task());
        }
        entry.record.cancellation = CancellationKind::NonInterruptible;
        Ok(())
    }

    pub fn set_install_migration(
        &mut self,
        id: TaskId,
        migration_id: MigrationId,
    ) -> DomainResult<()> {
        let entry = self.running(id)?;
        if !matches!(
            entry.record.kind,
            TaskKind::WslInstall | TaskKind::DistroMigration
        ) || entry.record.cancellation != CancellationKind::NonInterruptible
            || entry
                .record
                .migration_id
                .as_ref()
                .is_some_and(|current| current != &migration_id)
        {
            return Err(invalid_task());
        }
        entry.record.migration_id = Some(migration_id);
        Ok(())
    }

    pub fn cancel(&mut self, id: TaskId, now: u64) -> DomainResult<()> {
        let entry = self.entries.get_mut(&id).ok_or_else(invalid_task)?;
        if entry.record.state == TaskState::Running
            && entry.record.cancellation == CancellationKind::NonInterruptible
        {
            return Err(DomainError::new(ErrorKind::NonInterruptible));
        }
        entry.token.cancel();
        if entry.record.state == TaskState::Queued {
            self.finish(id, Err(DomainError::new(ErrorKind::Cancelled)), now)?;
        }
        let children: Vec<_> = self
            .entries
            .iter()
            .filter(|(_, entry)| {
                entry.record.parent_id == Some(id) && entry.record.state == TaskState::Queued
            })
            .map(|(id, _)| *id)
            .collect();
        for child in children {
            self.cancel(child, now)?;
        }
        Ok(())
    }

    pub fn finish(&mut self, id: TaskId, result: DomainResult<()>, now: u64) -> DomainResult<()> {
        let entry = self.entries.get(&id).ok_or_else(invalid_task)?;
        if self
            .entries
            .values()
            .any(|child| child.record.parent_id == Some(id))
        {
            self.entries
                .get_mut(&id)
                .expect("task exists")
                .pending_result = Some(result);
            return Ok(());
        }
        let cancelled = entry.token.is_cancelled();
        let mut entry = self.entries.remove(&id).expect("task exists");
        entry.record.state = if cancelled
            || result.as_ref().err().is_some_and(|error| {
                matches!(error.kind(), ErrorKind::UacCancelled | ErrorKind::Cancelled)
            }) {
            TaskState::Cancelled
        } else if result.is_ok() {
            TaskState::Succeeded
        } else {
            TaskState::Failed
        };
        entry.record.finished_at = Some(now);
        entry.record.error = result.err();
        drop(entry.guard.take());
        let parent_id = entry.record.parent_id;
        self.history.push_front(entry.record);
        self.history.truncate(TASK_HISTORY_LIMIT);
        if let Some(parent) = parent_id
            && !self
                .entries
                .values()
                .any(|child| child.record.parent_id == Some(parent))
            && let Some(result) = self
                .entries
                .get_mut(&parent)
                .and_then(|entry| entry.pending_result.take())
        {
            self.finish(parent, result, now)?;
        }
        Ok(())
    }

    fn running(&mut self, id: TaskId) -> DomainResult<&mut TaskEntry> {
        let entry = self.entries.get_mut(&id).ok_or_else(invalid_task)?;
        if entry.record.state != TaskState::Running {
            return Err(invalid_task());
        }
        Ok(entry)
    }

    pub fn is_quit_blocked(&self) -> bool {
        self.entries.values().any(|entry| {
            entry.record.state == TaskState::Running
                && entry.record.cancellation == CancellationKind::NonInterruptible
        })
    }

    pub fn history(&self) -> TaskHistory {
        TaskHistory::new(self.history.iter().cloned().collect()).with_active_records(
            self.entries
                .values()
                .map(|entry| entry.record.clone())
                .collect(),
        )
    }

    pub fn restore(locks: ResourceLockManager, history: TaskHistory, now: u64) -> Self {
        let mut engine = Self::new(locks);
        let mut records: Vec<_> = history
            .active_records()
            .iter()
            .chain(history.records())
            .cloned()
            .collect();
        for record in &mut records {
            engine.next_id = engine.next_id.max(
                record
                    .id
                    .value()
                    .checked_add(1)
                    .expect("task ids exhausted"),
            );
            if matches!(record.state, TaskState::Queued | TaskState::Running) {
                if matches!(
                    record.kind,
                    TaskKind::DistroMigration | TaskKind::WslInstall
                ) && record.migration_id.is_some()
                {
                    record.state = TaskState::RecoveryRequired;
                } else {
                    record.state = TaskState::Interrupted;
                    record.finished_at = Some(now);
                }
            }
        }
        records.sort_by_key(|record| {
            std::cmp::Reverse(record.finished_at.unwrap_or(record.created_at))
        });
        engine.history = records.into_iter().take(TASK_HISTORY_LIMIT).collect();
        engine
    }
}

fn invalid_task() -> DomainError {
    DomainError::new(ErrorKind::ValidationFailed {
        field: "task".into(),
        code: ValidationCode::InvalidValue,
    })
}
