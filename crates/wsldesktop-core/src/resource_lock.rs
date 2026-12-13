use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex, MutexGuard,
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
};

use serde::{Deserialize, Serialize};

use crate::{
    error::{DomainError, DomainResult, ErrorKind},
    task::{TaskId, TaskKind},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum WslcResourceKind {
    Container,
    Image,
    Volume,
    Network,
    Registry,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ResourceLock {
    WslGlobalShared,
    WslGlobalExclusive,
    WslDistroExclusive(String),
    WslcSessionShared(String),
    WslcSessionExclusive(String),
    WslcResourceExclusive(String, WslcResourceKind, String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocksChanged {
    revision: u64,
}

impl LocksChanged {
    pub fn revision(self) -> u64 {
        self.revision
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LockHolder {
    pub task_id: TaskId,
    pub kind: TaskKind,
    pub locks: Vec<ResourceLock>,
}

#[derive(Debug, Default)]
struct LockState {
    holders: BTreeMap<u64, LockHolder>,
    next_lease: u64,
    revision: u64,
    subscribers: Vec<SyncSender<LocksChanged>>,
}

impl LockState {
    fn changed(&mut self) {
        self.revision = self.revision.saturating_add(1);
        let event = LocksChanged {
            revision: self.revision,
        };
        self.subscribers
            .retain(|sender| match sender.try_send(event) {
                Ok(()) | Err(TrySendError::Full(_)) => true,
                Err(TrySendError::Disconnected(_)) => false,
            });
    }

    fn check(&self, requested: &[ResourceLock]) -> DomainResult<()> {
        for holder in self.holders.values() {
            if requested
                .iter()
                .any(|requested| holder.locks.iter().any(|held| conflicts(requested, held)))
            {
                return Err(DomainError::new(ErrorKind::ResourceLocked {
                    holder_task_id: holder.task_id,
                    holder_kind: holder.kind,
                }));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default)]
pub struct ResourceLockManager {
    state: Arc<Mutex<LockState>>,
}

impl ResourceLockManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn try_acquire(
        &self,
        task_id: TaskId,
        kind: TaskKind,
        locks: impl IntoIterator<Item = ResourceLock>,
    ) -> DomainResult<ResourceLockGuard> {
        let locks = normalize(locks);
        let mut state = lock_state(&self.state);
        state.check(&locks)?;
        let lease = state.next_lease;
        state.next_lease = state
            .next_lease
            .checked_add(1)
            .expect("resource lock lease ids exhausted");
        state.holders.insert(
            lease,
            LockHolder {
                task_id,
                kind,
                locks,
            },
        );
        state.changed();
        Ok(ResourceLockGuard {
            state: Arc::clone(&self.state),
            lease,
        })
    }

    pub fn check(&self, locks: impl IntoIterator<Item = ResourceLock>) -> DomainResult<()> {
        lock_state(&self.state).check(&normalize(locks))
    }

    pub fn holders(&self) -> Vec<LockHolder> {
        lock_state(&self.state).holders.values().cloned().collect()
    }

    pub fn revision(&self) -> u64 {
        lock_state(&self.state).revision
    }

    pub fn subscribe(&self) -> Receiver<LocksChanged> {
        let (sender, receiver) = mpsc::sync_channel(1);
        lock_state(&self.state).subscribers.push(sender);
        receiver
    }
}

#[must_use]
#[derive(Debug)]
pub struct ResourceLockGuard {
    state: Arc<Mutex<LockState>>,
    lease: u64,
}

impl Drop for ResourceLockGuard {
    fn drop(&mut self) {
        let mut state = lock_state(&self.state);
        if state.holders.remove(&self.lease).is_some() {
            state.changed();
        }
    }
}

fn lock_state(state: &Mutex<LockState>) -> MutexGuard<'_, LockState> {
    state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn normalize(locks: impl IntoIterator<Item = ResourceLock>) -> Vec<ResourceLock> {
    let mut ordered: BTreeSet<_> = locks.into_iter().collect();
    let mut parents = Vec::new();
    for lock in &ordered {
        match lock {
            ResourceLock::WslDistroExclusive(_) => parents.push(ResourceLock::WslGlobalShared),
            ResourceLock::WslcResourceExclusive(session, _, _) => {
                parents.push(ResourceLock::WslcSessionShared(session.clone()))
            }
            _ => {}
        }
    }
    ordered.extend(parents);
    ordered.into_iter().collect()
}

pub(crate) fn conflicts(left: &ResourceLock, right: &ResourceLock) -> bool {
    use ResourceLock::*;
    match (left, right) {
        (WslGlobalExclusive, WslGlobalShared | WslGlobalExclusive | WslDistroExclusive(_))
        | (WslGlobalShared | WslDistroExclusive(_), WslGlobalExclusive) => true,
        (WslDistroExclusive(left), WslDistroExclusive(right)) => left.eq_ignore_ascii_case(right),
        (
            WslcSessionExclusive(left),
            WslcSessionShared(right)
            | WslcSessionExclusive(right)
            | WslcResourceExclusive(right, _, _),
        )
        | (
            WslcSessionShared(left) | WslcResourceExclusive(left, _, _),
            WslcSessionExclusive(right),
        ) => left == right,
        (WslcResourceExclusive(ls, lk, li), WslcResourceExclusive(rs, rk, ri)) => {
            ls == rs && lk == rk && li == ri
        }
        _ => false,
    }
}
