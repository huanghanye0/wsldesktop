use crate::support::{
    ServiceSetup, TestDir, UiFixture, UiFixtureOptions, install_coordinator, lock_ui, wait_app,
};
use gpui_kit::{
    App, Entity, ScrollDelta, TestAppContext, Window, point, px, size, test::TestWindowExt,
};
use std::{path::PathBuf, sync::Arc};
use wsldesktop_app::{
    features::settings::{AppSettingsStore, WorkloadAutostartChange},
    services::AppServices,
};
use wsldesktop_core::{
    error::{DomainError, ErrorKind},
    migration::WslVersion,
    ports::{WslDistro, WslEnvironment, WslSnapshot},
    settings::{AppSettings, CloseAction, LocalePreference, ThemePreference, WslcContainerRef},
    telemetry::{AppAutostartRegistration, AppAutostartStatus},
    test_support::{FakeHostIntegration, FakeWslGateway, FakeWslcGateway},
};

const SIZES: [(LocalePreference, f32, f32); 4] = [
    (LocalePreference::En, 960., 620.),
    (LocalePreference::ZhCn, 960., 620.),
    (LocalePreference::En, 1280., 800.),
    (LocalePreference::ZhCn, 1280., 800.),
];

fn new_host() -> Arc<FakeHostIntegration> {
    let host = Arc::new(FakeHostIntegration::default());
    host.autostart_status()
        .set_response(AppAutostartStatus::NotRegistered);
    host
}

fn open_autostart_ui(
    cx: &mut TestAppContext,
    locale: LocalePreference,
    w: f32,
    h: f32,
    wsl: Arc<FakeWslGateway>,
    host: Arc<FakeHostIntegration>,
) -> (UiFixture, Entity<AppSettingsStore>) {
    let mut settings = AppSettings::default();
    settings.locale_preference = locale;
    let ui = UiFixture::open(
        cx,
        UiFixtureOptions {
            dimensions: size(w, h),
            settings,
            wsl,
            host,
            ..Default::default()
        },
    );
    let store = ui
        .coordinator
        .read_with(cx, |c, _| c.stores().settings().clone());
    (ui, store)
}

fn setup_headless(
    cx: &mut TestAppContext,
    locale: LocalePreference,
) -> (
    TestDir,
    Entity<AppSettingsStore>,
    Arc<FakeHostIntegration>,
    Arc<FakeWslGateway>,
    Arc<FakeWslcGateway>,
) {
    cx.executor().allow_parking();
    let dir = TestDir::new();
    let (host, wsl, wslc) = (
        new_host(),
        Arc::new(FakeWslGateway::default()),
        Arc::new(FakeWslcGateway::default()),
    );
    let mut settings = AppSettings::default();
    settings.locale_preference = locale;
    let coordinator = install_coordinator(
        cx,
        &dir,
        ServiceSetup {
            wsl: wsl.clone(),
            wslc: wslc.clone(),
            host: host.clone(),
            settings,
            ..Default::default()
        },
    );
    let store = coordinator.read_with(cx, |c, _| c.stores().settings().clone());
    (dir, store, host, wsl, wslc)
}

fn scroll_settings(w: &mut Window, cx: &mut App, dy: f32) {
    w.scroll(
        "settings-general-scroll",
        ScrollDelta::Pixels(point(px(0.), px(dy))),
        cx,
    );
}

fn wait_idle(cx: &mut TestAppContext, settings: &Entity<AppSettingsStore>) {
    wait_app(cx, |cx| !settings.read(cx).is_autostart_pending());
}

#[gpui_kit::test]
fn another_autostart_executable_requires_an_explicit_settings_switch(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for locale in [LocalePreference::En, LocalePreference::ZhCn] {
        let host = new_host();
        let other = PathBuf::from(r"C:\Portable\wsldesktop.exe");
        host.autostart_registration().push_response(Ok(Some(
            AppAutostartRegistration::new(AppAutostartStatus::Enabled)
                .with_other_executable(&other),
        )));
        let (ui, settings) = open_autostart_ui(cx, locale, 960., 620., Arc::default(), host);
        ui.click(cx, "nav-settings");
        wait_app(cx, |cx| {
            settings.read(cx).autostart_other_executable().is_some()
        });
        assert!(ui.host.autostart().calls().is_empty());
        ui.host
            .autostart_status()
            .set_response(AppAutostartStatus::Enabled);
        ui.inspect(cx, |w, cx| {
            scroll_settings(w, cx, -450.);
            assert_eq!(w.find("settings-app-autostart").disabled(), Some(true));
            assert!(
                w.find("settings-autostart-other")
                    .label()
                    .unwrap()
                    .contains(other.to_str().unwrap())
            );
            w.click("settings-autostart-use-current", cx);
        });
        wait_app(cx, |cx| {
            settings.read(cx).autostart_other_executable().is_none()
        });
        assert_eq!(ui.host.autostart().calls(), vec![true]);
        ui.close(cx);
        assert!(ui.wsl.actions().calls().is_empty());
        assert!(ui.wslc.actions().calls().is_empty());
    }
}

#[gpui_kit::test]
fn app_autostart_requests_are_single_flight_and_errors_do_not_claim_enabled(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    let (_dir, settings, host, wsl, wslc) = setup_headless(cx, LocalePreference::En);
    settings.update(cx, |s, cx| {
        s.request_autostart(None, cx);
        s.request_autostart(None, cx);
    });
    wait_idle(cx, &settings);
    assert_eq!(host.autostart_status().calls().len(), 1);
    assert_eq!(
        settings.read_with(cx, |s, _| s.autostart()),
        AppAutostartStatus::NotRegistered
    );
    host.autostart_status()
        .set_response(AppAutostartStatus::Enabled);
    settings.update(cx, |s, cx| s.request_autostart(Some(true), cx));
    wait_idle(cx, &settings);
    assert_eq!(
        settings.read_with(cx, |s, _| s.autostart()),
        AppAutostartStatus::Enabled
    );
    assert_eq!(host.autostart().calls(), vec![true]);
    host.autostart()
        .fail_next(DomainError::new(ErrorKind::PermissionDenied));
    settings.update(cx, |s, cx| s.request_autostart(Some(false), cx));
    wait_idle(cx, &settings);
    settings.read_with(cx, |s, _| {
        assert_eq!(s.autostart(), AppAutostartStatus::Unknown);
        assert_eq!(
            s.autostart_error().unwrap().kind(),
            &ErrorKind::PermissionDenied
        );
    });
    assert!(wsl.actions().calls().is_empty());
    assert!(wslc.actions().calls().is_empty());
}

#[gpui_kit::test]
fn production_settings_edit_app_autostart_and_display_a_windows_disabled_entry(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    for (locale, width, height) in SIZES {
        let (ui, settings) =
            open_autostart_ui(cx, locale, width, height, Arc::default(), new_host());
        ui.click(cx, "nav-settings");
        wait_app(cx, |cx| {
            !settings.read(cx).is_autostart_pending()
                && !ui.host.autostart_status().calls().is_empty()
        });
        ui.inspect(cx, |w, cx| {
            scroll_settings(w, cx, -450.);
            assert!(w.find("settings-app-autostart").visible());
            assert_eq!(w.find("settings-app-autostart").checked(), Some(false));
            assert_eq!(w.find("settings-start-minimized").checked(), Some(true));
        });
        ui.host
            .autostart_status()
            .set_response(AppAutostartStatus::Enabled);
        ui.click(cx, "settings-app-autostart");
        wait_app(cx, |cx| {
            settings.read(cx).autostart() == AppAutostartStatus::Enabled
        });
        assert_eq!(ui.host.autostart().calls(), vec![true]);
        ui.inspect(cx, |w, cx| {
            for _ in 0..3 {
                w.render_frame(cx);
                assert_eq!(w.find("settings-app-autostart").checked(), Some(true));
            }
        });
        ui.host
            .autostart_status()
            .set_response(AppAutostartStatus::Disabled);
        ui.click(cx, "settings-autostart-refresh");
        wait_app(cx, |cx| {
            settings.read(cx).autostart() == AppAutostartStatus::Disabled
        });
        ui.inspect(cx, |w, _| {
            assert_eq!(w.find("settings-app-autostart").checked(), Some(true));
            assert!(
                w.find("settings-autostart-status")
                    .label()
                    .unwrap()
                    .contains(if locale == LocalePreference::En {
                        "disabled by Windows"
                    } else {
                        "Windows 禁用"
                    })
            );
            assert!(w.find("settings-windows-startup").visible());
            let vp = w.find("settings-general-scroll").bounds();
            for id in [
                "settings-app-autostart",
                "desktop-close-action",
                "settings-autostart-status",
            ] {
                let b = w.find(id).bounds();
                assert!(
                    b.origin.x >= vp.origin.x
                        && b.origin.x + b.size.width <= vp.origin.x + vp.size.width
                );
            }
        });
        ui.host
            .autostart_status()
            .set_response(AppAutostartStatus::NotRegistered);
        ui.click(cx, "settings-app-autostart");
        wait_app(cx, |cx| {
            settings.read(cx).autostart() == AppAutostartStatus::NotRegistered
        });
        assert_eq!(ui.host.autostart().calls(), vec![true, false]);
        ui.inspect(cx, |w, cx| {
            for _ in 0..3 {
                w.render_frame(cx);
                assert_eq!(w.find("settings-app-autostart").checked(), Some(false));
            }
        });
        ui.inspect(cx, |w, cx| {
            scroll_settings(w, cx, 200.);
            w.click("desktop-close-action", cx);
            w.press("down", cx);
            w.press("enter", cx);
        });
        wait_app(cx, |cx| {
            settings.read(cx).preferences().close_action == CloseAction::MinimizeToTray
        });
        ui.inspect(cx, |w, cx| {
            w.click("settings-start-minimized", cx);
            w.click("settings-keepalive-prompt", cx);
        });
        wait_app(cx, |cx| {
            let saved = cx
                .global::<AppServices>()
                .persistence()
                .load_settings(&AppSettings::default())
                .unwrap();
            saved.value().close_action == CloseAction::MinimizeToTray
                && !saved.value().autostart_start_minimized
                && saved.value().suppress_keepalive_exit_prompt
        });
        assert!(ui.wsl.actions().calls().is_empty());
        assert!(ui.wslc.actions().calls().is_empty());
        ui.close(cx);
    }
}

#[gpui_kit::test]
fn enabling_workloads_links_app_autostart_and_preserves_newer_preferences(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let (_dir, settings, host, wsl, wslc) = setup_headless(cx, LocalePreference::En);
    settings.update(cx, |s, cx| s.request_autostart(None, cx));
    wait_idle(cx, &settings);
    let change = WorkloadAutostartChange::WslDistro("Ubuntu".into(), true);
    let err = settings
        .update(cx, |s, cx| {
            s.request_workload_autostart(change.clone(), false, cx)
        })
        .unwrap_err();
    assert_eq!(err.kind(), &ErrorKind::ConfirmationRequired);
    assert!(host.autostart().calls().is_empty());
    host.autostart_status()
        .set_response(AppAutostartStatus::Enabled);
    settings.update(cx, |s, cx| {
        s.request_workload_autostart(change, true, cx).unwrap();
        assert!(s.is_autostart_writing());
        assert!(s.preferences().autostart_wsl_distros.is_empty());
        s.request_workload_autostart(
            WorkloadAutostartChange::WslDistro("Debian".into(), true),
            true,
            cx,
        )
        .unwrap();
        let mut prefs = s.preferences().clone();
        prefs.theme_preference = ThemePreference::Dark;
        prefs.close_action = CloseAction::Quit;
        prefs.autostart_delay_secs = 11;
        s.set_preferences(prefs, cx);
    });
    wait_idle(cx, &settings);
    settings.read_with(cx, |s, _| {
        assert_eq!(s.preferences().autostart_wsl_distros, vec!["Ubuntu"]);
        assert_eq!(s.preferences().theme_preference, ThemePreference::Dark);
        assert_eq!(s.preferences().close_action, CloseAction::Quit);
        assert_eq!(s.preferences().autostart_delay_secs, 11);
    });
    assert_eq!(host.autostart().calls(), vec![true]);
    host.autostart_status()
        .set_response(AppAutostartStatus::Disabled);
    settings.update(cx, |s, cx| s.request_autostart(None, cx));
    wait_idle(cx, &settings);
    settings.update(cx, |s, cx| {
        s.request_workload_autostart(
            WorkloadAutostartChange::WslcContainer(
                WslcContainerRef::new("wslc-cli-<USER>", "web"),
                true,
            ),
            true,
            cx,
        )
        .unwrap();
    });
    wait_idle(cx, &settings);
    assert!(settings.read_with(cx, |s, _| {
        s.preferences().autostart_wslc_containers.is_empty()
    }));
    settings.update(cx, |s, cx| {
        s.request_workload_autostart(
            WorkloadAutostartChange::WslDistro("Ubuntu".into(), false),
            false,
            cx,
        )
        .unwrap();
    });
    assert!(settings.read_with(cx, |s, _| s.preferences().autostart_wsl_distros.is_empty()));
    host.autostart()
        .fail_next(DomainError::new(ErrorKind::PermissionDenied));
    settings.update(cx, |s, cx| {
        s.request_workload_autostart(WorkloadAutostartChange::WslcDefaultSession(true), true, cx)
            .unwrap();
    });
    wait_idle(cx, &settings);
    assert!(!settings.read_with(cx, |s, _| s.preferences().autostart_wslc_default_session));
    assert!(wsl.actions().calls().is_empty());
    assert!(wslc.actions().calls().is_empty());
}

#[gpui_kit::test]
fn startup_status_reads_allow_quit_while_startup_writes_are_protected(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let (ui, settings) = open_autostart_ui(
        cx,
        LocalePreference::En,
        960.,
        620.,
        Arc::default(),
        new_host(),
    );
    for (write, expected) in [(None, true), (Some(true), false)] {
        let allowed = cx.update(|cx| {
            settings.update(cx, |s, cx| s.request_autostart(write, cx));
            ui.handle
                .update(cx, |_, w, cx| {
                    ui.view.update(cx, |v, cx| v.request_close(w, cx))
                })
                .unwrap()
        });
        assert_eq!(allowed, expected);
        wait_idle(cx, &settings);
    }
    ui.close(cx);
}

#[gpui_kit::test]
fn workload_preferences_confirm_sign_in_startup_in_both_locales_and_window_sizes(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    for (locale, width, height) in SIZES {
        let mut snap = WslSnapshot::default();
        snap.environment = WslEnvironment::Ready;
        snap.distros = vec![WslDistro::new("Ubuntu", WslVersion::Wsl2)];
        let wsl = Arc::new(FakeWslGateway::default());
        wsl.discovery().set_response(snap);
        let (ui, settings) = open_autostart_ui(cx, locale, width, height, wsl, new_host());
        ui.click(cx, "nav-settings");
        wait_app(cx, |cx| {
            !settings.read(cx).is_autostart_pending()
                && !ui.host.autostart_status().calls().is_empty()
        });
        ui.inspect(cx, |w, cx| {
            scroll_settings(w, cx, -3000.);
            assert!(w.find("settings-workload-session").visible());
            assert_eq!(w.find("settings-workload-session").checked(), Some(false));
            w.click("settings-workload-session", cx);
            w.render_frame(cx);
            assert!(w.find("workload-link-enable").visible());
            w.click("workload-link-cancel", cx);
        });
        assert!(ui.host.autostart().calls().is_empty());
        assert!(!settings.read_with(cx, |s, _| s.preferences().autostart_wslc_default_session));
        ui.host
            .autostart_status()
            .set_response(AppAutostartStatus::Enabled);
        ui.inspect(cx, |w, cx| {
            w.click("settings-workload-session", cx);
            w.render_frame(cx);
            w.click("workload-link-enable", cx);
        });
        wait_app(cx, |cx| {
            settings
                .read(cx)
                .preferences()
                .autostart_wslc_default_session
        });
        ui.inspect(cx, |w, cx| {
            for _ in 0..3 {
                w.render_frame(cx);
                assert_eq!(w.find("settings-workload-session").checked(), Some(true));
            }
            let vp = w.find("settings-general-scroll").bounds();
            for id in [
                "settings-workload-session",
                "settings-workload-delay",
                "settings-workload-container-add",
            ] {
                let b = w.find(id).bounds();
                assert!(
                    b.origin.x >= vp.origin.x
                        && b.origin.x + b.size.width <= vp.origin.x + vp.size.width
                );
                assert!(b.origin.y >= vp.origin.y, "{id}: {b:?} above {vp:?}");
                assert!(
                    b.origin.y + b.size.height <= vp.origin.y + vp.size.height,
                    "{id}: {b:?} below {vp:?}"
                );
            }
        });
        ui.inspect(cx, |w, cx| {
            scroll_settings(w, cx, 100.);
            w.click("settings-workload-refresh", cx);
        });
        wait_app(cx, |cx| {
            ui.coordinator
                .read(cx)
                .stores()
                .wsl()
                .read(cx)
                .has_snapshot()
        });
        ui.inspect(cx, |w, cx| {
            scroll_settings(w, cx, -3000.);
            w.click("settings-workload-distro-Ubuntu", cx);
            w.click("settings-workload-delay", cx);
            w.press("ctrl-a", cx);
            w.input("-1", cx);
        });
        assert_eq!(
            settings.read_with(cx, |s, _| s.preferences().autostart_delay_secs),
            5
        );
        ui.inspect(cx, |w, cx| {
            w.click("settings-workload-delay", cx);
            w.press("ctrl-a", cx);
            w.input("9", cx);
            w.press("enter", cx);
            w.render_frame(cx);
            scroll_settings(w, cx, -300.);
            w.click("settings-workload-container", cx);
            w.input("web", cx);
            w.click("settings-workload-container-add", cx);
        });
        wait_app(cx, |cx| {
            settings
                .read(cx)
                .preferences()
                .autostart_wslc_containers
                .len()
                == 1
        });
        settings.read_with(cx, |s, _| {
            assert_eq!(s.preferences().autostart_delay_secs, 9);
            assert_eq!(
                s.preferences().autostart_wslc_containers,
                vec![WslcContainerRef::new("wslc-cli-<USER>", "web")]
            );
        });
        ui.inspect(cx, |w, cx| {
            scroll_settings(w, cx, -100.);
            w.click("settings-workload-container-wslc-cli-<USER>/web", cx);
        });
        wait_app(cx, |cx| {
            let saved = cx
                .global::<AppServices>()
                .persistence()
                .load_settings(&AppSettings::default())
                .unwrap();
            saved.value().autostart_delay_secs == 9
                && saved.value().autostart_wslc_containers.is_empty()
                && saved.value().autostart_wsl_distros == vec!["Ubuntu"]
        });
        assert_eq!(ui.host.autostart().calls(), vec![true]);
        assert!(ui.wsl.actions().calls().is_empty());
        assert!(ui.wslc.actions().calls().is_empty());
        assert!(ui.wslc.resources().calls().is_empty());
        ui.close(cx);
    }
}
