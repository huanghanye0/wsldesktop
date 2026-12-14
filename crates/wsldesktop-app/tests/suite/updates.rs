use crate::support::{ServiceSetup, TestDir, install_coordinator, wait_until};
use gpui_kit::{Entity, TestAppContext};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};
use wsldesktop_app::{
    coordinator::{AppCoordinator, CoordinatorEvent},
    features::settings::{UpdateCheckState, UpdateInstallState},
    services::AppServices,
};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    ports::{
        CancellationToken, ReleaseAsset, ReleaseInfo, UpdateCheckerPort, UpdateDownloadOutcome,
        UpdateDownloadRequest, UpdateInstallMode, UpdateProgressSink, UpdateRequest,
    },
    settings::AppSettings,
    test_support::FakeUpdateCheckerPort,
};

fn install_updates(
    cx: &mut TestAppContext,
    dir: &TestDir,
    updates: Arc<dyn UpdateCheckerPort>,
    settings: AppSettings,
) -> Entity<AppCoordinator> {
    cx.executor().allow_parking();
    install_coordinator(
        cx,
        dir,
        ServiceSetup {
            updates,
            settings,
            ..Default::default()
        },
    )
}

#[gpui_kit::test]
fn automatic_checks_wait_fifteen_seconds_and_hidden_windows_never_poll(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let checker = Arc::new(FakeUpdateCheckerPort::default());
    let coordinator = install_updates(cx, &dir, checker.clone(), AppSettings::default());
    coordinator.update(cx, |c, cx| c.set_update_window_open(true, cx));
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(14));
    cx.run_until_parked();
    assert!(checker.calls().is_empty());
    cx.executor().advance_clock(Duration::from_secs(1));
    wait_until(cx, "up to date", |cx| {
        coordinator.read_with(cx, |c, cx| {
            matches!(
                c.stores().settings().read(cx).update_check(),
                UpdateCheckState::UpToDate
            )
        })
    });
    assert_eq!(checker.calls().len(), 1);
    coordinator.update(cx, |c, cx| c.set_update_window_open(false, cx));
    cx.executor()
        .advance_clock(Duration::from_secs(26 * 60 * 60));
    cx.run_until_parked();
    assert_eq!(checker.calls().len(), 1);
    coordinator.update(cx, |c, cx| c.set_update_window_open(true, cx));
    cx.run_until_parked();
    assert_eq!(checker.calls().len(), 1);
    let store = coordinator.read_with(cx, |c, _| c.stores().settings().clone());
    store.update(cx, |s, cx| {
        let mut prefs = s.preferences().clone();
        prefs.last_update_check_at = Some(1);
        s.set_preferences(prefs, cx);
    });
    coordinator.update(cx, |c, cx| c.set_update_window_open(true, cx));
    wait_until(cx, "second check", |_| checker.calls().len() == 2);
}

#[gpui_kit::test]
fn disabling_update_checks_prevents_automatic_and_manual_requests(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let checker = Arc::new(FakeUpdateCheckerPort::default());
    let mut settings = AppSettings::default();
    settings.update_check_enabled = false;
    let coordinator = install_updates(cx, &dir, checker.clone(), settings);
    coordinator.update(cx, |c, cx| c.set_update_window_open(true, cx));
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(30));
    cx.run_until_parked();
    coordinator.update(cx, |c, cx| c.request_update_check(true, cx));
    cx.run_until_parked();
    assert!(checker.calls().is_empty());
    coordinator.read_with(cx, |c, cx| {
        let store = c.stores().settings().read(cx);
        assert!(matches!(store.update_check(), UpdateCheckState::Idle));
        assert!(store.preferences().last_update_check_at.is_none());
    });
}

#[gpui_kit::test]
fn automatic_errors_are_silent_manual_errors_inline_and_skips_persist(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let checker = Arc::new(FakeUpdateCheckerPort::default());
    checker.fail_next(DomainError::new(ErrorKind::CommandTimeout));
    let coordinator = install_updates(cx, &dir, checker.clone(), AppSettings::default());
    let store = coordinator.read_with(cx, |c, _| c.stores().settings().clone());
    coordinator.update(cx, |c, cx| c.set_update_window_open(true, cx));
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(15));
    wait_until(cx, "silent failure", |cx| {
        !matches!(
            store.read_with(cx, |s, _| s.update_check().clone()),
            UpdateCheckState::Checking
        ) && checker.calls().len() == 1
    });
    assert!(matches!(
        store.read_with(cx, |s, _| s.update_check().clone()),
        UpdateCheckState::Idle
    ));
    checker.fail_next(DomainError::new(ErrorKind::CommandTimeout));
    coordinator.update(cx, |c, cx| c.request_update_check(true, cx));
    wait_until(cx, "manual failure", |cx| {
        matches!(
            store.read_with(cx, |s, _| s.update_check().clone()),
            UpdateCheckState::Failed(_)
        )
    });
    let mut release = ReleaseInfo::default();
    release.version = "1.0.0".into();
    release.is_prerelease = true;
    checker.set_response(Some(release.clone()));
    coordinator.update(cx, |c, cx| c.request_update_check(true, cx));
    wait_until(cx, "prerelease ignored", |cx| {
        matches!(
            store.read_with(cx, |s, _| s.update_check().clone()),
            UpdateCheckState::UpToDate
        )
    });
    release.is_prerelease = false;
    checker.set_response(Some(release));
    coordinator.update(cx, |c, cx| c.request_update_check(true, cx));
    wait_until(cx, "update badge", |cx| {
        store.read_with(cx, |s, _| s.has_update_badge())
    });
    store.update(cx, |s, cx| {
        let mut prefs = s.preferences().clone();
        prefs.skipped_version = Some("1.0.0".into());
        s.set_preferences(prefs, cx);
    });
    assert!(!store.read_with(cx, |s, _| s.has_update_badge()));
    wait_until(cx, "persisted skip", |cx| {
        cx.read(|cx| {
            cx.global::<AppServices>()
                .persistence()
                .load_settings(&AppSettings::default())
                .unwrap()
                .value()
                .skipped_version
                .as_deref()
                == Some("1.0.0")
        })
    });
}

struct GatedChecker {
    entered: AtomicUsize,
    gate: Mutex<mpsc::Receiver<()>>,
}
impl UpdateCheckerPort for GatedChecker {
    fn check(&self, _: &UpdateRequest) -> DomainResult<Option<ReleaseInfo>> {
        self.entered.fetch_add(1, Ordering::SeqCst);
        self.gate
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        let mut release = ReleaseInfo::default();
        release.version = "1.0.0".into();
        Ok(Some(release))
    }
}

#[gpui_kit::test]
fn update_checks_are_single_flight_and_disabled_results_cannot_restore_the_badge(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let (release, gate) = mpsc::channel();
    let checker = Arc::new(GatedChecker {
        entered: Default::default(),
        gate: Mutex::new(gate),
    });
    let coordinator = install_updates(cx, &dir, checker.clone(), AppSettings::default());
    let store = coordinator.read_with(cx, |c, _| c.stores().settings().clone());
    coordinator.update(cx, |c, cx| {
        c.set_update_window_open(true, cx);
        c.request_update_check(true, cx);
    });
    wait_until(cx, "checker entered", |_| {
        checker.entered.load(Ordering::SeqCst) == 1
    });
    for _ in 0..5 {
        coordinator.update(cx, |c, cx| c.request_update_check(true, cx));
    }
    store.update(cx, |s, cx| {
        let mut prefs = s.preferences().clone();
        prefs.update_check_enabled = false;
        s.set_preferences(prefs, cx);
    });
    cx.run_until_parked();
    release.send(()).unwrap();
    for _ in 0..30 {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!store.read_with(cx, |s, _| s.has_update_badge()));
    assert!(matches!(
        store.read_with(cx, |s, _| s.update_check().clone()),
        UpdateCheckState::Idle
    ));
    assert_eq!(checker.entered.load(Ordering::SeqCst), 1);
}

fn release_with_assets(version: &str) -> ReleaseInfo {
    let mut setup = ReleaseAsset::default();
    setup.name = format!("WSLDesktop-{version}-x64-setup.exe");
    setup.url = format!(
        "https://github.com/huanghanye0/wsldesktop/releases/download/v{version}/WSLDesktop-{version}-x64-setup.exe"
    );
    setup.size = Some(10_000_000);
    let mut portable = ReleaseAsset::default();
    portable.name = format!("WSLDesktop-{version}-x64-portable.zip");
    portable.url = format!(
        "https://github.com/huanghanye0/wsldesktop/releases/download/v{version}/WSLDesktop-{version}-x64-portable.zip"
    );
    portable.size = Some(12_000_000);
    let mut release = ReleaseInfo::default();
    release.version = version.into();
    release.url = format!("https://github.com/huanghanye0/wsldesktop/releases/tag/v{version}");
    release.installer_asset = Some(setup);
    release.portable_asset = Some(portable);
    release
}

#[gpui_kit::test]
fn download_and_install_launches_installer_and_surfaces_failures(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let checker = Arc::new(FakeUpdateCheckerPort::default());
    let coordinator = install_updates(cx, &dir, checker.clone(), AppSettings::default());
    let store = coordinator.read_with(cx, |c, _| c.stores().settings().clone());
    let release = release_with_assets("2.0.0");

    coordinator.update(cx, |c, cx| c.start_update_install(release.clone(), cx));
    wait_until(cx, "installer launched", |cx| {
        matches!(
            store.read_with(cx, |s, _| s.update_install().clone()),
            UpdateInstallState::Launched { ref version } if version == "2.0.0"
        )
    });
    let calls = checker.downloads().calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].mode, UpdateInstallMode::Installer);

    checker
        .downloads()
        .fail_next(DomainError::new(ErrorKind::CommandTimeout));
    coordinator.update(cx, |c, cx| c.start_update_install(release, cx));
    wait_until(cx, "download failed", |cx| {
        matches!(
            store.read_with(cx, |s, _| s.update_install().clone()),
            UpdateInstallState::Failed(ref err) if err.kind() == &ErrorKind::CommandTimeout
        )
    });
}

struct BlockingDownloadChecker {
    started: AtomicUsize,
    cancelled: std::sync::atomic::AtomicBool,
    gate: Mutex<mpsc::Receiver<()>>,
}

impl UpdateCheckerPort for BlockingDownloadChecker {
    fn check(&self, _: &UpdateRequest) -> DomainResult<Option<ReleaseInfo>> {
        Ok(None)
    }
    fn download_and_install(
        &self,
        _: &UpdateDownloadRequest,
        cancellation: &CancellationToken,
        progress: &dyn UpdateProgressSink,
    ) -> DomainResult<UpdateDownloadOutcome> {
        self.started.fetch_add(1, Ordering::SeqCst);
        progress.progress(1024, Some(4096));
        let _ = self
            .gate
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5));
        if cancellation.is_cancelled() {
            self.cancelled
                .store(true, std::sync::atomic::Ordering::SeqCst);
            return Err(DomainError::new(ErrorKind::Cancelled));
        }
        Ok(UpdateDownloadOutcome::PortableReadyToRestart)
    }
}

#[gpui_kit::test]
fn download_cancellation_and_portable_restart_events_work(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (release_gate, gate) = mpsc::channel();
    let checker = Arc::new(BlockingDownloadChecker {
        started: AtomicUsize::new(0),
        cancelled: std::sync::atomic::AtomicBool::new(false),
        gate: Mutex::new(gate),
    });
    let coordinator = install_updates(cx, &dir, checker.clone(), AppSettings::default());
    let store = coordinator.read_with(cx, |c, _| c.stores().settings().clone());
    let release = release_with_assets("2.1.0");

    coordinator.update(cx, |c, cx| c.start_update_install(release.clone(), cx));
    wait_until(cx, "download started", |_| {
        checker.started.load(Ordering::SeqCst) == 1
    });
    coordinator.update(cx, |c, cx| c.cancel_update_install(cx));
    assert!(matches!(
        store.read_with(cx, |s, _| s.update_install().clone()),
        UpdateInstallState::Idle
    ));
    release_gate.send(()).unwrap();
    wait_until(cx, "token observed cancelled", |_| {
        checker.cancelled.load(Ordering::SeqCst)
    });

    let dir2 = TestDir::new();
    let checker2 = Arc::new(FakeUpdateCheckerPort::default());
    checker2
        .downloads()
        .set_response(UpdateDownloadOutcome::PortableReadyToRestart);
    let coordinator2 = install_updates(cx, &dir2, checker2, AppSettings::default());
    let restarted = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = restarted.clone();
    let _sub = cx.update(|cx| {
        cx.subscribe(&coordinator2, move |_, event, _| {
            if matches!(event, CoordinatorEvent::RestartForUpdate) {
                flag.store(true, Ordering::SeqCst);
            }
        })
    });
    coordinator2.update(cx, |c, cx| c.start_update_install(release, cx));
    wait_until(cx, "restart event emitted", |_| {
        restarted.load(Ordering::SeqCst)
    });
    let has_relaunch = cx.read(|cx| {
        cx.global::<AppServices>()
            .take_portable_relaunch()
            .is_some()
    });
    assert!(has_relaunch);
}

#[gpui_kit::test]
fn manual_check_emits_update_dialog_and_clears_skip_while_auto_check_stays_silent(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let checker = Arc::new(FakeUpdateCheckerPort::default());
    let release = release_with_assets("2.5.0");
    checker.set_response(Some(release.clone()));
    let mut settings = AppSettings::default();
    settings.skipped_version = Some("2.5.0".into());
    let coordinator = install_updates(cx, &dir, checker.clone(), settings);
    let store = coordinator.read_with(cx, |c, _| c.stores().settings().clone());
    let prompts = Arc::new(Mutex::new(Vec::<String>::new()));
    let prompts_sink = prompts.clone();
    let _sub = cx.update(|cx| {
        cx.subscribe(&coordinator, move |_, event, _| {
            if let CoordinatorEvent::ShowUpdateDialog(info) = event {
                prompts_sink.lock().unwrap().push(info.version.clone());
            }
        })
    });

    coordinator.update(cx, |c, cx| c.set_update_window_open(true, cx));
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(15));
    wait_until(cx, "auto check completed", |cx| {
        checker.calls().len() == 1
            && !matches!(
                store.read_with(cx, |s, _| s.update_check().clone()),
                UpdateCheckState::Idle | UpdateCheckState::Checking
            )
    });
    assert!(prompts.lock().unwrap().is_empty());
    assert_eq!(
        store.read_with(cx, |s, _| s.preferences().skipped_version.clone()),
        Some("2.5.0".into())
    );

    coordinator.update(cx, |c, cx| c.request_update_check(true, cx));
    wait_until(cx, "manual check prompted dialog", |_| {
        prompts.lock().unwrap().as_slice() == ["2.5.0"]
    });
    assert!(
        store
            .read_with(cx, |s, _| s.preferences().skipped_version.clone())
            .is_none()
    );
    assert!(store.read_with(cx, |s, _| s.has_update_badge()));
}
