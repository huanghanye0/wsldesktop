use crate::support::{ServiceSetup, TestDir, install_coordinator, lock_ui, wait_app, wait_until};
use gpui_kit::{
    AnyWindowHandle, App, Entity, SystemNotificationResponse, TestAppContext, Window,
    component::WindowExt, px, test::TestWindowExt,
};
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
    navigation::Route, refresh::RefreshEpoch, services::AppServices, shell::CloseIntent,
};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    ports::{
        CancellationToken, WslcAction, WslcEnvironment, WslcGateway, WslcResource, WslcSession,
        WslcSnapshot,
    },
    resource_lock::WslcResourceKind,
    settings::{AppSettings, CloseAction, LocalePreference, WindowState},
    task::{TaskId, TaskKind, TaskState, TaskTarget},
    task_engine::TaskRequest,
    test_support::{FakeHostIntegration, FakeWslGateway, FakeWslcGateway},
    tray::TrayAction,
};

struct KeepaliveDropRecord(Arc<Mutex<Option<std::thread::ThreadId>>>);
impl Drop for KeepaliveDropRecord {
    fn drop(&mut self) {
        *self.0.lock().unwrap() = Some(std::thread::current().id());
    }
}

struct DesktopFixture {
    dir: TestDir,
    desktop: Entity<DesktopRuntime>,
    coordinator: Entity<AppCoordinator>,
    host: Arc<FakeHostIntegration>,
    wsl: Arc<FakeWslGateway>,
    wslc: Arc<FakeWslcGateway>,
}

impl DesktopFixture {
    fn new(cx: &mut TestAppContext, locale: LocalePreference, width: u32, height: u32) -> Self {
        Self::with_wslc(cx, locale, width, height, None)
    }

    fn with_wslc(
        cx: &mut TestAppContext,
        locale: LocalePreference,
        width: u32,
        height: u32,
        gateway: Option<Arc<dyn WslcGateway>>,
    ) -> Self {
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            wsldesktop_app::shell::init(cx);
        });
        let dir = TestDir::new();
        let (host, wsl, wslc) = (
            Arc::new(FakeHostIntegration::default()),
            Arc::new(FakeWslGateway::default()),
            Arc::new(FakeWslcGateway::default()),
        );
        let mut settings = AppSettings::default();
        settings.locale_preference = locale;
        settings.close_action = CloseAction::MinimizeToTray;
        let coordinator = install_coordinator(
            cx,
            &dir,
            ServiceSetup {
                wsl: wsl.clone(),
                wslc: gateway.unwrap_or_else(|| wslc.clone()),
                host: host.clone(),
                settings,
                ..Default::default()
            },
        );
        let desktop = cx.update(|cx| {
            let mut state = WindowState::default();
            state.width = width;
            state.height = height;
            DesktopRuntime::install(coordinator.clone(), state, Vec::new(), None, cx)
        });
        cx.run_until_parked();
        desktop.update(cx, |d, cx| d.show_main_window(cx)).unwrap();
        cx.run_until_parked();
        Self {
            dir,
            desktop,
            coordinator,
            host,
            wsl,
            wslc,
        }
    }

    fn window(&self, cx: &TestAppContext) -> AnyWindowHandle {
        self.desktop.read_with(cx, |d, _| d.main_window()).unwrap()
    }

    fn draw_win<R>(
        &self,
        cx: &mut TestAppContext,
        f: impl FnOnce(&mut Window, &mut App) -> R,
    ) -> R {
        self.window(cx)
            .update(cx, |_, w, cx| {
                let _ = w.draw(cx);
                f(w, cx)
            })
            .unwrap()
    }

    fn wait_win(&self, cx: &mut TestAppContext, open: bool) {
        wait_app(cx, |cx| {
            self.desktop.read(cx).main_window().is_some() == open
        });
    }

    fn hide(&self, cx: &mut TestAppContext) {
        self.desktop
            .update(cx, |d, cx| d.request_departure(CloseIntent::Hide, cx));
        self.wait_win(cx, false);
    }

    fn click(&self, cx: &mut TestAppContext, id: &'static str) {
        self.draw_win(cx, |w, cx| w.click(id, cx));
        cx.run_until_parked();
    }

    fn toggle_check_three(&self, cx: &mut TestAppContext, id: &'static str) {
        for expected in [true, false, true] {
            self.click(cx, id);
            self.draw_win(cx, |w, _| assert_eq!(w.find(id).checked(), Some(expected)));
        }
    }

    fn set_ask_close(&self, cx: &mut TestAppContext) {
        let s = self
            .coordinator
            .read_with(cx, |c, _| c.stores().settings().clone());
        s.update(cx, |s, cx| {
            let mut prefs = s.preferences().clone();
            prefs.close_action = CloseAction::Ask;
            s.set_preferences(prefs, cx);
        });
    }

    fn submit_task(&self, cx: &mut TestAppContext, kind: TaskKind, job: TaskJob) -> TaskId {
        self.coordinator
            .update(cx, |c, cx| {
                c.submit(
                    TaskRequest::new(kind, TaskTarget::WslDistro("Ubuntu".into())),
                    job,
                    cx,
                )
            })
            .unwrap()
    }

    fn wait_task(&self, cx: &mut TestAppContext, id: TaskId, state: TaskState) {
        wait_app(cx, |cx| {
            self.coordinator
                .read(cx)
                .stores()
                .tasks()
                .read(cx)
                .records()
                .iter()
                .any(|r| r.id == id && r.state == state)
        });
    }

    fn close_window(&self, cx: &mut TestAppContext) {
        self.window(cx)
            .update(cx, |_, w, _| w.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
}

#[cfg(windows)]
fn invoke_shutdown_client(
    cx: &mut TestAppContext,
    namespace: String,
    before_receive: impl FnOnce(&mut TestAppContext),
) -> wsldesktop_core::instance::ShutdownOutcome {
    let (reply, result) = mpsc::channel();
    let client = std::thread::spawn(move || {
        reply
            .send(wsldesktop_adapters::instance::SingleInstance::shutdown_running(&namespace))
            .unwrap()
    });
    before_receive(cx);
    let mut outcome = None;
    wait_until(cx, "shutdown client outcome", |_| {
        if let Ok(res) = result.try_recv() {
            outcome = Some(res.unwrap());
            true
        } else {
            false
        }
    });
    client.join().unwrap();
    outcome.unwrap()
}

#[cfg(windows)]
#[gpui_kit::test]
fn installer_shutdown_flushes_hidden_state_and_releases_keepalive_and_tray(
    cx: &mut TestAppContext,
) {
    use wsldesktop_adapters::instance::SingleInstance;
    use wsldesktop_core::instance::ShutdownOutcome;
    let _guard = lock_ui();
    let f = DesktopFixture::new(cx, LocalePreference::En, 960, 620);
    f.hide(cx);
    let dropped = Arc::new(Mutex::new(None));
    cx.update(|cx| {
        cx.global_mut::<AppServices>()
            .register_keepalive("Ubuntu", KeepaliveDropRecord(dropped.clone()))
    });
    let namespace = format!("WSLDesktop.Upgrade.Idle.{}", std::process::id());
    let primary = SingleInstance::acquire(&namespace).unwrap().unwrap();
    f.desktop
        .update(cx, |d, cx| d.bind_shutdown(primary.shutdown_requests(), cx));
    let outcome = invoke_shutdown_client(cx, namespace, |cx| {
        wait_app(cx, |_| !f.host.tray().is_registered());
    });
    assert_eq!(outcome, ShutdownOutcome::Completed);
    assert_ne!(
        dropped.lock().unwrap().unwrap(),
        std::thread::current().id()
    );
    assert!(f.desktop.read_with(cx, |d, _| d.main_window()).is_none());
    assert!(f.dir.path().join("settings.json").is_file());
    assert!(f.dir.path().join("tasks-history.json").is_file());
    assert!(f.wsl.actions().calls().is_empty());
    assert!(f.wslc.actions().calls().is_empty());
}

#[cfg(windows)]
#[gpui_kit::test]
fn installer_shutdown_completes_when_tray_fails_during_negotiated_exit(cx: &mut TestAppContext) {
    use wsldesktop_adapters::instance::SingleInstance;
    use wsldesktop_core::{
        error::{DomainError, ErrorKind},
        instance::ShutdownOutcome,
        settings::WindowState,
    };
    let _guard = lock_ui();
    let f = DesktopFixture::new(cx, LocalePreference::En, 960, 620);
    f.hide(cx);
    // Simulate cold-start default WindowState (x/y unset) so an unexpected tray-fallback
    // window open during shutdown produces different bounds than the saved state.
    let cold_desktop = cx.update(|cx| {
        DesktopRuntime::install(
            f.coordinator.clone(),
            WindowState::default(),
            Vec::new(),
            None,
            cx,
        )
    });
    let namespace = format!("WSLDesktop.Upgrade.TrayFail.{}", std::process::id());
    let primary = SingleInstance::acquire(&namespace).unwrap().unwrap();
    cold_desktop.update(cx, |d, cx| d.bind_shutdown(primary.shutdown_requests(), cx));
    let tray = f.host.tray().clone();
    let outcome = invoke_shutdown_client(cx, namespace, |cx| {
        wait_until(cx, "shutdown departure started", |cx| {
            cold_desktop.read_with(cx, |d, _| d.is_departing())
        });
        tray.report_status(Err(DomainError::new(ErrorKind::CommandFailed)));
        cx.run_until_parked();
    });
    assert_eq!(outcome, ShutdownOutcome::Completed);
    assert!(cold_desktop.read_with(cx, |d, _| d.main_window()).is_none());
}

#[cfg(windows)]
#[gpui_kit::test]
fn installer_shutdown_preserves_dirty_drafts_and_active_tasks_and_reveals_the_reason(
    cx: &mut TestAppContext,
) {
    use wsldesktop_adapters::instance::SingleInstance;
    use wsldesktop_core::instance::ShutdownOutcome;
    let _guard = lock_ui();
    for (ix, locale) in [LocalePreference::En, LocalePreference::ZhCn]
        .into_iter()
        .enumerate()
    {
        let f = DesktopFixture::new(cx, locale, 960, 620);
        let namespace = format!("WSLDesktop.Upgrade.Blocked.{}.{}", std::process::id(), ix);
        let primary = SingleInstance::acquire(&namespace).unwrap().unwrap();
        f.desktop
            .update(cx, |d, cx| d.bind_shutdown(primary.shutdown_requests(), cx));
        let view = f
            .desktop
            .read_with(cx, |d, _| d.main_view())
            .unwrap()
            .upgrade()
            .unwrap();
        let draft = view.update(cx, |v, _| v.register_draft());
        draft.set_dirty(true);
        for kind in [None, Some(TaskKind::WslImport), Some(TaskKind::WslExport)] {
            let (release, gate) = mpsc::channel();
            let id = kind.map(|kind| {
                draft.set_dirty(false);
                f.hide(cx);
                f.submit_task(
                    cx,
                    kind,
                    TaskJob::new(move |_| {
                        gate.recv_timeout(Duration::from_secs(10)).unwrap();
                        Ok(())
                    }),
                )
            });
            let outcome = invoke_shutdown_client(cx, namespace.clone(), |_| {});
            assert_eq!(
                outcome,
                match kind {
                    None => ShutdownOutcome::DirtyDraft,
                    Some(TaskKind::WslImport) => ShutdownOutcome::NonInterruptible,
                    _ => ShutdownOutcome::ActiveTasks,
                }
            );
            assert!(f.host.tray().is_registered());
            assert!(SingleInstance::acquire(&namespace).unwrap().is_none());
            f.window(cx)
                .update(cx, |_, w, cx| assert!(!w.notifications(cx).is_empty()))
                .unwrap();
            if let Some(id) = id {
                release.send(()).unwrap();
                f.wait_task(cx, id, TaskState::Succeeded);
            } else {
                assert!(draft.has_unsaved_changes());
            }
        }
        f.close_window(cx);
        assert!(f.wsl.actions().calls().is_empty());
        assert!(f.wslc.actions().calls().is_empty());
    }
}

#[gpui_kit::test]
fn hidden_task_failure_notification_restores_window_and_error_details(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for locale in [LocalePreference::En, LocalePreference::ZhCn] {
        let f = DesktopFixture::new(cx, locale, 960, 620);
        f.hide(cx);
        let before = cx.shown_system_notifications().len();
        let task = f.submit_task(
            cx,
            TaskKind::WslExport,
            TaskJob::new(|_| Err(DomainError::new(ErrorKind::CommandFailed))),
        );
        f.wait_task(cx, task, TaskState::Failed);
        cx.run_until_parked();
        assert!(cx.shown_system_notifications().len() > before);
        let notice = cx.shown_system_notifications().last().unwrap().clone();
        assert_eq!(
            notice.tag.as_ref(),
            format!("wsldesktop/task-failed/{}", task.value())
        );
        assert!(f.desktop.read_with(cx, |d, _| d.main_window().is_none()));
        cx.simulate_system_notification_response(SystemNotificationResponse {
            tag: notice.tag,
            action_id: None,
        });
        f.wait_win(cx, true);
        f.draw_win(cx, |w, _| {
            assert!(w.try_find("error-details-dialog").is_some())
        });
        assert!(f.wsl.actions().calls().is_empty());
        assert!(f.wslc.actions().calls().is_empty());
        f.close_window(cx);
    }
}

struct GatedTrayWslc {
    fake: FakeWslcGateway,
    entered: AtomicUsize,
    gate: Mutex<mpsc::Receiver<()>>,
    queries: Mutex<Vec<(String, WslcResourceKind)>>,
}
impl WslcGateway for GatedTrayWslc {
    fn discover(&self) -> DomainResult<WslcSnapshot> {
        let snapshot = WslcGateway::discover(&self.fake);
        self.entered.fetch_add(1, Ordering::SeqCst);
        self.gate
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        snapshot
    }
    fn list_resources(&self, _: &str) -> DomainResult<Vec<WslcResource>> {
        panic!("tray refresh must scope the resource kind");
    }
    fn list_resource_kind(
        &self,
        session: &str,
        kind: WslcResourceKind,
    ) -> DomainResult<Vec<WslcResource>> {
        self.queries.lock().unwrap().push((session.into(), kind));
        Ok(vec![
            WslcResource::new(session, kind, "new-container", "web").with_properties(
                serde_json::Map::from_iter([("State".into(), "running".into())]),
            ),
        ])
    }
    fn execute(&self, _: &WslcAction, _: &CancellationToken) -> DomainResult<()> {
        panic!("tray refresh must never mutate a workload");
    }
}

#[gpui_kit::test]
fn tray_refresh_waits_for_fresh_accessibility_and_queries_only_containers(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let (release, gate) = mpsc::channel();
    let gateway = Arc::new(GatedTrayWslc {
        fake: FakeWslcGateway::default(),
        entered: Default::default(),
        gate: Mutex::new(gate),
        queries: Default::default(),
    });
    let mut old = WslcSnapshot::new(WslcEnvironment::Ready);
    let mut session = WslcSession::new("stale-session");
    session.is_active = true;
    old.sessions = vec![session];
    gateway.fake.discovery().set_response(old.clone());
    let f = DesktopFixture::with_wslc(cx, LocalePreference::En, 960, 620, Some(gateway.clone()));
    let wslc = f
        .coordinator
        .read_with(cx, |c, _| c.stores().wslc().clone());
    f.hide(cx);
    wslc.update(cx, |s, cx| {
        s.apply_snapshot(RefreshEpoch::new(1), Ok(old), cx);
        s.request_refresh(cx);
    });
    wait_app(cx, |_| gateway.entered.load(Ordering::SeqCst) == 1);
    f.host.tray().action(TrayAction::Refresh);
    f.host.tray().action(TrayAction::Refresh);
    cx.run_until_parked();
    assert!(gateway.queries.lock().unwrap().is_empty());
    assert_eq!(gateway.entered.load(Ordering::SeqCst), 1);
    let mut fresh = WslcSnapshot::new(WslcEnvironment::Ready);
    fresh.sessions = ["active-session", "stopped-session", "denied-session"]
        .into_iter()
        .map(|name| {
            let mut s = WslcSession::new(name);
            s.is_active = name != "stopped-session";
            s.is_accessible = name != "denied-session";
            s
        })
        .collect();
    gateway.fake.discovery().set_response(fresh);
    release.send(()).unwrap();
    wait_app(cx, |_| gateway.entered.load(Ordering::SeqCst) == 2);
    assert!(gateway.queries.lock().unwrap().is_empty());
    release.send(()).unwrap();
    wait_app(cx, |_| !gateway.queries.lock().unwrap().is_empty());
    wait_app(cx, |cx| {
        f.host
            .tray()
            .snapshots()
            .calls()
            .last()
            .is_some_and(|s| s.wslc_entries.len() == 1)
            && wslc.read(cx).resources("active-session").is_some()
    });
    assert_eq!(
        *gateway.queries.lock().unwrap(),
        vec![("active-session".into(), WslcResourceKind::Container)]
    );
    assert!(f.desktop.read_with(cx, |d, _| d.main_window().is_none()));
    gateway
        .fake
        .discovery()
        .set_response(WslcSnapshot::new(WslcEnvironment::Standby));
    f.host.tray().action(TrayAction::Refresh);
    wait_app(cx, |_| gateway.entered.load(Ordering::SeqCst) == 3);
    release.send(()).unwrap();
    wait_app(cx, |cx| {
        wslc.read(cx).snapshot().environment == WslcEnvironment::Standby
    });
    cx.executor().advance_clock(Duration::from_secs(90));
    cx.run_until_parked();
    assert_eq!(gateway.entered.load(Ordering::SeqCst), 3);
    assert_eq!(gateway.queries.lock().unwrap().len(), 1);
    assert!(
        f.host
            .tray()
            .snapshots()
            .calls()
            .last()
            .unwrap()
            .wslc_entries
            .is_empty()
    );
}

#[gpui_kit::test]
fn hiding_releases_the_production_view_and_rebuilding_preserves_all_five_stores(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    for (locale, width, height) in [
        (LocalePreference::En, 960, 620),
        (LocalePreference::ZhCn, 1280, 800),
    ] {
        let f = DesktopFixture::new(cx, locale, width, height);
        let stores = f.coordinator.read_with(cx, |c, _| c.stores().clone());
        f.click(cx, "nav-tasks");
        let old_view = f.desktop.read_with(cx, |d, _| d.main_view()).unwrap();
        f.desktop.update(cx, |d, cx| d.request_close(cx));
        f.wait_win(cx, false);
        assert!(old_view.upgrade().is_none());
        wait_until(cx, "in-flight discoveries settled after hide", |cx| {
            !stores.wsl().read_with(cx, |s, _| s.is_refreshing())
                && !stores.wslc().read_with(cx, |s, _| s.is_refreshing())
        });
        let calls = (
            f.wsl.discovery().calls().len(),
            f.wslc.discovery().calls().len(),
        );
        cx.executor().advance_clock(Duration::from_secs(30));
        cx.run_until_parked();
        assert_eq!(
            calls,
            (
                f.wsl.discovery().calls().len(),
                f.wslc.discovery().calls().len()
            )
        );
        assert!(f.wslc.streams().calls().is_empty());
        f.host.tray().action(TrayAction::ShowMainWindow);
        f.wait_win(cx, true);
        f.coordinator.read_with(cx, |c, cx| {
            let cur = c.stores();
            assert_eq!(cur.settings(), stores.settings());
            assert_eq!(cur.navigation(), stores.navigation());
            assert_eq!(cur.wsl(), stores.wsl());
            assert_eq!(cur.wslc(), stores.wslc());
            assert_eq!(cur.tasks(), stores.tasks());
            assert_eq!(cur.navigation().read(cx).route(), Route::Tasks);
        });
        cx.read(|cx| {
            let saved = cx
                .global::<AppServices>()
                .persistence()
                .load_window_state()
                .unwrap();
            assert_eq!((saved.value().width, saved.value().height), (width, height));
        });
        f.close_window(cx);
    }
}

#[gpui_kit::test]
fn a_tray_shutdown_rebuilds_the_main_window_and_requires_confirmation(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let f = DesktopFixture::new(cx, LocalePreference::En, 960, 620);
    f.hide(cx);
    f.host.tray().action(TrayAction::ShutdownWsl);
    f.wait_win(cx, true);
    f.draw_win(cx, |w, _| assert_eq!(w.find_all("ok").len(), 1));
    assert!(f.wsl.actions().calls().is_empty());
}

#[gpui_kit::test]
fn a_dirty_draft_prevents_tray_hiding_until_it_is_discarded(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let f = DesktopFixture::new(cx, LocalePreference::En, 960, 620);
    let view = f
        .desktop
        .read_with(cx, |d, _| d.main_view())
        .unwrap()
        .upgrade()
        .unwrap();
    let draft = view.update(cx, |v, _| v.register_draft());
    draft.set_dirty(true);
    f.desktop.update(cx, |d, cx| d.request_close(cx));
    assert!(f.desktop.read_with(cx, |d, _| d.main_window()).is_some());
    f.click(cx, "ok");
    f.wait_win(cx, false);
    assert!(!view.read_with(cx, |v, _| v.has_unsaved_changes()));
}

#[gpui_kit::test]
fn non_interruptible_tasks_block_quit_but_allow_hiding(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let f = DesktopFixture::new(cx, LocalePreference::En, 960, 620);
    let (release, gate) = mpsc::channel();
    let id = f.submit_task(
        cx,
        TaskKind::WslImport,
        TaskJob::new(move |_| {
            gate.recv_timeout(Duration::from_secs(5)).unwrap();
            Ok(())
        }),
    );
    f.desktop
        .update(cx, |d, cx| d.request_departure(CloseIntent::Quit, cx));
    f.draw_win(cx, |w, _| {
        assert_eq!(w.find_all("desktop-blocked-hide").len(), 1);
        assert!(w.find_all("desktop-suppress-keepalive").is_empty());
    });
    f.click(cx, "desktop-blocked-hide");
    f.wait_win(cx, false);
    assert!(f.host.tray().is_registered());
    f.host.tray().action(TrayAction::RequestQuit);
    f.wait_win(cx, true);
    f.draw_win(cx, |w, _| {
        assert_eq!(w.find_all("desktop-blocked-hide").len(), 1)
    });
    f.click(cx, "desktop-blocked-hide");
    f.wait_win(cx, false);
    release.send(()).unwrap();
    f.wait_task(cx, id, TaskState::Succeeded);
}

#[gpui_kit::test]
fn remembered_close_choice_is_saved_and_reused_after_rebuilding(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let f = DesktopFixture::new(cx, LocalePreference::En, 960, 620);
    f.set_ask_close(cx);
    f.desktop.update(cx, |d, cx| d.request_close(cx));
    f.toggle_check_three(cx, "desktop-remember");
    f.click(cx, "desktop-hide");
    f.wait_win(cx, false);
    wait_app(cx, |cx| {
        cx.global::<AppServices>()
            .persistence()
            .load_settings(&AppSettings::default())
            .unwrap()
            .value()
            .close_action
            == CloseAction::MinimizeToTray
    });
    f.host.tray().action(TrayAction::ShowMainWindow);
    f.wait_win(cx, true);
    f.desktop.update(cx, |d, cx| d.request_close(cx));
    f.wait_win(cx, false);
}

#[gpui_kit::test]
fn cancelling_for_exit_waits_for_cleanup_then_flushes_history_and_removes_the_tray(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    let f = DesktopFixture::new(cx, LocalePreference::En, 960, 620);
    let cleaned = Arc::new(AtomicBool::new(false));
    let cleanup_flag = cleaned.clone();
    let (release, gate) = mpsc::channel();
    let id = f.submit_task(
        cx,
        TaskKind::WslExport,
        TaskJob::new(move |_| {
            gate.recv_timeout(Duration::from_secs(5)).unwrap();
            Ok(())
        })
        .with_cleanup(move || {
            cleanup_flag.store(true, Ordering::SeqCst);
            Ok(())
        }),
    );
    f.desktop
        .update(cx, |d, cx| d.request_departure(CloseIntent::Quit, cx));
    f.click(cx, "ok");
    assert!(f.host.tray().is_registered());
    assert!(!cleaned.load(Ordering::SeqCst));
    assert!(f.desktop.read_with(cx, |d, _| d.main_window()).is_some());
    release.send(()).unwrap();
    wait_app(cx, |_| !f.host.tray().is_registered());
    assert!(cleaned.load(Ordering::SeqCst));
    cx.read(|cx| {
        let history = cx
            .global::<AppServices>()
            .persistence()
            .load_task_history()
            .unwrap();
        assert!(
            history
                .value()
                .records()
                .iter()
                .any(|t| t.id == id && t.state == TaskState::Cancelled)
        );
    });
}

#[gpui_kit::test]
fn failed_window_state_persistence_keeps_the_window_open_until_retry(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let f = DesktopFixture::new(cx, LocalePreference::En, 960, 620);
    let path = f.dir.path().join("window-state.json");
    std::fs::create_dir(&path).unwrap();
    f.desktop.update(cx, |d, cx| d.request_close(cx));
    wait_until(cx, "persistence failure notification", |cx| {
        f.window(cx)
            .update(cx, |_, w, cx| !w.notifications(cx).is_empty())
            .unwrap()
    });
    assert!(f.host.tray().is_registered());
    std::fs::remove_dir(&path).unwrap();
    f.desktop.update(cx, |d, cx| d.request_close(cx));
    f.wait_win(cx, false);
    assert!(path.is_file());
}

#[gpui_kit::test]
fn quitting_releases_keepalive_off_the_ui_thread_and_saves_the_prompt_preference(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    let f = DesktopFixture::new(cx, LocalePreference::En, 960, 620);
    let dropped = Arc::new(Mutex::new(None));
    cx.update(|cx| {
        cx.global_mut::<AppServices>()
            .register_keepalive("Ubuntu", KeepaliveDropRecord(dropped.clone()))
    });
    f.desktop
        .update(cx, |d, cx| d.request_departure(CloseIntent::Quit, cx));
    f.toggle_check_three(cx, "desktop-suppress-keepalive");
    f.click(cx, "ok");
    wait_app(cx, |_| !f.host.tray().is_registered());
    assert_ne!(
        dropped.lock().unwrap().unwrap(),
        std::thread::current().id()
    );
    cx.read(|cx| {
        assert!(
            cx.global::<AppServices>()
                .persistence()
                .load_settings(&AppSettings::default())
                .unwrap()
                .value()
                .suppress_keepalive_exit_prompt
        );
    });
}

#[gpui_kit::test]
fn close_prompt_renders_centered_without_overlap_and_cancels_cleanly(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for locale in [LocalePreference::En, LocalePreference::ZhCn] {
        let f = DesktopFixture::new(cx, locale, 960, 620);
        f.set_ask_close(cx);
        f.desktop.update(cx, |d, cx| d.request_close(cx));
        f.draw_win(cx, |w, _| {
            let dialog = w.find("desktop-close-dialog").bounds();
            let cancel = w.find("desktop-close-cancel").bounds();
            let quit = w.find("desktop-quit").bounds();
            let hide = w.find("desktop-hide").bounds();
            let remember = w.find("desktop-remember").bounds();
            assert!(dialog.size.width > px(300.));
            assert!(remember.top() >= dialog.top() && remember.bottom() <= dialog.bottom());
            assert!(cancel.right() <= quit.left() && quit.right() <= hide.left());
        });
        f.click(cx, "desktop-close-cancel");
        f.draw_win(cx, |w, _| {
            assert!(w.try_find("desktop-close-dialog").is_none())
        });
        assert!(f.desktop.read_with(cx, |d, _| d.main_window().is_some()));
    }
}

#[gpui_kit::test]
fn repeated_show_main_window_while_opening_creates_only_one_window(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let f = DesktopFixture::new(cx, LocalePreference::En, 960, 620);
    f.hide(cx);
    assert_eq!(cx.update(|cx| cx.windows().len()), 0);
    f.set_ask_close(cx);
    f.desktop.update(cx, |d, cx| {
        d.show_main_window(cx).unwrap();
        d.show_main_window(cx).unwrap();
        d.request_close(cx);
    });
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| cx.windows().len()), 1);
    f.draw_win(cx, |w, _| {
        assert!(w.find("desktop-close-dialog").visible());
    });
}
