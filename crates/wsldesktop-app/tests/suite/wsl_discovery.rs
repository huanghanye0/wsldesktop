use crate::support::{OtherWindow, ServiceSetup, TestDir, install_coordinator};
use gpui_kit::{AppContext, TestAppContext, WindowOptions, WindowVisibility};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use wsldesktop_app::MainWindowView;
use wsldesktop_core::test_support::FakeWslGateway;

fn wait_for_calls(cx: &mut TestAppContext, gateway: &FakeWslGateway, count: usize) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while gateway.discovery().calls().len() < count {
        cx.run_until_parked();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();
}

#[gpui_kit::test]
fn foreground_polling_stops_when_hidden_and_drops_with_the_main_window(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(gpui_kit::init);
    let dir = TestDir::new();
    let gateway = Arc::new(FakeWslGateway::default());
    let coordinator = install_coordinator(
        cx,
        &dir,
        ServiceSetup {
            wsl: gateway.clone(),
            ..Default::default()
        },
    );
    let (handle, view) = cx.update(|cx| {
        gpui_kit::open_window(WindowOptions::default(), cx, |w, cx| {
            cx.new(|cx| MainWindowView::new(coordinator, w, cx))
        })
        .unwrap()
    });
    cx.update_window(handle, |_, w, _| w.activate_window())
        .unwrap();
    cx.run_until_parked();
    wait_for_calls(cx, &gateway, 1);

    let before = gateway.discovery().calls().len();
    cx.executor().advance_clock(Duration::from_millis(4_800));
    cx.run_until_parked();
    assert_eq!(gateway.discovery().calls().len(), before);
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
    wait_for_calls(cx, &gateway, before + 1);

    cx.simulate_window_visibility_change(handle, WindowVisibility::Hidden);
    cx.run_until_parked();
    let hidden = gateway.discovery().calls().len();
    cx.executor().advance_clock(Duration::from_secs(20));
    cx.run_until_parked();
    assert_eq!(gateway.discovery().calls().len(), hidden);

    cx.simulate_window_visibility_change(handle, WindowVisibility::Visible);
    cx.run_until_parked();
    wait_for_calls(cx, &gateway, hidden + 1);

    let (other, _) = cx.update(|cx| {
        gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
            cx.new(|_| OtherWindow)
        })
        .unwrap()
    });
    cx.update_window(other, |_, w, _| w.activate_window())
        .unwrap();
    cx.run_until_parked();
    let unfocused = gateway.discovery().calls().len();
    cx.executor().advance_clock(Duration::from_secs(20));
    cx.run_until_parked();
    assert_eq!(gateway.discovery().calls().len(), unfocused);

    cx.update_window(other, |_, w, _| w.remove_window())
        .unwrap();
    cx.update_window(handle, |_, w, _| w.activate_window())
        .unwrap();
    cx.run_until_parked();
    wait_for_calls(cx, &gateway, unfocused + 1);

    cx.update_window(handle, |_, w, _| w.remove_window())
        .unwrap();
    drop(view);
    cx.run_until_parked();
    let closed = gateway.discovery().calls().len();
    cx.executor().advance_clock(Duration::from_secs(20));
    cx.run_until_parked();
    assert_eq!(gateway.discovery().calls().len(), closed);
    assert!(gateway.actions().calls().is_empty());
}
