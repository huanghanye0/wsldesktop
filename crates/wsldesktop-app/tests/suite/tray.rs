use crate::support::{ServiceSetup, TestDir, install_coordinator, wait_app};
use gpui_kit::TestAppContext;
use std::{sync::Arc, time::Duration};
use wsldesktop_app::services::AppServices;
use wsldesktop_core::{
    migration::WslVersion,
    ports::{
        WslDistro, WslEnvironment, WslSnapshot, WslcEnvironment, WslcResource, WslcSession,
        WslcSnapshot,
    },
    resource_lock::WslcResourceKind,
    settings::{AppSettings, LocalePreference},
    test_support::{FakeWslGateway, FakeWslcGateway},
};

#[gpui_kit::test]
fn tray_snapshots_follow_cached_workloads_and_locale_without_background_queries(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(gpui_kit::init);
    let dir = TestDir::new();
    let mut wsl_snapshot = WslSnapshot::default();
    wsl_snapshot.environment = WslEnvironment::Ready;
    wsl_snapshot.distros = (0..13)
        .map(|ix| {
            let mut distro = WslDistro::new(format!("Distro-{ix}"), WslVersion::Wsl2);
            distro.is_managed = ix == 0;
            distro
        })
        .collect();
    let wsl = Arc::new(FakeWslGateway::default().with_snapshot(wsl_snapshot));
    let mut wslc_snapshot = WslcSnapshot::new(WslcEnvironment::Ready);
    let mut session = WslcSession::new("sandbox");
    session.is_active = true;
    wslc_snapshot.sessions.push(session);
    let wslc = Arc::new(FakeWslcGateway::default().with_snapshot(wslc_snapshot));
    let mut settings = AppSettings::default();
    settings.locale_preference = LocalePreference::En;
    let coordinator = install_coordinator(
        cx,
        &dir,
        ServiceSetup {
            wsl: wsl.clone(),
            wslc: wslc.clone(),
            settings,
            ..Default::default()
        },
    );
    let stores = coordinator.read_with(cx, |c, _| c.stores().clone());
    stores.wsl().update(cx, |s, cx| s.request_refresh(cx));
    stores.wslc().update(cx, |s, cx| s.request_refresh(cx));
    wait_app(cx, |cx| {
        stores.wsl().read(cx).snapshot().distros.len() == 13
            && stores.wslc().read(cx).snapshot().sessions.len() == 1
    });
    let containers = (0..13)
        .map(|ix| {
            let mut props = serde_json::Map::new();
            props.insert("State".into(), "running".into());
            WslcResource::new(
                "sandbox",
                WslcResourceKind::Container,
                format!("c{ix}"),
                format!("Container-{ix}"),
            )
            .with_properties(props)
        })
        .collect();
    stores.wslc().update(cx, |s, cx| {
        s.set_resources("sandbox".into(), containers, cx)
    });
    cx.run_until_parked();
    let snapshots = cx.read(|cx| cx.global::<AppServices>().tray_snapshots());
    let snapshot = snapshots.try_recv().unwrap();
    assert_eq!(snapshot.wsl_entries.len(), 10);
    assert_eq!(snapshot.wslc_entries.len(), 10);
    assert!(!snapshot.wsl_entries[0].is_disabled());
    assert_eq!(snapshot.refresh_label, "Refresh status");
    let discovery_calls = (
        wsl.discovery().calls().len(),
        wslc.discovery().calls().len(),
    );
    stores.settings().update(cx, |store, cx| {
        let mut prefs = store.preferences().clone();
        prefs.locale_preference = LocalePreference::ZhCn;
        prefs.hide_wslc_nav = true;
        store.set_preferences(prefs, cx);
    });
    cx.run_until_parked();
    let snapshot = snapshots.try_recv().unwrap();
    assert_eq!(snapshot.refresh_label, "刷新状态");
    assert!(snapshot.wslc_entries.is_empty() && snapshot.wslc_label.is_empty());
    cx.executor().advance_clock(Duration::from_secs(30));
    cx.run_until_parked();
    assert_eq!(
        (
            wsl.discovery().calls().len(),
            wslc.discovery().calls().len()
        ),
        discovery_calls
    );
    assert!(wslc.stats().calls().is_empty());
    assert!(wslc.streams().calls().is_empty());
    assert!(wslc.resources().calls().is_empty());
}
