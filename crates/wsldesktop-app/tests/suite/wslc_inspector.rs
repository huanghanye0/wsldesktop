use crate::support::{OtherWindow, ServiceSetup, TestDir, install_coordinator, wait_until};
use gpui_kit::{AppContext, TestAppContext, WindowOptions, WindowVisibility};
use std::{sync::Arc, time::Duration};
use wsldesktop_app::{
    features::wslc::inspector::{ContainerInspector, InspectorTab},
    navigation::Route,
    refresh::RefreshEpoch,
};
use wsldesktop_core::{
    error::{ErrorKind, ValidationCode},
    ports::{WslcEnvironment, WslcSession, WslcSnapshot},
    test_support::{FakeHostIntegration, FakeWslcGateway},
    wslc::run::{RestartPolicy, RunContainerOptions, RunMode},
};

#[gpui_kit::test]
fn stats_sample_only_the_selected_container_in_the_foreground_stats_tab(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(gpui_kit::init);
    let dir = TestDir::new();
    let mut snapshot = WslcSnapshot::new(WslcEnvironment::Ready);
    let mut session = WslcSession::new("sandbox");
    session.is_active = true;
    snapshot.sessions.push(session);
    let gateway = Arc::new(FakeWslcGateway::default().with_snapshot(snapshot.clone()));
    let mut stats = wsldesktop_core::wslc::WslcStats::default();
    stats.id = "worker".into();
    stats.name = "worker".into();
    gateway.stats().set_response(vec![stats]);
    let coordinator = install_coordinator(
        cx,
        &dir,
        ServiceSetup {
            wslc: gateway.clone(),
            ..Default::default()
        },
    );
    let (handle, inspector, stores) = cx.update(|cx| {
        let stores = coordinator.read(cx).stores().clone();
        stores.wslc().update(cx, |s, cx| {
            s.apply_snapshot(RefreshEpoch::new(1), Ok(snapshot), cx)
        });
        stores.navigation().update(cx, |store, cx| {
            let mut nav = store.snapshot().clone();
            nav.route = Route::Wslc;
            nav.session = Some("sandbox".into());
            store.set_snapshot(nav, cx);
        });
        let (handle, inspector) =
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                let sync = cx.new(|cx| {
                    wsldesktop_app::features::wslc::sync::WslcSynchronization::new(
                        coordinator,
                        window,
                        cx,
                    )
                });
                cx.new(|cx| ContainerInspector::new(stores.clone(), sync, window, cx))
            })
            .unwrap();
        (handle, inspector, stores)
    });
    cx.update_window(handle, |_, w, cx| {
        w.activate_window();
        inspector.update(cx, |v, cx| {
            v.select(Some(("sandbox".into(), "worker".into())), w, cx)
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert!(gateway.stats().calls().is_empty());

    cx.update_window(handle, |_, w, cx| {
        inspector.update(cx, |v, cx| v.set_tab(InspectorTab::Stats, w, cx))
    })
    .unwrap();
    wait_until(cx, "first stats sample", |cx| {
        gateway.stats().calls().len() == 1 && inspector.read_with(cx, |v, _| v.stats().len() == 1)
    });
    cx.executor().advance_clock(Duration::from_secs(2));
    wait_until(cx, "second stats sample", |_| {
        gateway.stats().calls().len() == 2
    });
    assert_eq!(
        gateway.stats().calls(),
        [
            ("sandbox".into(), "worker".into()),
            ("sandbox".into(), "worker".into())
        ]
    );

    cx.update_window(handle, |_, w, cx| {
        inspector.update(cx, |v, cx| v.set_tab(InspectorTab::Inspect, w, cx))
    })
    .unwrap();
    cx.executor().advance_clock(Duration::from_secs(10));
    cx.run_until_parked();
    assert_eq!(gateway.stats().calls().len(), 2);

    stores
        .navigation()
        .update(cx, |s, cx| s.set_route(Route::Settings, cx));
    cx.update_window(handle, |_, w, cx| {
        inspector.update(cx, |v, cx| v.set_tab(InspectorTab::Stats, w, cx))
    })
    .unwrap();
    cx.executor().advance_clock(Duration::from_secs(10));
    cx.run_until_parked();
    assert_eq!(gateway.stats().calls().len(), 2);

    stores
        .navigation()
        .update(cx, |s, cx| s.set_route(Route::Wslc, cx));
    wait_until(cx, "resumed stats sample", |_| {
        gateway.stats().calls().len() == 3
    });

    let (other, _) = cx.update(|cx| {
        gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
            cx.new(|_| OtherWindow)
        })
        .unwrap()
    });
    cx.update_window(other, |_, w, _| w.activate_window())
        .unwrap();
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(10));
    cx.run_until_parked();
    assert_eq!(gateway.stats().calls().len(), 3);

    cx.update_window(handle, |_, w, _| w.activate_window())
        .unwrap();
    wait_until(cx, "refocused stats sample", |_| {
        gateway.stats().calls().len() == 4
    });

    cx.simulate_window_visibility_change(handle, WindowVisibility::Hidden);
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(10));
    cx.run_until_parked();
    assert_eq!(gateway.stats().calls().len(), 4);

    cx.update_window(other, |_, w, _| w.remove_window())
        .unwrap();
    cx.update_window(handle, |_, w, _| w.remove_window())
        .unwrap();
}

#[gpui_kit::test]
fn run_rejects_automatic_removal_with_always_restart_before_dispatch(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let dir = TestDir::new();
    let gateway = Arc::new(FakeWslcGateway::default());
    let host = Arc::new(FakeHostIntegration::default());
    let coordinator = install_coordinator(
        cx,
        &dir,
        ServiceSetup {
            wslc: gateway.clone(),
            host: host.clone(),
            ..Default::default()
        },
    );
    let mut session = WslcSession::new("sandbox");
    session.is_active = true;
    for mode in [RunMode::Detached, RunMode::Interactive] {
        let mut options = RunContainerOptions::new("alpine");
        options.restart = RestartPolicy::Always;
        options.remove_after_exit = true;
        options.mode = mode;
        let error = coordinator.update(cx, |c, cx| {
            c.run_wslc_container(session.clone(), options, cx)
                .unwrap_err()
        });
        assert_eq!(
            error.kind(),
            &ErrorKind::ValidationFailed {
                field: "restart".into(),
                code: ValidationCode::IncompatibleOptions,
            }
        );
    }
    assert!(coordinator.read_with(cx, |c, cx| c.stores().tasks().read(cx).records().is_empty()));
    assert!(gateway.runs().calls().is_empty());
    assert!(host.terminals().calls().is_empty());
}
