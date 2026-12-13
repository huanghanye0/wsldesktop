use wsldesktop_core::{
    error::{DomainResult, ErrorKind},
    migration::MigrationId,
    resource_lock::{ResourceLock, ResourceLockManager, WslcResourceKind},
    task::{CancellationKind, TaskId, TaskKind, TaskState, TaskTarget},
    task_engine::{TaskEngine, TaskRequest},
};

use crate::support::TestDir;

use super::common::{json_store, lock};

fn engine() -> TaskEngine {
    TaskEngine::new(ResourceLockManager::new())
}

fn locked_engine() -> (ResourceLockManager, TaskEngine) {
    let locks = ResourceLockManager::new();
    (locks.clone(), TaskEngine::new(locks))
}

fn wsl(name: &str) -> TaskTarget {
    TaskTarget::WslDistro(name.into())
}

fn session(name: &str) -> TaskTarget {
    TaskTarget::WslcSession(name.into())
}

fn res(session: &str, id: &str) -> TaskTarget {
    TaskTarget::WslcResource {
        session: session.into(),
        id: id.into(),
    }
}

fn submit(e: &mut TaskEngine, kind: TaskKind, target: TaskTarget, now: u64) -> TaskId {
    e.submit(TaskRequest::new(kind, target), now).unwrap()
}

fn submit_child(
    e: &mut TaskEngine,
    parent: TaskId,
    kind: TaskKind,
    target: TaskTarget,
    now: u64,
) -> DomainResult<TaskId> {
    e.submit(TaskRequest::new(kind, target).with_parent(parent), now)
}

fn submit_migration(e: &mut TaskEngine, id: &str, now: u64) -> TaskId {
    e.submit(
        TaskRequest::new(TaskKind::DistroMigration, wsl("Ubuntu"))
            .with_migration_transaction(MigrationId::new(id).unwrap()),
        now,
    )
    .unwrap()
}

fn state(e: &TaskEngine, id: TaskId) -> TaskState {
    e.record(id).unwrap().state
}

fn finish_all(e: &mut TaskEngine, items: &[(TaskId, u64)]) {
    for &(id, now) in items {
        e.finish(id, Ok(()), now).unwrap();
    }
}

#[test]
fn online_install_can_bind_a_recoverable_migration_only_after_download_cancellation_ends() {
    let mut e = engine();
    let id = submit(&mut e, TaskKind::WslInstall, wsl("Ubuntu"), 1);
    e.schedule(2);
    let migration = MigrationId::new("install-test").unwrap();
    assert!(e.set_install_migration(id, migration.clone()).is_err());
    e.enter_non_interruptible(id).unwrap();
    e.set_install_migration(id, migration.clone()).unwrap();
    assert!(
        e.set_install_migration(id, MigrationId::new("different").unwrap())
            .is_err()
    );
    let mut restored = TaskEngine::restore(ResourceLockManager::new(), e.history(), 3);
    assert_eq!(state(&restored, id), TaskState::RecoveryRequired);
    assert_eq!(
        restored.record(id).unwrap().migration_id.as_ref(),
        Some(&migration)
    );
    assert!(restored.schedule(4).is_empty());
}

#[test]
fn clone_cancellation_and_import_transition_are_ordered() {
    let (locks, mut e) = locked_engine();
    let clone = submit(&mut e, TaskKind::WslClone, wsl("Ubuntu"), 1);
    let launch = e.schedule(2).pop().unwrap();
    e.cancel(clone, 3).unwrap();
    assert!(launch.cancellation().is_cancelled());
    assert!(e.enter_non_interruptible(clone).is_err());
    assert_eq!(locks.holders().len(), 1);
    e.finish(clone, Ok(()), 4).unwrap();
    assert!(locks.holders().is_empty());

    let clone = submit(&mut e, TaskKind::WslClone, wsl("Ubuntu"), 5);
    e.schedule(6);
    e.enter_non_interruptible(clone).unwrap();
    assert!(e.is_quit_blocked() && e.cancel(clone, 7).is_err());
    e.finish(clone, Ok(()), 8).unwrap();
    assert!(!e.is_quit_blocked());
}

#[test]
fn configuration_operations_hold_locks_and_block_quit_until_they_finish() {
    let (locks, mut e) = locked_engine();
    for kind in [TaskKind::ConfigWrite, TaskKind::ConfigRead] {
        let req =
            TaskRequest::new(kind, TaskTarget::Host).with_locks([ResourceLock::WslGlobalExclusive]);
        let id = e.submit(req, 1).unwrap();
        assert_eq!(e.schedule(2)[0].id(), id);
        assert_eq!(
            e.record(id).unwrap().cancellation,
            CancellationKind::NonInterruptible
        );
        assert!(e.is_quit_blocked() && e.cancel(id, 3).is_err());
        assert!(
            locks
                .check([ResourceLock::WslDistroExclusive("Ubuntu".into())])
                .is_err()
        );
        e.finish(id, Ok(()), 4).unwrap();
        assert!(!e.is_quit_blocked() && locks.holders().is_empty());
    }
}

#[test]
fn queued_independent_task_waits_for_a_later_lock_and_drop_releases_it() {
    let (locks, mut e) = locked_engine();
    let first = submit(&mut e, TaskKind::WslExport, wsl("Ubuntu"), 1);
    let next = submit(&mut e, TaskKind::WslExport, wsl("Debian"), 1);
    e.schedule(2);
    let guard = lock(
        &locks,
        99,
        TaskKind::ConfigWrite,
        [ResourceLock::WslDistroExclusive("Debian".into())],
    )
    .unwrap();
    e.finish(first, Ok(()), 3).unwrap();
    assert!(e.schedule(3).is_empty());
    drop(guard);
    assert_eq!(e.schedule(4)[0].id(), next);
}

#[test]
fn auto_start_children_have_two_slots_and_cancel_skips_only_queued_children() {
    let mut e = engine();
    let parent = submit(&mut e, TaskKind::WorkloadAutoStart, TaskTarget::Host, 1);
    let children: Vec<_> = (0..3)
        .map(|ix| {
            submit_child(&mut e, parent, TaskKind::WslStart, wsl(&ix.to_string()), 1).unwrap()
        })
        .collect();
    assert_eq!(e.schedule(2).len(), 3);
    e.cancel(parent, 3).unwrap();
    assert_eq!(state(&e, children[2]), TaskState::Cancelled);
    assert_eq!(state(&e, children[0]), TaskState::Running);
    finish_all(&mut e, &[(parent, 4), (children[0], 5), (children[1], 6)]);
    assert_eq!(state(&e, parent), TaskState::Cancelled);
}

#[test]
fn auto_start_wslc_children_share_two_slots_and_session_start_releases_its_lock_first() {
    let (locks, mut e) = locked_engine();
    let parent = submit(&mut e, TaskKind::WorkloadAutoStart, TaskTarget::Host, 1);
    let sess = submit_child(
        &mut e,
        parent,
        TaskKind::WslcSessionStart,
        session("default"),
        1,
    )
    .unwrap();
    assert_eq!(e.schedule(2).len(), 2);
    assert!(
        submit_child(
            &mut e,
            parent,
            TaskKind::WslcStart,
            res("default", "web"),
            2
        )
        .is_err()
    );
    e.finish(sess, Ok(()), 3).unwrap();
    let children: Vec<_> = ["web", "api", "worker"]
        .into_iter()
        .map(|id| submit_child(&mut e, parent, TaskKind::WslcStart, res("default", id), 3).unwrap())
        .collect();
    assert_eq!(e.schedule(4).len(), 2);
    e.cancel(parent, 5).unwrap();
    assert_eq!(state(&e, children[2]), TaskState::Cancelled);
    assert_eq!(state(&e, children[0]), TaskState::Running);
    finish_all(&mut e, &[(parent, 6), (children[0], 7), (children[1], 8)]);
    assert_eq!(state(&e, parent), TaskState::Cancelled);
    assert!(locks.holders().is_empty());
}

#[test]
fn persisted_active_tasks_are_interrupted_without_relaunching_migration_transactions() {
    let mut e = engine();
    let export = submit(&mut e, TaskKind::WslExport, wsl("Ubuntu"), 1);
    e.schedule(2);
    let migration = submit(&mut e, TaskKind::DistroMigration, wsl("Debian"), 3);
    let mut restored = TaskEngine::restore(ResourceLockManager::new(), e.history(), 4);
    assert_eq!(state(&restored, export), TaskState::Interrupted);
    assert_eq!(state(&restored, migration), TaskState::Interrupted);
    assert!(restored.schedule(5).is_empty());
}

#[test]
fn independent_lanes_enforce_disk_one_session_two_and_elevation_one() {
    let mut e = engine();
    for (kind, target) in [
        (TaskKind::WslExport, wsl("Ubuntu")),
        (TaskKind::WslExport, wsl("Debian")),
        (TaskKind::WslcPull, session("default")),
        (TaskKind::WslcPull, session("default")),
        (TaskKind::WslcPull, session("default")),
        (TaskKind::WslcPull, session("other")),
        (TaskKind::EnableWslFeatures, TaskTarget::Host),
        (TaskKind::EnableWslFeatures, TaskTarget::Host),
        (TaskKind::WorkloadAutoStart, TaskTarget::Host),
    ] {
        submit(&mut e, kind, target, 1);
    }
    assert_eq!(e.schedule(2).len(), 6);
    assert_eq!(
        e.records()
            .iter()
            .filter(|r| r.state == TaskState::Queued)
            .count(),
        3
    );
}

#[test]
fn wsl_update_and_auto_start_cannot_bypass_distro_migration_locks() {
    let mut e = engine();
    submit(&mut e, TaskKind::DistroMigration, wsl("Ubuntu"), 1);
    e.schedule(2);
    assert!(
        e.submit(TaskRequest::new(TaskKind::WslUpdate, TaskTarget::Host), 3)
            .is_err()
    );
    let parent = submit(&mut e, TaskKind::WorkloadAutoStart, TaskTarget::Host, 3);
    assert!(submit_child(&mut e, parent, TaskKind::WslStart, wsl("Ubuntu"), 3).is_err());
}

#[test]
fn conflicting_queued_targets_fail_fast_instead_of_running_later() {
    let mut e = engine();
    submit(&mut e, TaskKind::WslExport, wsl("Ubuntu"), 1);
    e.schedule(2);
    let queued = submit(&mut e, TaskKind::WslClone, wsl("Debian"), 3);
    let err = e
        .submit(TaskRequest::new(TaskKind::WslExport, wsl("Debian")), 4)
        .unwrap_err();
    assert!(
        matches!(err.kind(), ErrorKind::ResourceLocked { holder_task_id, .. } if *holder_task_id == queued)
    );
}

#[test]
fn image_transfer_targets_obey_resource_exclusive_locks() {
    let (locks, mut e) = locked_engine();
    let target = res("default", "registry/image:tag");
    let guard = lock(
        &locks,
        99,
        TaskKind::WslcResourceRemove,
        [ResourceLock::WslcResourceExclusive(
            "default".into(),
            WslcResourceKind::Image,
            "registry/image:tag".into(),
        )],
    )
    .unwrap();
    assert!(
        e.submit(TaskRequest::new(TaskKind::WslcPull, target.clone()), 1)
            .is_err()
    );
    drop(guard);
    submit(&mut e, TaskKind::WslcPull, target.clone(), 2);
    e.schedule(3);
    assert!(
        e.submit(TaskRequest::new(TaskKind::WslcPush, target), 4)
            .is_err()
    );

    let parent = submit(&mut e, TaskKind::WorkloadAutoStart, TaskTarget::Host, 5);
    let _guard = lock(
        &locks,
        100,
        TaskKind::WslcResourceRemove,
        [ResourceLock::WslcResourceExclusive(
            "default".into(),
            WslcResourceKind::Container,
            "container-1".into(),
        )],
    )
    .unwrap();
    assert!(
        submit_child(
            &mut e,
            parent,
            TaskKind::WorkloadAutoStart,
            res("default", "container-1"),
            6
        )
        .is_err()
    );
}

#[test]
fn only_transaction_backed_migrations_require_manual_recovery() {
    let mut e = engine();
    let id = submit_migration(&mut e, "migration-1", 1);
    e.schedule(2);
    let mut restored = TaskEngine::restore(ResourceLockManager::new(), e.history(), 3);
    assert_eq!(state(&restored, id), TaskState::RecoveryRequired);
    assert_eq!(
        restored
            .record(id)
            .unwrap()
            .migration_id
            .as_ref()
            .unwrap()
            .as_str(),
        "migration-1"
    );
    assert!(restored.schedule(4).is_empty());
}

#[test]
fn history_persists_fifty_recent_records_and_active_transaction_bindings() {
    let dir = TestDir::new();
    let store = json_store(&dir);
    let mut e = engine();
    for now in 1..=55 {
        let id = submit(&mut e, TaskKind::WslExport, wsl("Ubuntu"), now);
        e.schedule(now);
        e.finish(id, Ok(()), now).unwrap();
    }
    let migration = submit_migration(&mut e, "migration-2", 56);
    store.save_task_history(&e.history()).unwrap();
    let (history, warning) = store.load_task_history().unwrap().into_parts();
    assert!(warning.is_none());
    assert_eq!(history.records().len(), 50);
    assert_eq!(
        (
            history.records()[0].id.value(),
            history.records()[49].id.value()
        ),
        (55, 6)
    );
    assert_eq!(history.active_records().len(), 1);
    let restored = TaskEngine::restore(ResourceLockManager::new(), history, 57);
    assert_eq!(state(&restored, migration), TaskState::RecoveryRequired);
}
