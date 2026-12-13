use crate::support::{ServiceSetup, TestDir, install_coordinator, wait_app, wait_until};
use gpui_kit::{Entity, TestAppContext};
use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use wsldesktop_app::{
    coordinator::{AppCoordinator, AppStores},
    features::tasks::worker::TaskJob,
    navigation::Route,
    refresh::RefreshEpoch,
    services::{AppServices, EffectiveLocale},
};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    ports::{CancellationToken, WslAction, WslEnvironment, WslGateway, WslSnapshot},
    resource_lock::ResourceLock,
    settings::{AppSettings, LocalePreference},
    task::{TaskHistory, TaskId, TaskKind, TaskProgress, TaskRecord, TaskState, TaskTarget},
    task_engine::TaskRequest,
    test_support::FakeWslGateway,
};

struct GatedWslGateway {
    fake: FakeWslGateway,
    entered: AtomicUsize,
    gate: Mutex<mpsc::Receiver<()>>,
}
impl GatedWslGateway {
    fn new() -> (Arc<Self>, mpsc::Sender<()>) {
        let (tx, rx) = mpsc::channel();
        let gw = Arc::new(Self {
            fake: FakeWslGateway::default(),
            entered: AtomicUsize::new(0),
            gate: Mutex::new(rx),
        });
        (gw, tx)
    }
}
impl WslGateway for GatedWslGateway {
    fn discover(&self) -> DomainResult<WslSnapshot> {
        self.entered.fetch_add(1, Ordering::SeqCst);
        self.gate
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        self.fake.discover()
    }
    fn execute(&self, action: &WslAction, cancellation: &CancellationToken) -> DomainResult<()> {
        self.fake.execute(action, cancellation)
    }
}

fn setup(
    cx: &mut TestAppContext,
    setup: ServiceSetup,
) -> (TestDir, Entity<AppCoordinator>, AppStores) {
    cx.executor().allow_parking();
    let dir = TestDir::new();
    let coordinator = install_coordinator(cx, &dir, setup);
    let stores = coordinator.read_with(cx, |c, _| c.stores().clone());
    (dir, coordinator, stores)
}

fn gated_job() -> (TaskJob, mpsc::SyncSender<()>) {
    let (sender, receiver) = mpsc::sync_channel(1);
    (
        TaskJob::new(move |reporter| {
            reporter.log("fixture ready")?;
            receiver.recv_timeout(Duration::from_secs(5)).unwrap();
            Ok(())
        }),
        sender,
    )
}

fn wait_job_ready(cx: &mut TestAppContext, stores: &AppStores, id: TaskId) {
    wait_app(cx, |cx| {
        stores
            .tasks()
            .read(cx)
            .log(id)
            .is_some_and(|log| log.lines().iter().any(|l| l == "fixture ready"))
    });
}

fn wait_task_state(cx: &mut TestAppContext, stores: &AppStores, id: TaskId, state: TaskState) {
    wait_app(cx, |cx| {
        stores
            .tasks()
            .read(cx)
            .records()
            .iter()
            .any(|r| r.id == id && r.state == state)
    });
}

fn submit(
    cx: &mut TestAppContext,
    coordinator: &Entity<AppCoordinator>,
    req: TaskRequest,
    job: TaskJob,
) -> TaskId {
    coordinator
        .update(cx, |c, cx| c.submit(req, job, cx))
        .unwrap()
}

fn submit_export(
    cx: &mut TestAppContext,
    coordinator: &Entity<AppCoordinator>,
    distro: &str,
    job: TaskJob,
) -> TaskId {
    submit(
        cx,
        coordinator,
        TaskRequest::new(TaskKind::WslExport, TaskTarget::WslDistro(distro.into())),
        job,
    )
}

#[gpui_kit::test]
fn wsl_polling_does_not_queue_more_queries_while_one_is_in_flight(cx: &mut TestAppContext) {
    let (gateway, release) = GatedWslGateway::new();
    let (_dir, _c, stores) = setup(
        cx,
        ServiceSetup {
            wsl: gateway.clone(),
            ..Default::default()
        },
    );
    stores.wsl().update(cx, |s, cx| s.poll_refresh(cx));
    wait_until(cx, "first poll entered", |_| {
        gateway.entered.load(Ordering::SeqCst) == 1
    });
    for _ in 0..10 {
        stores.wsl().update(cx, |s, cx| s.poll_refresh(cx));
    }
    cx.run_until_parked();
    assert_eq!(gateway.entered.load(Ordering::SeqCst), 1);
    release.send(()).unwrap();
    wait_until(cx, "first poll done", |cx| {
        gateway.fake.discovery().calls().len() == 1
            && !stores.wsl().read_with(cx, |s, _| s.is_refreshing())
    });
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(gateway.entered.load(Ordering::SeqCst), 1);
    assert!(gateway.fake.actions().calls().is_empty());
    stores.wsl().update(cx, |s, cx| s.poll_refresh(cx));
    wait_until(cx, "second poll entered", |_| {
        gateway.entered.load(Ordering::SeqCst) == 2
    });
    release.send(()).unwrap();
    wait_until(cx, "second poll done", |cx| {
        gateway.fake.discovery().calls().len() == 2
            && !stores.wsl().read_with(cx, |s, _| s.is_refreshing())
    });
}

#[gpui_kit::test]
fn settings_events_update_navigation_without_reentrant_borrows(cx: &mut TestAppContext) {
    let (_dir, coordinator, stores) = setup(cx, ServiceSetup::default());
    stores
        .navigation()
        .update(cx, |nav, cx| nav.set_route(Route::Wslc, cx));
    stores.settings().update(cx, |s, cx| {
        let mut prefs = s.preferences().clone();
        prefs.hide_wslc_nav = true;
        s.set_preferences(prefs, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        stores.navigation().read_with(cx, |nav, _| nav.route()),
        Route::Overview
    );
    drop(stores);
    let rebuilt = coordinator.read_with(cx, |c, _| c.stores().clone());
    assert!(
        rebuilt
            .settings()
            .read_with(cx, |s, _| s.preferences().hide_wslc_nav)
    );
    wait_app(cx, |cx| {
        cx.global::<AppServices>()
            .persistence()
            .load_settings(&AppSettings::default())
            .unwrap()
            .value()
            .hide_wslc_nav
    });
}

#[gpui_kit::test]
fn lane_limits_and_auto_start_are_preserved_through_worker_dispatch(cx: &mut TestAppContext) {
    let (_dir, coordinator, stores) = setup(cx, ServiceSetup::default());
    let mut gates = Vec::new();
    for (kind, target) in [
        (TaskKind::WslExport, TaskTarget::WslDistro("Ubuntu".into())),
        (TaskKind::WslExport, TaskTarget::WslDistro("Debian".into())),
        (
            TaskKind::WslcPull,
            TaskTarget::WslcSession("default".into()),
        ),
        (
            TaskKind::WslcPull,
            TaskTarget::WslcSession("default".into()),
        ),
        (
            TaskKind::WslcPull,
            TaskTarget::WslcSession("default".into()),
        ),
        (TaskKind::WslcPull, TaskTarget::WslcSession("other".into())),
        (TaskKind::EnableWslFeatures, TaskTarget::Host),
        (TaskKind::EnableWslFeatures, TaskTarget::Host),
        (TaskKind::WorkloadAutoStart, TaskTarget::Host),
    ] {
        let (job, gate) = gated_job();
        gates.push(gate);
        submit(cx, &coordinator, TaskRequest::new(kind, target), job);
    }
    let states: Vec<_> = stores
        .tasks()
        .read_with(cx, |t, _| t.records().iter().map(|r| r.state).collect());
    assert_eq!(
        states.iter().filter(|s| **s == TaskState::Running).count(),
        6
    );
    assert_eq!(
        states.iter().filter(|s| **s == TaskState::Queued).count(),
        3
    );
    for gate in gates {
        gate.send(()).unwrap();
    }
    wait_app(cx, |cx| {
        stores
            .tasks()
            .read(cx)
            .records()
            .iter()
            .all(|r| r.state == TaskState::Succeeded)
    });
    wait_app(cx, |cx| {
        cx.global::<AppServices>()
            .persistence()
            .load_task_history()
            .unwrap()
            .value()
            .records()
            .len()
            == 9
    });
}

#[gpui_kit::test]
fn cancellation_waits_for_cleanup_before_unlocking_and_non_interruptible_rejects_it(
    cx: &mut TestAppContext,
) {
    let (dir, coordinator, stores) = setup(cx, ServiceSetup::default());
    let locks = cx.read(|cx| cx.global::<AppServices>().locks().clone());
    let partial = dir.path().join("partial.tar");
    std::fs::write(&partial, b"partial").unwrap();
    let cleanup_path = partial.clone();
    let (job, gate) = gated_job();
    let export = submit_export(
        cx,
        &coordinator,
        "Ubuntu",
        job.with_cleanup(move || {
            std::fs::remove_file(cleanup_path).unwrap();
            Ok(())
        }),
    );
    wait_job_ready(cx, &stores, export);
    coordinator
        .update(cx, |c, cx| c.cancel(export, cx))
        .unwrap();
    assert!(partial.exists());
    assert!(
        locks
            .check([ResourceLock::WslDistroExclusive("Ubuntu".into())])
            .is_err()
    );
    gate.send(()).unwrap();
    wait_task_state(cx, &stores, export, TaskState::Cancelled);
    assert!(!partial.exists());
    assert!(locks.holders().is_empty());

    let (job, gate) = gated_job();
    let import = submit(
        cx,
        &coordinator,
        TaskRequest::new(TaskKind::WslImport, TaskTarget::WslDistro("Ubuntu".into())),
        job,
    );
    assert_eq!(
        coordinator
            .update(cx, |c, cx| c.cancel(import, cx))
            .unwrap_err()
            .kind(),
        &ErrorKind::NonInterruptible
    );
    assert!(stores.tasks().read_with(cx, |t, _| t.is_quit_blocked()));
    stores
        .tasks()
        .update(cx, |t, cx| t.request_cancel(import, cx));
    assert_eq!(
        stores
            .tasks()
            .read_with(cx, |t, _| t.action_error().unwrap().kind().clone()),
        ErrorKind::NonInterruptible
    );
    gate.send(()).unwrap();
    wait_app(cx, |cx| !stores.tasks().read(cx).is_quit_blocked());
}

#[gpui_kit::test]
fn clone_phase_acknowledgement_blocks_cancel_before_import_begins(cx: &mut TestAppContext) {
    let (_dir, coordinator, stores) = setup(cx, ServiceSetup::default());
    let (gate, wait) = mpsc::sync_channel(1);
    let job = TaskJob::new(move |reporter| {
        reporter.enter_non_interruptible()?;
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
        Ok(())
    });
    let clone = submit(
        cx,
        &coordinator,
        TaskRequest::new(TaskKind::WslClone, TaskTarget::WslDistro("Ubuntu".into())),
        job,
    );
    wait_app(cx, |cx| stores.tasks().read(cx).is_quit_blocked());
    assert_eq!(
        coordinator
            .update(cx, |c, cx| c.cancel(clone, cx))
            .unwrap_err()
            .kind(),
        &ErrorKind::NonInterruptible
    );
    gate.send(()).unwrap();
    wait_app(cx, |cx| !stores.tasks().read(cx).is_quit_blocked());
}

#[gpui_kit::test]
fn lock_drop_drives_a_queued_worker_without_polling(cx: &mut TestAppContext) {
    let (_dir, coordinator, stores) = setup(cx, ServiceSetup::default());
    let locks = cx.read(|cx| cx.global::<AppServices>().locks().clone());
    let ((job1, first_gate), (job2, next_gate)) = (gated_job(), gated_job());
    let first = submit_export(cx, &coordinator, "Ubuntu", job1);
    let next = submit_export(cx, &coordinator, "Debian", job2);
    let guard = locks
        .try_acquire(
            TaskId::new(99),
            TaskKind::ConfigWrite,
            [ResourceLock::WslDistroExclusive("Debian".into())],
        )
        .unwrap();
    first_gate.send(()).unwrap();
    wait_task_state(cx, &stores, first, TaskState::Succeeded);
    assert!(stores.tasks().read_with(cx, |t, _| {
        t.records()
            .iter()
            .any(|r| r.id == next && r.state == TaskState::Queued)
    }));
    drop(guard);
    wait_task_state(cx, &stores, next, TaskState::Running);
    next_gate.send(()).unwrap();
    wait_app(cx, |cx| {
        stores
            .tasks()
            .read(cx)
            .records()
            .iter()
            .all(|r| r.state == TaskState::Succeeded)
    });
}

#[gpui_kit::test]
fn stale_snapshots_and_identical_refreshes_do_not_notify(cx: &mut TestAppContext) {
    let (_dir, _c, stores) = setup(cx, ServiceSetup::default());
    let changes = Rc::new(Cell::new(0));
    let observed = changes.clone();
    let _sub =
        cx.update(|cx| cx.observe(stores.wsl(), move |_, _| observed.set(observed.get() + 1)));
    let mut snap = WslSnapshot::default();
    snap.environment = WslEnvironment::Ready;
    stores.wsl().update(cx, |s, cx| {
        s.apply_snapshot(RefreshEpoch::new(2), Ok(snap.clone()), cx)
    });
    stores.wsl().update(cx, |s, cx| {
        s.apply_snapshot(RefreshEpoch::new(1), Ok(WslSnapshot::default()), cx)
    });
    stores.wsl().update(cx, |s, cx| {
        s.apply_snapshot(RefreshEpoch::new(3), Ok(snap), cx)
    });
    assert_eq!(
        stores.wsl().read_with(cx, |s, _| s.snapshot().environment),
        WslEnvironment::Ready
    );
    assert_eq!(changes.get(), 1);
}

#[gpui_kit::test]
fn cold_start_preserves_interrupted_records_and_does_not_call_gateways(cx: &mut TestAppContext) {
    let gateway = Arc::new(FakeWslGateway::default());
    let mut active = TaskRecord::new(
        TaskId::new(42),
        TaskKind::WslExport,
        TaskTarget::WslDistro("Ubuntu".into()),
    );
    active.state = TaskState::Running;
    let (_dir, _c, stores) = setup(
        cx,
        ServiceSetup {
            wsl: gateway.clone(),
            history: TaskHistory::default().with_active_records(vec![active]),
            ..Default::default()
        },
    );
    assert_eq!(
        stores.tasks().read_with(cx, |t, _| t.records()[0].state),
        TaskState::Interrupted
    );
    assert!(gateway.discovery().calls().is_empty());
    assert!(gateway.actions().calls().is_empty());
    wait_app(cx, |cx| {
        cx.global::<AppServices>()
            .persistence()
            .load_task_history()
            .unwrap()
            .value()
            .records()
            .first()
            .is_some_and(|r| r.state == TaskState::Interrupted)
    });
}

#[gpui_kit::test]
fn repeated_requests_are_merged_into_one_follow_up_discovery(cx: &mut TestAppContext) {
    let (gateway, gate) = GatedWslGateway::new();
    let (_dir, _c, stores) = setup(
        cx,
        ServiceSetup {
            wsl: gateway.clone(),
            ..Default::default()
        },
    );
    for _ in 0..10 {
        stores.wsl().update(cx, |s, cx| s.request_refresh(cx));
    }
    wait_until(cx, "first refresh entered", |_| {
        gateway.entered.load(Ordering::SeqCst) == 1
    });
    gate.send(()).unwrap();
    wait_until(cx, "follow-up refresh entered", |_| {
        gateway.entered.load(Ordering::SeqCst) == 2
    });
    gate.send(()).unwrap();
    wait_until(cx, "both refreshes completed", |_| {
        gateway.fake.discovery().calls().len() == 2
    });
    cx.run_until_parked();
    assert_eq!(gateway.entered.load(Ordering::SeqCst), 2);
}

#[gpui_kit::test]
fn progress_and_logs_are_coalesced_at_150_and_100_milliseconds(cx: &mut TestAppContext) {
    let (_dir, coordinator, stores) = setup(cx, ServiceSetup::default());
    let (gate, receiver) = mpsc::sync_channel(1);
    let job = TaskJob::new(move |reporter| {
        reporter.progress(TaskProgress::Determinate {
            completed: 1,
            total: 10,
        })?;
        reporter.progress(TaskProgress::Determinate {
            completed: 9,
            total: 10,
        })?;
        reporter.log(&"line\n".repeat(2_500))?;
        reporter.enter_non_interruptible()?;
        receiver.recv_timeout(Duration::from_secs(5)).unwrap();
        Ok(())
    });
    let id = submit(
        cx,
        &coordinator,
        TaskRequest::new(TaskKind::WslClone, TaskTarget::WslDistro("Ubuntu".into())),
        job,
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while !stores.tasks().read_with(cx, |t, _| t.is_quit_blocked()) {
        cx.executor().tick();
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert_eq!(
        stores
            .tasks()
            .read_with(cx, |t, _| t.records()[0].progress.clone()),
        TaskProgress::Indeterminate
    );
    cx.executor().advance_clock(Duration::from_millis(99));
    while cx.executor().tick() {}
    assert!(stores.tasks().read_with(cx, |t, _| t.log(id).is_none()));
    cx.executor().advance_clock(Duration::from_millis(1));
    while cx.executor().tick() {}
    assert_eq!(
        stores
            .tasks()
            .read_with(cx, |t, _| t.log(id).unwrap().lines().len()),
        2_000
    );
    assert_eq!(
        stores
            .tasks()
            .read_with(cx, |t, _| t.records()[0].progress.clone()),
        TaskProgress::Indeterminate
    );
    cx.executor().advance_clock(Duration::from_millis(50));
    while cx.executor().tick() {}
    assert_eq!(
        stores
            .tasks()
            .read_with(cx, |t, _| t.records()[0].progress.clone()),
        TaskProgress::Determinate {
            completed: 9,
            total: 10
        }
    );
    gate.send(()).unwrap();
    wait_app(cx, |cx| {
        stores.tasks().read(cx).records()[0].state == TaskState::Succeeded
    });
}

#[gpui_kit::test]
fn locale_change_updates_the_epoch_and_tray_snapshot_through_one_exit(cx: &mut TestAppContext) {
    let mut settings = AppSettings::default();
    settings.locale_preference = LocalePreference::En;
    let (_dir, coordinator, stores) = setup(
        cx,
        ServiceSetup {
            settings,
            ..Default::default()
        },
    );
    stores.settings().update(cx, |s, cx| {
        let mut prefs = s.preferences().clone();
        prefs.locale_preference = LocalePreference::ZhCn;
        s.set_preferences(prefs, cx);
    });
    assert_eq!(stores.settings().read_with(cx, |s, _| s.locale_epoch()), 2);
    let snapshot = cx.read(|cx| {
        cx.global::<AppServices>()
            .tray_snapshots()
            .try_recv()
            .unwrap()
    });
    assert_eq!(snapshot.locale, EffectiveLocale::ZhCn);
    coordinator.update(cx, |c, cx| c.apply_locale(EffectiveLocale::En, cx));
    assert_eq!(stores.settings().read_with(cx, |s, _| s.locale_epoch()), 3);
}

#[gpui_kit::test]
fn auto_start_batch_cancellation_keeps_started_children_and_waits_for_them(
    cx: &mut TestAppContext,
) {
    let (_dir, coordinator, stores) = setup(cx, ServiceSetup::default());
    let (job, parent_gate) = gated_job();
    let parent = submit(
        cx,
        &coordinator,
        TaskRequest::new(TaskKind::WorkloadAutoStart, TaskTarget::Host),
        job,
    );
    let (mut children, mut gates) = (Vec::new(), Vec::new());
    for name in ["Ubuntu", "Debian", "Alpine"] {
        let (job, gate) = gated_job();
        gates.push(gate);
        children.push(submit(
            cx,
            &coordinator,
            TaskRequest::new(TaskKind::WslStart, TaskTarget::WslDistro(name.into()))
                .with_parent(parent),
            job,
        ));
    }
    assert_eq!(
        stores.tasks().read_with(cx, |t, _| {
            t.records()
                .iter()
                .filter(|r| r.parent_id == Some(parent) && r.state == TaskState::Running)
                .count()
        }),
        2
    );
    wait_job_ready(cx, &stores, parent);
    coordinator
        .update(cx, |c, cx| c.cancel(parent, cx))
        .unwrap();
    parent_gate.send(()).unwrap();
    assert!(stores.tasks().read_with(cx, |t, _| {
        t.records()
            .iter()
            .any(|r| r.id == children[2] && r.state == TaskState::Cancelled)
    }));
    for gate in gates.into_iter().take(2) {
        gate.send(()).unwrap();
    }
    wait_task_state(cx, &stores, parent, TaskState::Cancelled);
    assert_eq!(
        stores.tasks().read_with(cx, |t, _| {
            t.records()
                .iter()
                .filter(|r| r.parent_id == Some(parent) && r.state == TaskState::Succeeded)
                .count()
        }),
        2
    );
}

#[gpui_kit::test]
fn failed_worker_runs_cleanup_and_releases_locks_for_the_next_task(cx: &mut TestAppContext) {
    let (dir, coordinator, stores) = setup(cx, ServiceSetup::default());
    let locks = cx.read(|cx| cx.global::<AppServices>().locks().clone());
    let partial = dir.path().join("failed-partial.tar");
    std::fs::write(&partial, b"partial").unwrap();
    let cleanup_path = partial.clone();
    let job =
        TaskJob::new(|_| Err(DomainError::new(ErrorKind::CommandFailed))).with_cleanup(move || {
            std::fs::remove_file(cleanup_path).unwrap();
            Ok(())
        });
    let id = submit_export(cx, &coordinator, "Ubuntu", job);
    wait_task_state(cx, &stores, id, TaskState::Failed);
    assert!(!partial.exists());
    assert!(locks.holders().is_empty());
}

#[gpui_kit::test]
fn a_settings_write_failure_survives_successful_task_writes_and_can_be_retried(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let dir = TestDir::new();
    std::fs::create_dir(dir.path().join("settings.json")).unwrap();
    let coordinator = install_coordinator(cx, &dir, ServiceSetup::default());
    let stores = coordinator.read_with(cx, |c, _| c.stores().clone());
    stores.settings().update(cx, |s, cx| {
        let mut prefs = s.preferences().clone();
        prefs.hide_wslc_nav = true;
        s.set_preferences(prefs, cx);
    });
    wait_app(cx, |cx| {
        stores.settings().read(cx).persistence_error().is_some()
    });
    submit_export(cx, &coordinator, "Ubuntu", TaskJob::new(|_| Ok(())));
    wait_app(cx, |cx| {
        cx.global::<AppServices>()
            .persistence()
            .load_task_history()
            .unwrap()
            .value()
            .records()
            .first()
            .is_some_and(|r| r.state == TaskState::Succeeded)
    });
    cx.run_until_parked();
    assert!(
        stores
            .settings()
            .read_with(cx, |s, _| s.persistence_error().is_some())
    );
    std::fs::remove_dir(dir.path().join("settings.json")).unwrap();
    coordinator.update(cx, |c, cx| c.retry_persistence(cx));
    wait_app(cx, |cx| {
        stores.settings().read(cx).persistence_error().is_none()
    });
    assert!(cx.read(|cx| {
        cx.global::<AppServices>()
            .persistence()
            .load_settings(&AppSettings::default())
            .unwrap()
            .value()
            .hide_wslc_nav
    }));
}
