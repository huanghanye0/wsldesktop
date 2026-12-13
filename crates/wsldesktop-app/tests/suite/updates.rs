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
    coordinator::AppCoordinator, features::settings::UpdateCheckState, services::AppServices,
};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    ports::{ReleaseInfo, UpdateCheckerPort, UpdateRequest},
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
