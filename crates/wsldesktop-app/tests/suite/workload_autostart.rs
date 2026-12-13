use crate::support::{ServiceSetup, TestDir, install_coordinator, wait_app};
use gpui_kit::{Entity, TestAppContext};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};
use wsldesktop_app::{
    coordinator::AppCoordinator, desktop::DesktopRuntime, features::tasks::worker::TaskJob,
    services::AppServices,
};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    migration::WslVersion,
    ports::{
        CancellationToken, DistroState, WslAction, WslDistro, WslEnvironment, WslGateway,
        WslSnapshot, WslcAction, WslcEnvironment, WslcGateway, WslcResource, WslcSession,
        WslcSnapshot,
    },
    settings::{AppSettings, LocalePreference, WslcContainerRef},
    task::{TaskId, TaskKind, TaskOutcome, TaskState, TaskTarget},
    task_engine::TaskRequest,
    test_support::{FakeWslGateway, FakeWslcGateway},
    wsl_lifecycle::{DistroCommand, WslConfirmation},
};

struct KeepaliveProbe(Arc<Mutex<Option<std::thread::ThreadId>>>);
impl Drop for KeepaliveProbe {
    fn drop(&mut self) {
        *self.0.lock().unwrap() = Some(std::thread::current().id());
    }
}

struct DelayedPlan {
    entered: AtomicBool,
    gate: Mutex<mpsc::Receiver<()>>,
}
impl WslcGateway for DelayedPlan {
    fn default_session_name(&self) -> DomainResult<String> {
        self.entered.store(true, Ordering::SeqCst);
        self.gate
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        Ok("wslc-cli-<USER>".into())
    }
    fn discover(&self) -> DomainResult<WslcSnapshot> {
        Ok(Default::default())
    }
    fn list_resources(&self, _: &str) -> DomainResult<Vec<WslcResource>> {
        Ok(Vec::new())
    }
    fn execute(&self, _: &WslcAction, _: &CancellationToken) -> DomainResult<()> {
        Ok(())
    }
}

struct DelayedSnapshot {
    fake: FakeWslGateway,
    queries: AtomicUsize,
    gate: Mutex<mpsc::Receiver<()>>,
}
impl WslGateway for DelayedSnapshot {
    fn discover(&self) -> DomainResult<WslSnapshot> {
        let mut snap = self.fake.discover()?;
        if self.queries.fetch_add(1, Ordering::SeqCst) == 0 {
            for d in &mut snap.distros {
                d.state = DistroState::Stopped;
            }
            self.gate
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
        }
        Ok(snap)
    }
    fn execute(&self, action: &WslAction, cancellation: &CancellationToken) -> DomainResult<()> {
        self.fake.execute(action, cancellation)?;
        if let WslAction::Start(name) | WslAction::Stop(name) = action {
            let mut snap = self.fake.discover()?;
            let d = snap.distros.iter_mut().find(|d| d.name == *name).unwrap();
            d.state = if matches!(action, WslAction::Start(_)) {
                DistroState::Running
            } else {
                DistroState::Stopped
            };
            self.fake.discovery().set_response(snap);
        }
        Ok(())
    }
}

struct GatedKeepalive {
    fake: FakeWslGateway,
    entered: AtomicUsize,
    active: AtomicUsize,
    peak: AtomicUsize,
    gate: Mutex<mpsc::Receiver<()>>,
}
impl WslGateway for GatedKeepalive {
    fn discover(&self) -> DomainResult<WslSnapshot> {
        self.fake.discover()
    }
    fn execute(&self, action: &WslAction, cancellation: &CancellationToken) -> DomainResult<()> {
        self.fake.execute(action, cancellation)
    }
    fn start_keepalive(
        &self,
        name: &str,
        cancellation: &CancellationToken,
    ) -> DomainResult<Box<dyn Send>> {
        self.execute(&WslAction::Start(name.into()), cancellation)?;
        let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(active, Ordering::SeqCst);
        self.entered.fetch_add(1, Ordering::SeqCst);
        self.gate
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        self.active.fetch_sub(1, Ordering::SeqCst);
        Ok(Box::new(()))
    }
}

fn ubuntu_settings() -> AppSettings {
    let mut s = AppSettings::default();
    s.autostart_wsl_distros = vec!["Ubuntu".into()];
    s
}

fn ready_snap(distros: Vec<WslDistro>) -> WslSnapshot {
    let mut snap = WslSnapshot::default();
    snap.environment = WslEnvironment::Ready;
    snap.distros = distros;
    snap
}

struct AutostartFixture {
    _dir: TestDir,
    coordinator: Entity<AppCoordinator>,
    wsl: Arc<FakeWslGateway>,
    wslc: Arc<FakeWslcGateway>,
}

impl AutostartFixture {
    fn new(cx: &mut TestAppContext) -> Self {
        Self::with(cx, None, None, ubuntu_settings())
    }

    fn with(
        cx: &mut TestAppContext,
        wsl_override: Option<Arc<dyn WslGateway>>,
        wslc_override: Option<Arc<dyn WslcGateway>>,
        settings: AppSettings,
    ) -> Self {
        cx.executor().allow_parking();
        let dir = TestDir::new();
        let wsl = Arc::new(FakeWslGateway::default());
        let wslc = Arc::new(FakeWslcGateway::default());
        let mut ubuntu = WslDistro::new("Ubuntu", WslVersion::Wsl2);
        ubuntu.state = DistroState::Running;
        wsl.discovery().set_response(ready_snap(vec![ubuntu]));
        let coordinator = install_coordinator(
            cx,
            &dir,
            ServiceSetup {
                wsl: wsl_override.unwrap_or_else(|| wsl.clone()),
                wslc: wslc_override.unwrap_or_else(|| wslc.clone()),
                settings,
                ..Default::default()
            },
        );
        Self {
            _dir: dir,
            coordinator,
            wsl,
            wslc,
        }
    }

    fn trigger(&self, cx: &mut TestAppContext) {
        self.coordinator
            .update(cx, |c, cx| c.schedule_workload_autostart(true, cx));
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(5));
    }

    fn batch_id(&self, cx: &TestAppContext) -> TaskId {
        self.coordinator.read_with(cx, |c, cx| {
            c.stores()
                .tasks()
                .read(cx)
                .records()
                .iter()
                .find(|r| r.kind == TaskKind::WorkloadAutoStart)
                .unwrap()
                .id
        })
    }

    fn cancel_batch(&self, cx: &mut TestAppContext) -> TaskId {
        let id = self.batch_id(cx);
        self.coordinator
            .update(cx, |c, cx| c.cancel(id, cx))
            .unwrap();
        id
    }

    fn wait_batch(&self, cx: &mut TestAppContext, state: TaskState) {
        wait_app(cx, |cx| {
            self.coordinator
                .read(cx)
                .stores()
                .tasks()
                .read(cx)
                .records()
                .iter()
                .any(|r| r.kind == TaskKind::WorkloadAutoStart && r.state == state)
        });
    }

    fn batch_outcome(&self, cx: &TestAppContext) -> Option<TaskOutcome> {
        self.coordinator.read_with(cx, |c, cx| {
            c.stores()
                .tasks()
                .read(cx)
                .records()
                .iter()
                .find(|r| r.kind == TaskKind::WorkloadAutoStart)
                .unwrap()
                .outcome
                .clone()
        })
    }
}

#[gpui_kit::test]
fn workload_autostart_runs_once_after_the_login_delay_and_never_on_manual_launch(
    cx: &mut TestAppContext,
) {
    let f = AutostartFixture::new(cx);
    f.coordinator
        .update(cx, |c, cx| c.schedule_workload_autostart(false, cx));
    cx.executor().advance_clock(Duration::from_secs(30));
    cx.run_until_parked();
    assert!(f.wsl.actions().calls().is_empty());
    f.coordinator
        .update(cx, |c, cx| c.schedule_workload_autostart(true, cx));
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(4));
    cx.run_until_parked();
    assert!(f.wsl.actions().calls().is_empty());
    cx.executor().advance_clock(Duration::from_secs(1));
    f.wait_batch(cx, TaskState::Succeeded);
    assert_eq!(
        f.wsl.actions().calls(),
        vec![WslAction::Start("Ubuntu".into())]
    );
    cx.read(|cx| {
        assert_eq!(
            cx.global::<AppServices>()
                .keepalive_distros()
                .collect::<Vec<_>>(),
            vec!["Ubuntu"]
        );
    });
    assert_eq!(
        f.batch_outcome(cx),
        Some(TaskOutcome::WorkloadAutoStart {
            succeeded: 1,
            failed: 0,
            skipped: 0
        })
    );
    f.coordinator
        .update(cx, |c, cx| c.schedule_workload_autostart(true, cx));
    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();
    assert_eq!(f.wsl.actions().calls().len(), 1);
    let wsl_store = f.coordinator.read_with(cx, |c, _| c.stores().wsl().clone());
    f.wsl
        .discovery()
        .set_response(ready_snap(vec![WslDistro::new("Ubuntu", WslVersion::Wsl2)]));
    wsl_store.update(cx, |s, cx| s.request_refresh(cx));
    wait_app(cx, |cx| !wsl_store.read(cx).is_refreshing());
    cx.executor().advance_clock(Duration::from_millis(150));
    wait_app(cx, |cx| {
        cx.global::<AppServices>()
            .keepalive_distros()
            .next()
            .is_none()
    });
    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();
    assert_eq!(f.wsl.actions().calls().len(), 1);
}

#[gpui_kit::test]
fn a_completed_sign_in_batch_posts_one_localized_system_toast_without_opening_a_window(
    cx: &mut TestAppContext,
) {
    for (locale, expected) in [
        (LocalePreference::En, "1 started, 0 failed, 0 skipped"),
        (LocalePreference::ZhCn, "已启动 1 项，失败 0 项，跳过 0 项"),
    ] {
        let mut settings = ubuntu_settings();
        settings.locale_preference = locale;
        let f = AutostartFixture::with(cx, None, None, settings);
        let previous = cx.shown_system_notifications().len();
        let desktop = cx.update(|cx| {
            DesktopRuntime::install(
                f.coordinator.clone(),
                Default::default(),
                Vec::new(),
                None,
                cx,
            )
        });
        f.trigger(cx);
        f.wait_batch(cx, TaskState::Succeeded);
        cx.run_until_parked();
        let notices = cx.shown_system_notifications();
        assert_eq!(notices.len(), previous + 1);
        assert_eq!(notices.last().unwrap().body.as_ref(), expected);
        assert_eq!(
            cx.delivered_system_notifications()
                .last()
                .unwrap()
                .body
                .as_ref(),
            expected
        );
        assert!(desktop.read_with(cx, |d, _| d.main_window().is_none()));
        assert_eq!(
            f.wsl.actions().calls(),
            vec![WslAction::Start("Ubuntu".into())]
        );
        cx.executor().advance_clock(Duration::from_secs(30));
        cx.run_until_parked();
        assert_eq!(cx.shown_system_notifications().len(), previous + 1);
    }
}

#[gpui_kit::test]
fn workload_autostart_retries_transient_failures_twice_and_never_retries_permission_denied(
    cx: &mut TestAppContext,
) {
    let f = AutostartFixture::new(cx);
    f.wsl
        .actions()
        .fail_next(DomainError::new(ErrorKind::CommandTimeout));
    f.wsl
        .actions()
        .fail_next(DomainError::new(ErrorKind::WslServiceUnavailable));
    f.trigger(cx);
    f.wait_batch(cx, TaskState::Succeeded);
    assert_eq!(f.wsl.actions().calls().len(), 3);

    let permanent = AutostartFixture::new(cx);
    permanent
        .wsl
        .actions()
        .fail_next(DomainError::new(ErrorKind::PermissionDenied));
    permanent.trigger(cx);
    permanent.wait_batch(cx, TaskState::Failed);
    assert_eq!(permanent.wsl.actions().calls().len(), 1);
}

#[gpui_kit::test]
fn workload_autostart_starts_the_default_session_before_its_containers(cx: &mut TestAppContext) {
    let mut settings = ubuntu_settings();
    settings.autostart_wslc_default_session = true;
    settings.autostart_wslc_containers = vec![WslcContainerRef::new("wslc-cli-<USER>", "web")];
    let f = AutostartFixture::with(cx, None, None, settings);
    let mut session = WslcSession::new("wslc-cli-<USER>");
    session.is_active = true;
    let mut snap = WslcSnapshot::new(WslcEnvironment::Ready);
    snap.sessions = vec![session];
    f.wslc.discovery().set_response(snap);
    f.trigger(cx);
    f.wait_batch(cx, TaskState::Succeeded);
    assert_eq!(
        f.wslc.actions().calls(),
        vec![
            WslcAction::StartSession("wslc-cli-<USER>".into()),
            WslcAction::StartContainer {
                session: "wslc-cli-<USER>".into(),
                id: "web".into()
            },
        ]
    );
    assert_eq!(
        f.batch_outcome(cx),
        Some(TaskOutcome::WorkloadAutoStart {
            succeeded: 3,
            failed: 0,
            skipped: 0
        })
    );
    let parent_id = f.batch_id(cx);
    cx.read(|cx| {
        let tasks = f.coordinator.read(cx).stores().tasks().read(cx);
        assert_eq!(
            tasks
                .records()
                .iter()
                .filter(|r| r.parent_id == Some(parent_id))
                .count(),
            3
        );
    });
}

#[gpui_kit::test]
fn workload_batch_cancellation_keeps_two_started_children_and_skips_the_queue(
    cx: &mut TestAppContext,
) {
    let (release, gate) = mpsc::channel();
    let gateway = Arc::new(GatedKeepalive {
        fake: FakeWslGateway::default(),
        entered: Default::default(),
        active: Default::default(),
        peak: Default::default(),
        gate: Mutex::new(gate),
    });
    let distros = ["Ubuntu", "Debian", "Fedora"]
        .into_iter()
        .map(|name| {
            let mut d = WslDistro::new(name, WslVersion::Wsl2);
            d.state = DistroState::Running;
            d
        })
        .collect();
    gateway.fake.discovery().set_response(ready_snap(distros));
    let mut settings = AppSettings::default();
    settings.autostart_wsl_distros = vec!["Ubuntu".into(), "Debian".into(), "Fedora".into()];
    let f = AutostartFixture::with(cx, Some(gateway.clone()), None, settings);
    f.trigger(cx);
    wait_app(cx, |_| gateway.entered.load(Ordering::SeqCst) == 2);
    assert_eq!(gateway.peak.load(Ordering::SeqCst), 2);
    f.cancel_batch(cx);
    assert_eq!(gateway.fake.actions().calls().len(), 2);
    release.send(()).unwrap();
    release.send(()).unwrap();
    f.wait_batch(cx, TaskState::Cancelled);
    cx.read(|cx| assert_eq!(cx.global::<AppServices>().keepalive_distros().count(), 2));
    assert_eq!(
        f.batch_outcome(cx),
        Some(TaskOutcome::WorkloadAutoStart {
            succeeded: 2,
            failed: 0,
            skipped: 1
        })
    );
    assert_eq!(gateway.entered.load(Ordering::SeqCst), 2);
}

#[gpui_kit::test]
fn a_pre_start_snapshot_cannot_release_a_new_keepalive_or_replace_the_running_state(
    cx: &mut TestAppContext,
) {
    for command in [
        None,
        Some(DistroCommand::Start),
        Some(DistroCommand::Restart),
    ] {
        let (release, gate) = mpsc::channel();
        let gateway = Arc::new(DelayedSnapshot {
            fake: FakeWslGateway::default(),
            queries: Default::default(),
            gate: Mutex::new(gate),
        });
        let mut distro = WslDistro::new("Ubuntu", WslVersion::Wsl2);
        if command == Some(DistroCommand::Restart) {
            distro.state = DistroState::Running;
        }
        gateway
            .fake
            .discovery()
            .set_response(ready_snap(vec![distro.clone()]));
        let f = AutostartFixture::with(cx, Some(gateway.clone()), None, ubuntu_settings());
        let wsl = f.coordinator.read_with(cx, |c, _| c.stores().wsl().clone());
        wsl.update(cx, |s, cx| s.request_refresh(cx));
        wait_app(cx, |_| gateway.queries.load(Ordering::SeqCst) == 1);
        if let Some(command) = command {
            f.coordinator
                .update(cx, |c, cx| {
                    c.instant_wsl(
                        distro,
                        command,
                        WslConfirmation::default().with_interruption(),
                        cx,
                    )
                })
                .unwrap();
            wait_app(cx, |cx| !wsl.read(cx).is_action_pending("Ubuntu"));
            cx.read(|cx| assert!(wsl.read(cx).action_error().is_none()));
        } else {
            f.trigger(cx);
            f.wait_batch(cx, TaskState::Succeeded);
        }
        release.send(()).unwrap();
        wait_app(cx, |cx| !wsl.read(cx).is_refreshing());
        cx.read(|cx| {
            assert_eq!(
                cx.global::<AppServices>().keepalive_distros().count(),
                1,
                "{command:?}"
            );
            assert_eq!(
                wsl.read(cx).snapshot().distros[0].state,
                DistroState::Running
            );
        });
    }
}

#[gpui_kit::test]
fn cancelling_during_discovery_skips_the_distro_before_the_start_command(cx: &mut TestAppContext) {
    let (release, gate) = mpsc::channel();
    let gateway = Arc::new(DelayedSnapshot {
        fake: FakeWslGateway::default(),
        queries: Default::default(),
        gate: Mutex::new(gate),
    });
    gateway
        .fake
        .discovery()
        .set_response(ready_snap(vec![WslDistro::new("Ubuntu", WslVersion::Wsl2)]));
    let f = AutostartFixture::with(cx, Some(gateway.clone()), None, ubuntu_settings());
    f.trigger(cx);
    wait_app(cx, |_| gateway.queries.load(Ordering::SeqCst) == 1);
    f.cancel_batch(cx);
    release.send(()).unwrap();
    f.wait_batch(cx, TaskState::Cancelled);
    assert!(gateway.fake.actions().calls().is_empty());
}

#[gpui_kit::test]
fn cancelling_before_the_plan_arrives_counts_unstarted_items_as_skipped(cx: &mut TestAppContext) {
    let (release, gate) = mpsc::channel();
    let gateway = Arc::new(DelayedPlan {
        entered: Default::default(),
        gate: Mutex::new(gate),
    });
    let mut settings = ubuntu_settings();
    settings.autostart_wslc_default_session = true;
    let f = AutostartFixture::with(cx, None, Some(gateway.clone()), settings);
    f.trigger(cx);
    wait_app(cx, |_| gateway.entered.load(Ordering::SeqCst));
    f.cancel_batch(cx);
    release.send(()).unwrap();
    f.wait_batch(cx, TaskState::Cancelled);
    assert_eq!(
        f.batch_outcome(cx),
        Some(TaskOutcome::WorkloadAutoStart {
            succeeded: 0,
            failed: 0,
            skipped: 2
        })
    );
    assert!(f.wsl.actions().calls().is_empty());
}

#[gpui_kit::test]
fn distro_migration_releases_keepalive_on_the_worker_before_running_the_job(
    cx: &mut TestAppContext,
) {
    let f = AutostartFixture::new(cx);
    let released = Arc::new(Mutex::new(None));
    let main_thread = std::thread::current().id();
    cx.update(|cx| {
        cx.global_mut::<AppServices>()
            .register_keepalive("uBuNtU", KeepaliveProbe(released.clone()))
    });
    let observed = released.clone();
    let id = f
        .coordinator
        .update(cx, |c, cx| {
            c.submit(
                TaskRequest::new(
                    TaskKind::DistroMigration,
                    TaskTarget::WslDistro("Ubuntu".into()),
                ),
                TaskJob::new(move |_| {
                    if observed.lock().unwrap().is_none() {
                        return Err(DomainError::new(ErrorKind::CommandFailed));
                    }
                    Ok(())
                }),
                cx,
            )
        })
        .unwrap();
    wait_app(cx, |cx| {
        f.coordinator
            .read(cx)
            .stores()
            .tasks()
            .read(cx)
            .records()
            .iter()
            .any(|r| r.id == id && !matches!(r.state, TaskState::Queued | TaskState::Running))
    });
    assert_eq!(
        f.coordinator.read_with(cx, |c, cx| {
            c.stores()
                .tasks()
                .read(cx)
                .records()
                .iter()
                .find(|r| r.id == id)
                .unwrap()
                .state
        }),
        TaskState::Succeeded
    );
    assert_ne!(*released.lock().unwrap(), Some(main_thread));
    assert!(released.lock().unwrap().is_some());
    cx.read(|cx| assert_eq!(cx.global::<AppServices>().keepalive_distros().count(), 0));
}

#[gpui_kit::test]
fn cancelling_during_retry_backoff_prevents_the_next_start_attempt(cx: &mut TestAppContext) {
    let f = AutostartFixture::new(cx);
    f.wsl
        .actions()
        .fail_next(DomainError::new(ErrorKind::CommandTimeout));
    f.trigger(cx);
    wait_app(cx, |_| f.wsl.actions().calls().len() == 1);
    f.cancel_batch(cx);
    f.wait_batch(cx, TaskState::Cancelled);
    assert_eq!(f.wsl.actions().calls().len(), 1);
}
