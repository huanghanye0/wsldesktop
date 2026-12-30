//! Task engine with resource locking, cancellation, 50-item persisted history, and coalesced notifications.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::api::{LayerProgress, TaskProgress, TaskRecord};
use crate::runtime::codec;
use crate::runtime::settings::{atomic_write_bytes, quarantine_corrupt, unix_now_ms};
use crate::runtime::state::AppState;

/// Spawns a background action worker that logs completion, finishes the task, and refreshes state.
pub fn spawn_task_worker<F>(
    state: Arc<AppState>,
    thread_name: String,
    task_id: u64,
    refresh: fn(&AppState),
    work: F,
) -> Result<(), String>
where
    F: FnOnce(&AppState) -> Result<String, String> + Send + 'static,
{
    std::thread::Builder::new()
        .name(thread_name)
        .spawn(move || {
            state
                .logger
                .log("INFO", &format!("Task #{task_id} started"));
            match work(&state) {
                Ok(summary) => {
                    state
                        .logger
                        .log("INFO", &format!("Task #{task_id} succeeded: {summary}"));
                    state
                        .tasks
                        .append_log(task_id, format!("Completed: {summary}"));
                    if let Err(err) =
                        state
                            .tasks
                            .finish_task(task_id, "succeeded", Some(summary), None)
                    {
                        state.logger.log(
                            "ERROR",
                            &format!("Task #{task_id} history write failed: {err}"),
                        );
                    }
                    refresh(&state);
                }
                Err(err) => {
                    let status = if err.starts_with("ERR_CANCELLED") {
                        "cancelled"
                    } else {
                        "failed"
                    };
                    let label = if status == "cancelled" {
                        "Cancelled"
                    } else {
                        "Failed"
                    };
                    state
                        .logger
                        .log("ERROR", &format!("Task #{task_id} {status}: {err}"));
                    state.tasks.append_log(task_id, format!("{label}: {err}"));
                    if let Err(persist_err) =
                        state.tasks.finish_task(task_id, status, None, Some(err))
                    {
                        state.logger.log(
                            "ERROR",
                            &format!("Task #{task_id} history write failed: {persist_err}"),
                        );
                    }
                    refresh(&state);
                }
            }
        })
        .map_err(|e| format!("ERR_INTERNAL: failed to spawn task worker: {e}"))?;
    Ok(())
}

/// Maximum completed task records persisted in history.
pub const MAX_TASK_HISTORY: usize = 50;
/// Maximum retained log lines per active task.
pub const MAX_TASK_LOG_LINES: usize = 2000;
/// History schema version.
pub const TASKS_SCHEMA_VERSION: u32 = 1;
/// Coalescing interval for progress notifications.
pub const PROGRESS_COALESCE_INTERVAL: Duration = Duration::from_millis(100);

/// Resource lock keys acquired atomically before executing a task.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ResourceLock {
    /// Shared lock on global WSL operations.
    WslGlobalShared,
    /// Exclusive lock on global WSL operations (shutdown/update).
    WslGlobalExclusive,
    /// Exclusive lock on a specific WSL distribution.
    WslDistroExclusive(String),
    /// Shared lock on a WSLC session.
    WslcSessionShared(String),
    /// Exclusive lock on a WSLC session.
    WslcSessionExclusive(String),
    /// Exclusive lock on a specific WSLC resource.
    WslcResourceExclusive(String, String, String),
    /// Exclusive lock on host elevation (UAC).
    Elevation,
    /// Exclusive lock on configuration file target.
    Configuration(String),
}

impl ResourceLock {
    fn conflicts_with(&self, other: &ResourceLock) -> bool {
        match (self, other) {
            (Self::WslGlobalExclusive, Self::WslGlobalExclusive)
            | (Self::WslGlobalExclusive, Self::WslGlobalShared)
            | (Self::WslGlobalShared, Self::WslGlobalExclusive)
            | (Self::WslGlobalExclusive, Self::WslDistroExclusive(_))
            | (Self::WslDistroExclusive(_), Self::WslGlobalExclusive) => true,
            (Self::WslDistroExclusive(a), Self::WslDistroExclusive(b)) => a.eq_ignore_ascii_case(b),
            (Self::WslcSessionExclusive(a), Self::WslcSessionExclusive(b))
            | (Self::WslcSessionExclusive(a), Self::WslcSessionShared(b))
            | (Self::WslcSessionShared(a), Self::WslcSessionExclusive(b))
            | (Self::WslcSessionExclusive(a), Self::WslcResourceExclusive(b, _, _))
            | (Self::WslcResourceExclusive(a, _, _), Self::WslcSessionExclusive(b)) => {
                a.eq_ignore_ascii_case(b)
            }
            (Self::WslcResourceExclusive(sa, ka, ia), Self::WslcResourceExclusive(sb, kb, ib)) => {
                sa.eq_ignore_ascii_case(sb) && ka == kb && ia == ib
            }
            (Self::Elevation, Self::Elevation) => true,
            (Self::Configuration(a), Self::Configuration(b)) => a.eq_ignore_ascii_case(b),
            _ => false,
        }
    }
}

/// Active lock manager preventing conflicting disk/config/session mutations.
#[derive(Default)]
pub struct ResourceLockManager {
    held: Vec<(u64, ResourceLock)>,
}

impl ResourceLockManager {
    /// Atomically acquires `locks` for `task_id`, returning the conflicting holder task ID if locked.
    pub fn acquire(&mut self, task_id: u64, locks: &[ResourceLock]) -> Result<(), u64> {
        for req in locks {
            for (holder, existing) in &self.held {
                if *holder != task_id && req.conflicts_with(existing) {
                    return Err(*holder);
                }
            }
        }
        for req in locks {
            self.held.push((task_id, req.clone()));
        }
        Ok(())
    }

    /// Releases all locks held by `task_id`.
    pub fn release(&mut self, task_id: u64) {
        self.held.retain(|(holder, _)| *holder != task_id);
    }

    /// Returns a snapshot of currently held locks for diagnostics.
    pub fn snapshot(&self) -> Vec<(u64, String)> {
        self.held
            .iter()
            .map(|(id, lock)| (*id, format!("{lock:?}")))
            .collect()
    }
}

/// Cooperative cancellation token shared with running task workers.
#[derive(Clone, Default)]
pub struct CancellationToken {
    cancelled: Arc<AtomicBool>,
}

impl CancellationToken {
    /// Creates a new uncancelled token.
    pub fn new() -> Self {
        Self::default()
    }

    /// Requests cancellation.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    /// Returns whether cancellation has been requested.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    /// Returns the underlying atomic flag for process helpers.
    pub fn flag(&self) -> &AtomicBool {
        &self.cancelled
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedHistory {
    schema_version: u32,
    tasks: Vec<TaskRecord>,
}

/// Bounded per-task logs; sealed into a compressed frame once the task finishes.
enum TaskLog {
    Live(VecDeque<String>),
    Sealed { data: Vec<u8>, deflated: bool },
}

impl Default for TaskLog {
    fn default() -> Self {
        Self::Live(VecDeque::new())
    }
}

impl TaskLog {
    fn push(&mut self, line: String) {
        if !matches!(self, Self::Live(_)) {
            *self = Self::Live(self.lines().into());
        }
        if let Self::Live(buf) = self {
            if buf.len() >= MAX_TASK_LOG_LINES {
                buf.pop_front();
            }
            buf.push_back(line);
        }
    }

    fn lines(&self) -> Vec<String> {
        match self {
            Self::Live(buf) => buf.iter().cloned().collect(),
            Self::Sealed { data, deflated } => decode_lines(data, *deflated),
        }
    }

    fn seal(&mut self) {
        let Self::Live(buf) = self else {
            return;
        };
        if buf.is_empty() {
            return;
        }
        let mut raw = Vec::new();
        for line in buf.iter() {
            raw.extend_from_slice(&(line.len() as u32).to_le_bytes());
            raw.extend_from_slice(line.as_bytes());
        }
        let compressed = codec::deflate(&raw);
        *self = if !compressed.is_empty() && compressed.len() < raw.len() {
            Self::Sealed {
                data: compressed,
                deflated: true,
            }
        } else {
            Self::Sealed {
                data: raw,
                deflated: false,
            }
        };
    }
}

fn decode_lines(data: &[u8], deflated: bool) -> Vec<String> {
    let raw = if deflated {
        let Some(inflated) = codec::inflate(data) else {
            return Vec::new();
        };
        inflated
    } else {
        data.to_vec()
    };
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 4 <= raw.len() {
        let len = u32::from_le_bytes([raw[pos], raw[pos + 1], raw[pos + 2], raw[pos + 3]]) as usize;
        pos += 4;
        if pos + len > raw.len() {
            break;
        }
        out.push(String::from_utf8_lossy(&raw[pos..pos + len]).into_owned());
        pos += len;
    }
    out
}

struct EngineInner {
    active: HashMap<u64, TaskRecord>,
    history: VecDeque<TaskRecord>,
    logs: HashMap<u64, TaskLog>,
    tokens: HashMap<u64, CancellationToken>,
    locks: ResourceLockManager,
    last_notify: Option<Instant>,
    history_path: Option<PathBuf>,
    dirty_notify: bool,
}

/// Thread-safe task engine with coalesced UI notifications.
pub struct TaskEngine {
    next_id: AtomicU64,
    inner: Mutex<EngineInner>,
    on_change: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    notifier_started: AtomicBool,
}

impl TaskEngine {
    /// Creates a new empty task engine.
    pub fn new() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            inner: Mutex::new(EngineInner {
                active: HashMap::new(),
                history: VecDeque::with_capacity(MAX_TASK_HISTORY),
                logs: HashMap::new(),
                tokens: HashMap::new(),
                locks: ResourceLockManager::default(),
                last_notify: None,
                history_path: None,
                dirty_notify: false,
            }),
            on_change: Mutex::new(None),
            notifier_started: AtomicBool::new(false),
        }
    }

    /// Registers a notification callback invoked when tasks change (coalesced to 100ms for progress).
    pub fn set_on_change(&self, cb: Arc<dyn Fn() + Send + Sync>) {
        if let Ok(mut slot) = self.on_change.lock() {
            *slot = Some(cb);
        }
    }

    /// Loads persisted task history from `data_dir/tasks-history.json`.
    pub fn load_history(&self, data_dir: &Path) -> Option<String> {
        let path = data_dir.join("tasks-history.json");
        let mut warning = None;
        let loaded = match fs::read_to_string(&path) {
            Ok(raw) => match serde_json::from_str::<PersistedHistory>(&raw) {
                Ok(h) if h.schema_version == TASKS_SCHEMA_VERSION => h.tasks,
                Ok(h) => {
                    warning = Some(format!(
                        "Task history schema migrated from v{} to v{TASKS_SCHEMA_VERSION}",
                        h.schema_version
                    ));
                    h.tasks
                }
                Err(err) => {
                    let q = quarantine_corrupt(&path);
                    warning = Some(match q {
                        Some(dest) => format!(
                            "Corrupt tasks-history.json moved to {}: {err}",
                            dest.display()
                        ),
                        None => format!("Corrupt tasks-history.json ignored: {err}"),
                    });
                    Vec::new()
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(err) => {
                warning = Some(format!("Unable to read tasks-history.json: {err}"));
                Vec::new()
            }
        };
        let mut max_id = 0u64;
        if let Ok(mut g) = self.inner.lock() {
            g.history_path = Some(path);
            g.history.clear();
            for item in loaded.into_iter().take(MAX_TASK_HISTORY) {
                max_id = max_id.max(item.id);
                g.history.push_back(item);
            }
        }
        if max_id > 0 {
            self.next_id.fetch_max(max_id + 1, Ordering::Relaxed);
        }
        warning
    }

    /// Submits a new task, acquiring its resource locks atomically.
    pub fn create_task(
        &self,
        kind: &str,
        target: &str,
        locks: &[ResourceLock],
        non_interruptible: bool,
        parent_id: Option<u64>,
    ) -> Result<(u64, CancellationToken), String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let token = CancellationToken::new();
        {
            let mut g = self
                .inner
                .lock()
                .map_err(|_| "ERR_INTERNAL: task engine poisoned".to_owned())?;
            if let Err(holder) = g.locks.acquire(id, locks) {
                return Err(format!(
                    "ERR_RESOURCE_LOCKED: target is locked by task #{holder}"
                ));
            }
            let record = TaskRecord {
                id,
                kind: kind.to_owned(),
                target: target.to_owned(),
                state: "running".to_owned(),
                progress: TaskProgress {
                    kind: "indeterminate".to_owned(),
                    completed: None,
                    total: None,
                    transferred_bytes: None,
                    total_bytes: None,
                    layers: Vec::new(),
                },
                cancellation: if non_interruptible {
                    "nonInterruptible".to_owned()
                } else {
                    "cancellable".to_owned()
                },
                parent_id,
                created_at: unix_now_ms(),
                started_at: Some(unix_now_ms()),
                finished_at: None,
                error: None,
                outcome: None,
            };
            g.active.insert(id, record);
            g.tokens.insert(id, token.clone());
            g.logs.insert(id, TaskLog::default());
            g.last_notify = Some(Instant::now());
        }
        self.emit_now();
        Ok((id, token))
    }

    /// Switches a task's cancellation policy (e.g. entering non-interruptible import phase).
    pub fn set_non_interruptible(&self, id: u64, non_interruptible: bool) {
        if let Ok(mut g) = self.inner.lock()
            && let Some(task) = g.active.get_mut(&id)
        {
            task.cancellation = if non_interruptible {
                "nonInterruptible".to_owned()
            } else {
                "cancellable".to_owned()
            };
        }
        self.emit_now();
    }

    /// Updates progress on a running task with 100ms notification coalescing.
    pub fn update_progress(&self, id: u64, progress: TaskProgress) {
        let should_emit = if let Ok(mut g) = self.inner.lock() {
            if let Some(task) = g.active.get_mut(&id) {
                task.progress = progress;
                let ready = g
                    .last_notify
                    .map(|t| t.elapsed() >= PROGRESS_COALESCE_INTERVAL)
                    .unwrap_or(true);
                if ready {
                    g.last_notify = Some(Instant::now());
                    g.dirty_notify = false;
                    true
                } else {
                    g.dirty_notify = true;
                    false
                }
            } else {
                false
            }
        } else {
            false
        };
        if should_emit {
            self.emit_now();
        }
    }

    /// Updates a single layer entry for pull/push progress with coalesced notifications.
    pub fn update_layer(&self, id: u64, layer: LayerProgress) {
        let should_emit = if let Ok(mut g) = self.inner.lock() {
            if let Some(task) = g.active.get_mut(&id) {
                task.progress.kind = "layers".to_owned();
                if let Some(existing) = task.progress.layers.iter_mut().find(|l| l.id == layer.id) {
                    *existing = layer;
                } else if task.progress.layers.len() < 128 {
                    task.progress.layers.push(layer);
                }
                let ready = g
                    .last_notify
                    .map(|t| t.elapsed() >= PROGRESS_COALESCE_INTERVAL)
                    .unwrap_or(true);
                if ready {
                    g.last_notify = Some(Instant::now());
                    g.dirty_notify = false;
                    true
                } else {
                    g.dirty_notify = true;
                    false
                }
            } else {
                false
            }
        } else {
            false
        };
        if should_emit {
            self.emit_now();
        }
    }

    /// Flushes a deferred coalesced progress notification if pending.
    pub fn flush_if_dirty(&self) {
        let should_emit = if let Ok(mut g) = self.inner.lock() {
            if g.dirty_notify {
                g.dirty_notify = false;
                g.last_notify = Some(Instant::now());
                true
            } else {
                false
            }
        } else {
            false
        };
        if should_emit {
            self.emit_now();
        }
    }

    /// Appends a redacted log line to a task's bounded ring buffer and marks the task dirty.
    pub fn append_log(&self, id: u64, line: impl Into<String>) {
        if let Ok(mut g) = self.inner.lock() {
            g.logs
                .entry(id)
                .or_default()
                .push(crate::runtime::command::redact_text(&line.into()));
            g.dirty_notify = true;
        }
    }

    /// Appends a structured line for a recorded CLI command to the associated task log.
    pub fn append_command_log(&self, entry: &crate::api::CommandLogEntry) {
        let Some(task_id) = entry.task_id else {
            return;
        };
        let status = match entry.exit_code {
            Some(code) => format!("exit {code}"),
            None => "error".to_owned(),
        };
        let mut line = format!(
            "$ {} {}  [{} · {}ms]",
            entry.program,
            entry.args.join(" "),
            status,
            entry.duration_ms
        );
        if entry.failed {
            let detail = if !entry.stderr.trim().is_empty() {
                entry.stderr.trim()
            } else {
                entry.stdout.trim()
            };
            if !detail.is_empty() {
                line.push_str("\n  ");
                line.push_str(&detail.replace('\n', "\n  "));
            }
        } else if !entry.stdout.trim().is_empty() {
            let detail = entry.stdout.trim();
            if detail.len() <= 400 {
                line.push_str("\n  ");
                line.push_str(&detail.replace('\n', "\n  "));
            }
        }
        self.append_log(task_id, line);
    }

    /// Returns retained log lines for a task.
    pub fn task_log(&self, id: u64) -> Vec<String> {
        self.inner
            .lock()
            .ok()
            .and_then(|g| g.logs.get(&id).map(TaskLog::lines))
            .unwrap_or_default()
    }

    /// Requests cancellation of a running cancellable task, cascading to child tasks.
    pub fn cancel_task(&self, id: u64) -> Result<(), String> {
        let tokens = {
            let mut g = self
                .inner
                .lock()
                .map_err(|_| "ERR_INTERNAL: task engine poisoned".to_owned())?;
            let task = g
                .active
                .get_mut(&id)
                .ok_or_else(|| format!("ERR_NOT_FOUND: task #{id} is not active"))?;
            if task.cancellation == "nonInterruptible" {
                return Err(
                    "ERR_NON_INTERRUPTIBLE: task cannot be cancelled in this phase".to_owned(),
                );
            }
            task.state = "cancelling".to_owned();
            let mut tokens = Vec::new();
            if let Some(token) = g.tokens.get(&id).cloned() {
                tokens.push(token);
            }
            let child_ids: Vec<u64> = g
                .active
                .iter()
                .filter(|(_, child)| {
                    child.parent_id == Some(id) && child.cancellation != "nonInterruptible"
                })
                .map(|(child_id, _)| *child_id)
                .collect();
            for child_id in child_ids {
                if let Some(child) = g.active.get_mut(&child_id) {
                    child.state = "cancelling".to_owned();
                }
                if let Some(child_token) = g.tokens.get(&child_id).cloned() {
                    tokens.push(child_token);
                }
            }
            tokens
        };
        for token in tokens {
            token.cancel();
        }
        self.emit_now();
        Ok(())
    }

    /// Marks a task finished, releases its locks, and persists the history snapshot.
    pub fn finish_task(
        &self,
        id: u64,
        state: &str,
        outcome: Option<String>,
        error: Option<String>,
    ) -> Result<(), String> {
        let persist_target = {
            let mut g = self
                .inner
                .lock()
                .map_err(|_| "ERR_INTERNAL: task engine poisoned".to_owned())?;
            g.locks.release(id);
            g.tokens.remove(&id);
            g.dirty_notify = false;
            if let Some(mut task) = g.active.remove(&id) {
                if let Some(log) = g.logs.get_mut(&id) {
                    log.seal();
                }
                task.state = state.to_owned();
                task.finished_at = Some(unix_now_ms());
                task.outcome = outcome;
                task.error = error;
                if state == "succeeded" && task.progress.kind == "indeterminate" {
                    task.progress.kind = "steps".to_owned();
                    task.progress.completed = Some(1);
                    task.progress.total = Some(1);
                }
                g.history.push_front(task);
                while g.history.len() > MAX_TASK_HISTORY {
                    if let Some(old) = g.history.pop_back() {
                        g.logs.remove(&old.id);
                    }
                }
                // Keep log retention bounded across active + recent history.
                let active_ids: HashSet<u64> = g.active.keys().copied().collect();
                let history_ids: HashSet<u64> = g.history.iter().map(|t| t.id).collect();
                g.logs
                    .retain(|k, _| active_ids.contains(k) || history_ids.contains(k));

                g.history_path.clone().map(|p| {
                    let list: Vec<TaskRecord> = g.history.iter().cloned().collect();
                    (p, list)
                })
            } else {
                None
            }
        };
        let mut result = Ok(());
        if let Some((path, list)) = persist_target {
            let payload = PersistedHistory {
                schema_version: TASKS_SCHEMA_VERSION,
                tasks: list,
            };
            match serde_json::to_vec_pretty(&payload) {
                Ok(bytes) => {
                    if let Err(err) = atomic_write_bytes(&path, &bytes) {
                        result = Err(err);
                    }
                }
                Err(err) => {
                    result = Err(format!("ERR_IO: failed to serialize task history: {err}"));
                }
            }
        }
        self.emit_now();
        result
    }

    /// Clears completed task history and persists the empty list.
    pub fn clear_history(&self) -> Result<(), String> {
        let path = {
            let mut g = self
                .inner
                .lock()
                .map_err(|_| "ERR_INTERNAL: task engine poisoned".to_owned())?;
            let active_ids: HashSet<u64> = g.active.keys().copied().collect();
            g.history.clear();
            g.logs.retain(|k, _| active_ids.contains(k));
            g.history_path.clone()
        };
        if let Some(p) = path {
            let payload = PersistedHistory {
                schema_version: TASKS_SCHEMA_VERSION,
                tasks: Vec::new(),
            };
            let bytes = serde_json::to_vec_pretty(&payload)
                .map_err(|e| format!("ERR_IO: failed to serialize task history: {e}"))?;
            atomic_write_bytes(&p, &bytes)?;
        }
        self.emit_now();
        Ok(())
    }

    /// Returns active tasks followed by recent completed history.
    pub fn snapshot(&self) -> Vec<TaskRecord> {
        let Ok(g) = self.inner.lock() else {
            return Vec::new();
        };
        let mut active: Vec<TaskRecord> = g.active.values().cloned().collect();
        active.sort_by_key(|t| std::cmp::Reverse(t.id));
        active.extend(g.history.iter().cloned());
        active
    }

    /// Returns held resource locks for diagnostics export.
    pub fn locks_snapshot(&self) -> Vec<(u64, String)> {
        self.inner
            .lock()
            .map(|g| g.locks.snapshot())
            .unwrap_or_default()
    }

    /// Ensures notifications flagged as dirty are flushed after coalescing intervals.
    pub fn ensure_coalesce_ticker(self: &Arc<Self>) {
        if self.notifier_started.swap(true, Ordering::SeqCst) {
            return;
        }
        let weak = Arc::downgrade(self);
        let _ = std::thread::Builder::new()
            .name("wsldesktop-task-coalesce".to_owned())
            .spawn(move || {
                loop {
                    std::thread::sleep(PROGRESS_COALESCE_INTERVAL);
                    let Some(engine) = weak.upgrade() else {
                        break;
                    };
                    engine.flush_if_dirty();
                }
            });
    }

    fn emit_now(&self) {
        if let Ok(g) = self.on_change.lock()
            && let Some(cb) = g.as_ref()
        {
            cb();
        }
    }
}

impl Default for TaskEngine {
    fn default() -> Self {
        Self::new()
    }
}
