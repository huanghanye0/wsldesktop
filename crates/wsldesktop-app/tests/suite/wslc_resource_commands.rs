use crate::support::{ServiceSetup, TestDir, install_coordinator, wait_until};
use gpui_kit::{Entity, TestAppContext};
use std::sync::Arc;
use wsldesktop_app::{
    coordinator::AppCoordinator,
    features::wslc::{commands::WslcCommand, resource_commands::ResourceConfirmation},
    refresh::RefreshEpoch,
    services::AppServices,
};
use wsldesktop_core::{
    error::ErrorKind,
    ports::{WslcEnvironment, WslcResource, WslcSession, WslcSnapshot},
    resource_lock::{ResourceLock, WslcResourceKind},
    test_support::FakeWslcGateway,
    wslc::{credentials::RegistryCredential, resources::ResourceOperation},
};

struct Harness {
    coordinator: Entity<AppCoordinator>,
    gateway: Arc<FakeWslcGateway>,
    session: WslcSession,
    _dir: TestDir,
}

impl Harness {
    fn new(cx: &mut TestAppContext, standby: bool) -> Self {
        cx.executor().allow_parking();
        cx.update(gpui_kit::init);
        let dir = TestDir::new();
        let mut session = WslcSession::new("wslc-cli-<USER>");
        session.is_active = true;
        session.runtime_id = Some(7);
        let mut snapshot = WslcSnapshot::new(if standby {
            WslcEnvironment::Standby
        } else {
            WslcEnvironment::Ready
        });
        if !standby {
            snapshot.sessions.push(session.clone());
        }
        let gateway = Arc::new(FakeWslcGateway::default().with_snapshot(snapshot.clone()));
        let coordinator = install_coordinator(
            cx,
            &dir,
            ServiceSetup {
                wslc: gateway.clone(),
                ..Default::default()
            },
        );
        let wslc = coordinator.read_with(cx, |c, _| c.stores().wslc().clone());
        wslc.update(cx, |s, cx| {
            s.apply_snapshot(RefreshEpoch::new(1), Ok(snapshot), cx)
        });
        Self {
            coordinator,
            gateway,
            session,
            _dir: dir,
        }
    }

    fn wait(&self, cx: &mut TestAppContext) {
        wait_until(cx, "wslc action idle", |cx| {
            !self
                .coordinator
                .read_with(cx, |c, cx| c.stores().wslc().read(cx).is_acting())
        });
    }
}

fn volume(session: &WslcSession, driver: &str, path: &str) -> WslcResource {
    WslcResource::new(&session.id, WslcResourceKind::Volume, "disk", "disk").with_properties(
        serde_json::json!({"Name":"disk","Driver":driver,"Status":{"HostPath":path,"SizeBytes":"1073741824"}})
            .as_object()
            .unwrap()
            .clone(),
    )
}

#[gpui_kit::test]
fn vhd_deletion_requires_explicit_disk_destruction_consent(cx: &mut TestAppContext) {
    let h = Harness::new(cx, false);
    let resource = volume(&h.session, "vhd", "D:\\volumes\\disk.vhdx");
    for consent in [None, Some(ResourceConfirmation::new(vec![resource]))] {
        let error = h.coordinator.update(cx, |c, cx| {
            c.wslc_resource_operation(
                h.session.clone(),
                ResourceOperation::Remove {
                    kind: WslcResourceKind::Volume,
                    id: "disk".into(),
                },
                consent,
                cx,
            )
            .unwrap_err()
        });
        assert_eq!(error.kind(), &ErrorKind::ConfirmationRequired);
    }
    assert!(h.gateway.resource_operations().calls().is_empty());
}

#[gpui_kit::test]
fn changed_volume_metadata_invalidates_the_deletion_confirmation(cx: &mut TestAppContext) {
    let h = Harness::new(cx, false);
    let old = volume(&h.session, "vhd", "D:\\old\\disk.vhdx");
    let fresh = volume(&h.session, "vhd", "D:\\new\\disk.vhdx");
    h.gateway
        .inspect()
        .set_response(vec![fresh.properties().clone()]);
    h.coordinator.update(cx, |c, cx| {
        c.wslc_resource_operation(
            h.session.clone(),
            ResourceOperation::Remove {
                kind: WslcResourceKind::Volume,
                id: "disk".into(),
            },
            Some(ResourceConfirmation::new(vec![old]).with_vhd_destruction(true)),
            cx,
        )
        .unwrap();
    });
    h.wait(cx);
    h.coordinator.read_with(cx, |c, cx| {
        assert_eq!(
            c.stores().wslc().read(cx).action_error().unwrap().kind(),
            &ErrorKind::ConfirmationRequired
        );
    });
    assert!(h.gateway.resource_operations().calls().is_empty());
}

#[gpui_kit::test]
fn prune_holds_the_session_lock_until_its_result_is_applied(cx: &mut TestAppContext) {
    let h = Harness::new(cx, false);
    let resource = volume(&h.session, "guest", "");
    h.gateway
        .prune_previews()
        .set_response(vec![resource.clone()]);
    let error = h.coordinator.update(cx, |c, cx| {
        c.wslc_resource_operation(
            h.session.clone(),
            ResourceOperation::Prune(WslcResourceKind::Volume),
            Some(ResourceConfirmation::new(vec![resource])),
            cx,
        )
        .unwrap();
        c.wslc_command(
            Some(h.session.clone()),
            WslcCommand::TerminateSession,
            true,
            cx,
        )
        .unwrap_err()
    });
    assert!(matches!(error.kind(), ErrorKind::ResourceLocked { .. }));
    h.wait(cx);
    assert_eq!(h.gateway.resource_operations().calls().len(), 1);
    assert!(h.gateway.actions().calls().is_empty());
}

#[gpui_kit::test]
fn standby_logout_refreshes_only_the_readonly_credential_index(cx: &mut TestAppContext) {
    let h = Harness::new(cx, true);
    h.gateway
        .registry_index()
        .set_response(vec![RegistryCredential::new(
            "https://index.docker.io/v1/",
            "alice",
        )]);
    h.coordinator.update(cx, |c, cx| {
        c.wslc_registry_logout("https://index.docker.io/v1/".into(), cx)
            .unwrap();
    });
    h.wait(cx);
    assert_eq!(
        h.gateway.registry_logouts().calls(),
        ["https://index.docker.io/v1/"]
    );
    assert!(h.gateway.discovery().calls().is_empty());
    assert!(h.gateway.resources().calls().is_empty());
    assert!(h.gateway.actions().calls().is_empty());
    assert!(h.gateway.streams().calls().is_empty());
}

#[gpui_kit::test]
fn standby_login_locks_the_real_default_session_during_authentication(cx: &mut TestAppContext) {
    let h = Harness::new(cx, true);
    let error = h.coordinator.update(cx, |c, cx| {
        c.wslc_registry_login(
            None,
            "ghcr.io".into(),
            "alice".into(),
            b"private-pat".to_vec(),
            cx,
        )
        .unwrap();
        c.wslc_command(None, WslcCommand::StartDefaultSession, false, cx)
            .unwrap_err()
    });
    assert!(matches!(error.kind(), ErrorKind::ResourceLocked { .. }));
    h.wait(cx);
    assert_eq!(
        h.gateway.registry_logins().calls(),
        [(None, "ghcr.io".into(), "alice".into(), 11)]
    );
    assert!(!format!("{:?}", h.gateway.registry_logins().calls()).contains("private-pat"));
    assert!(h.gateway.actions().calls().is_empty());
}

#[gpui_kit::test]
fn tagged_image_removal_targets_the_selected_tag_and_locks_the_image_id(cx: &mut TestAppContext) {
    let h = Harness::new(cx, false);
    let image = WslcResource::new(
        &h.session.id,
        WslcResourceKind::Image,
        "sha256:123",
        "alpine:latest",
    )
    .with_properties(
        serde_json::json!({"Id":"sha256:123","RepoTags":["alpine:3.21","alpine:latest"]})
            .as_object()
            .unwrap()
            .clone(),
    );
    h.gateway
        .inspect()
        .set_response(vec![image.properties().clone()]);
    h.coordinator.update(cx, |c, cx| {
        c.wslc_resource_operation(
            h.session.clone(),
            ResourceOperation::Remove {
                kind: WslcResourceKind::Image,
                id: "sha256:123".into(),
            },
            Some(ResourceConfirmation::new(vec![image])),
            cx,
        )
        .unwrap();
        let error = cx
            .global::<AppServices>()
            .locks()
            .check([ResourceLock::WslcResourceExclusive(
                h.session.id.clone(),
                WslcResourceKind::Image,
                "sha256:123".into(),
            )])
            .unwrap_err();
        assert!(matches!(error.kind(), ErrorKind::ResourceLocked { .. }));
    });
    h.wait(cx);
    assert_eq!(
        h.gateway.resource_operations().calls(),
        [(
            h.session.id.clone(),
            ResourceOperation::Remove {
                kind: WslcResourceKind::Image,
                id: "alpine:latest".into()
            }
        )]
    );
}
