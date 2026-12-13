use std::sync::{Arc, Barrier};

use proptest::prelude::*;
use wsldesktop_core::{
    error::ErrorKind,
    resource_lock::{ResourceLock, ResourceLockManager, WslcResourceKind},
    task::{TaskId, TaskKind},
};

use super::common::lock;

fn distro_lock(name: &str) -> ResourceLock {
    ResourceLock::WslDistroExclusive(name.into())
}

fn res_lock(session: &str, kind: WslcResourceKind, id: &str) -> ResourceLock {
    ResourceLock::WslcResourceExclusive(session.into(), kind, id.into())
}

#[test]
fn distro_operation_blocks_global_shutdown_and_drop_releases_it() {
    let m = ResourceLockManager::new();
    let guard = lock(&m, 7, TaskKind::DistroMigration, [distro_lock("Ubuntu")]).unwrap();
    let err = lock(
        &m,
        8,
        TaskKind::WslShutdown,
        [ResourceLock::WslGlobalExclusive],
    )
    .unwrap_err();
    assert_eq!(
        err.kind(),
        &ErrorKind::ResourceLocked {
            holder_task_id: TaskId::new(7),
            holder_kind: TaskKind::DistroMigration,
        }
    );
    drop(guard);
    assert!(
        lock(
            &m,
            8,
            TaskKind::WslShutdown,
            [ResourceLock::WslGlobalExclusive]
        )
        .is_ok()
    );
}

#[test]
fn multi_lock_failure_never_keeps_a_partial_lock() {
    let m = ResourceLockManager::new();
    let _holder = lock(&m, 1, TaskKind::WslExport, [distro_lock("A")]).unwrap();
    let rev = m.revision();
    assert!(
        lock(
            &m,
            2,
            TaskKind::WslClone,
            [distro_lock("B"), distro_lock("A")]
        )
        .is_err()
    );
    assert_eq!((m.revision(), m.holders().len()), (rev, 1));
    assert!(m.check([distro_lock("B")]).is_ok());
}

#[test]
fn shared_locks_and_different_resources_can_coexist() {
    let m = ResourceLockManager::new();
    let _a = lock(&m, 1, TaskKind::WslExport, [distro_lock("A")]).unwrap();
    let _b = lock(&m, 2, TaskKind::WslExport, [distro_lock("B")]).unwrap();
    let _c = lock(
        &m,
        3,
        TaskKind::WslcResourceRemove,
        [res_lock("main", WslcResourceKind::Container, "id")],
    )
    .unwrap();
    let _i = lock(
        &m,
        4,
        TaskKind::WslcResourceRemove,
        [res_lock("main", WslcResourceKind::Image, "id")],
    )
    .unwrap();
    assert!(
        m.check([ResourceLock::WslcSessionExclusive("other".into())])
            .is_ok()
    );
    assert!(
        m.check([ResourceLock::WslcSessionExclusive("main".into())])
            .is_err()
    );
}

#[test]
fn locks_are_deduplicated_and_ordered_and_each_guard_has_its_own_lease() {
    let m = ResourceLockManager::new();
    let first = lock(
        &m,
        1,
        TaskKind::WslExport,
        [ResourceLock::WslGlobalShared, ResourceLock::WslGlobalShared],
    )
    .unwrap();
    let second = lock(&m, 1, TaskKind::WslExport, [ResourceLock::WslGlobalShared]).unwrap();
    assert_eq!(m.holders()[0].locks, vec![ResourceLock::WslGlobalShared]);
    drop(first);
    assert!(m.check([ResourceLock::WslGlobalExclusive]).is_err());
    drop(second);
    assert!(m.holders().is_empty());
}

#[test]
fn panic_unwind_releases_resources_and_emits_locks_changed() {
    let m = ResourceLockManager::new();
    let rx = m.subscribe();
    let result = std::panic::catch_unwind(|| {
        let _guard = lock(
            &m,
            1,
            TaskKind::WslImport,
            [ResourceLock::WslGlobalExclusive],
        )
        .unwrap();
        assert_eq!(rx.try_recv().unwrap().revision(), 1);
        panic!("simulated task panic");
    });
    assert!(result.is_err());
    assert_eq!(rx.try_recv().unwrap().revision(), 2);
    assert!(m.holders().is_empty() && m.check([ResourceLock::WslGlobalExclusive]).is_ok());
}

#[test]
fn concurrent_exclusive_requests_have_exactly_one_winner() {
    let m = ResourceLockManager::new();
    let barrier = Arc::new(Barrier::new(8));
    let threads: Vec<_> = (0..8)
        .map(|id| {
            let (m, barrier) = (m.clone(), Arc::clone(&barrier));
            std::thread::spawn(move || {
                barrier.wait();
                let guard = lock(
                    &m,
                    id,
                    TaskKind::WslShutdown,
                    [ResourceLock::WslGlobalExclusive],
                );
                barrier.wait();
                guard.is_ok()
            })
        })
        .collect();
    assert_eq!(
        threads
            .into_iter()
            .map(|t| usize::from(t.join().unwrap()))
            .sum::<usize>(),
        1
    );
    assert!(m.holders().is_empty());
}

fn lock_for(ix: usize) -> ResourceLock {
    match ix {
        0 => ResourceLock::WslGlobalShared,
        1 => ResourceLock::WslGlobalExclusive,
        2 => distro_lock("A"),
        3 => distro_lock("B"),
        4 => ResourceLock::WslcSessionShared("main".into()),
        5 => ResourceLock::WslcSessionExclusive("main".into()),
        6 => res_lock("main", WslcResourceKind::Container, "A"),
        7 => res_lock("main", WslcResourceKind::Container, "B"),
        8 => ResourceLock::WslcSessionExclusive("other".into()),
        9 => res_lock("other", WslcResourceKind::Container, "A"),
        _ => unreachable!(),
    }
}

const CONFLICTS: [&[usize]; 10] = [
    &[1],
    &[0, 1, 2, 3],
    &[1, 2],
    &[1, 3],
    &[5],
    &[4, 5, 6, 7],
    &[5, 6],
    &[5, 7],
    &[8, 9],
    &[8, 9],
];

proptest! {
    #[test]
    fn random_multi_lock_sequences_preserve_exclusion_and_leave_no_leases(
        operations in prop::collection::vec((any::<bool>(), 0usize..100, prop::collection::vec(0usize..10, 1..5)), 0..150)
    ) {
        let m = ResourceLockManager::new();
        let mut active = Vec::new();
        for (task_ix, (release, selector, requested)) in operations.into_iter().enumerate() {
            if release && !active.is_empty() {
                drop(active.swap_remove(selector % active.len()));
            } else {
                let conflict = active.iter().any(|(_, held): &(_, Vec<usize>)| {
                    held.iter().any(|h| requested.iter().any(|r| CONFLICTS[*h].contains(r)))
                });
                let result = lock(&m, task_ix as u64, TaskKind::WslExport, requested.iter().map(|ix| lock_for(*ix)));
                prop_assert_eq!(result.is_err(), conflict);
                if let Ok(guard) = result { active.push((guard, requested)); }
            }
            prop_assert_eq!(m.holders().len(), active.len());
            for holder in m.holders() {
                prop_assert!(holder.locks.windows(2).all(|pair| pair[0] < pair[1]));
            }
        }
        drop(active);
        prop_assert!(m.holders().is_empty());
        prop_assert!(lock(&m, u64::MAX, TaskKind::WslShutdown, [
            ResourceLock::WslGlobalExclusive,
            ResourceLock::WslcSessionExclusive("main".into()),
            ResourceLock::WslcSessionExclusive("other".into()),
        ]).is_ok());
    }
}
