use gpui_kit::{AppContext, Entity, TestAppContext};
use wsldesktop_app::{features::wslc::WslcStore, refresh::RefreshEpoch};
use wsldesktop_core::{
    ports::{WslcEnvironment, WslcResource, WslcSession, WslcSnapshot},
    resource_lock::WslcResourceKind,
};

fn snapshot(runtime_id: Option<u64>) -> WslcSnapshot {
    let mut snapshot = WslcSnapshot::new(WslcEnvironment::Ready);
    let mut session = WslcSession::new("sandbox");
    session.is_active = true;
    session.runtime_id = runtime_id;
    snapshot.sessions.push(session);
    snapshot
}

fn res(kind: WslcResourceKind, id: &str, name: &str) -> WslcResource {
    WslcResource::new("sandbox", kind, id, name)
}

fn apply_snap(store: &Entity<WslcStore>, cx: &mut TestAppContext, epoch: u64, snap: WslcSnapshot) {
    store.update(cx, |s, cx| {
        s.apply_snapshot(RefreshEpoch::new(epoch), Ok(snap), cx)
    });
}

fn apply_res(
    store: &Entity<WslcStore>,
    cx: &mut TestAppContext,
    epoch: RefreshEpoch,
    kind: Option<WslcResourceKind>,
    items: Vec<WslcResource>,
) {
    store.update(cx, |s, cx| {
        s.apply_resources("sandbox", epoch, kind, Ok(items), cx)
    });
}

#[gpui_kit::test]
fn resource_refreshes_require_an_active_accessible_session_and_merge_kind_results(
    cx: &mut TestAppContext,
) {
    let store = cx.new(|_| WslcStore::default());
    assert_eq!(
        store.update(cx, |s, cx| s.request_resources("sandbox", None, cx)),
        None
    );
    apply_snap(&store, cx, 1, snapshot(None));
    let epoch = store
        .update(cx, |s, cx| s.request_resources("sandbox", None, cx))
        .unwrap();
    apply_res(
        &store,
        cx,
        epoch,
        None,
        vec![
            res(WslcResourceKind::Container, "c1", "worker"),
            res(WslcResourceKind::Image, "i1", "old"),
        ],
    );
    let epoch = store
        .update(cx, |s, cx| {
            s.request_resources("sandbox", Some(WslcResourceKind::Image), cx)
        })
        .unwrap();
    apply_res(
        &store,
        cx,
        epoch,
        Some(WslcResourceKind::Image),
        vec![res(WslcResourceKind::Image, "i2", "new")],
    );
    let resources = store.read_with(cx, |s, _| s.resources("sandbox").unwrap().to_vec());
    assert_eq!(
        resources.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        ["c1", "i2"]
    );
}

#[gpui_kit::test]
fn an_old_resource_response_cannot_restore_a_disappeared_or_recreated_session(
    cx: &mut TestAppContext,
) {
    let store = cx.new(|_| WslcStore::default());
    apply_snap(&store, cx, 1, snapshot(None));
    let old = store
        .update(cx, |s, cx| s.request_resources("sandbox", None, cx))
        .unwrap();
    apply_snap(&store, cx, 2, WslcSnapshot::new(WslcEnvironment::Standby));
    apply_snap(&store, cx, 3, snapshot(None));
    let current = store
        .update(cx, |s, cx| s.request_resources("sandbox", None, cx))
        .unwrap();
    assert!(current > old);
    apply_res(
        &store,
        cx,
        old,
        None,
        vec![res(WslcResourceKind::Container, "old", "old")],
    );
    assert!(store.read_with(cx, |s, _| s.resources("sandbox").is_none()));
    apply_res(&store, cx, current, None, vec![]);
    assert!(!store.read_with(cx, |s, _| s.is_refreshing_resources("sandbox")));
}

#[gpui_kit::test]
fn a_reused_session_name_with_a_new_runtime_id_invalidates_in_flight_resources(
    cx: &mut TestAppContext,
) {
    let store = cx.new(|_| WslcStore::default());
    apply_snap(&store, cx, 1, snapshot(Some(1)));
    let old = store
        .update(cx, |s, cx| s.request_resources("sandbox", None, cx))
        .unwrap();
    apply_snap(&store, cx, 2, snapshot(Some(2)));
    apply_res(
        &store,
        cx,
        old,
        None,
        vec![res(WslcResourceKind::Container, "old", "old")],
    );
    assert!(store.read_with(cx, |s, _| s.resources("sandbox").is_none()));
    assert!(
        store
            .update(cx, |s, cx| s.request_resources("sandbox", None, cx))
            .unwrap()
            > old
    );
}
