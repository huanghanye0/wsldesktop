use super::{commands::fresh_session, is_session_ready, is_vhd_volume};
use crate::{
    coordinator::{AppCoordinator, WorkerMessage},
    io::{catch_domain, send_io},
    services::AppServices,
};
use gpui_kit::Context;
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    ports::{CancellationToken, WslcResource, WslcSession},
    resource_lock::{ResourceLock, WslcResourceKind},
    task::{TaskId, TaskKind},
    wslc::resources::{ResourceOperation, validate_registry, validate_registry_server},
};

pub struct ResourceConfirmation {
    resources: Vec<WslcResource>,
    destroy_vhd: bool,
}

impl ResourceConfirmation {
    pub fn new(resources: Vec<WslcResource>) -> Self {
        Self {
            resources,
            destroy_vhd: false,
        }
    }
    pub fn with_vhd_destruction(mut self, confirmed: bool) -> Self {
        self.destroy_vhd = confirmed;
        self
    }
}

struct ResourceDispatch {
    session: Option<String>,
    kind: WslcResourceKind,
    task: TaskKind,
    locks: Vec<ResourceLock>,
}

impl AppCoordinator {
    pub fn wslc_resource_operation(
        &mut self,
        expected: WslcSession,
        operation: ResourceOperation,
        confirmation: Option<ResourceConfirmation>,
        cx: &mut Context<Self>,
    ) -> DomainResult<()> {
        operation.arguments()?;
        if !is_session_ready(&expected) {
            return Err(DomainError::new(ErrorKind::PermissionDenied));
        }
        let (kind, task, ids) = match &operation {
            ResourceOperation::CreateVolume(opts) => (
                WslcResourceKind::Volume,
                TaskKind::WslcResourceCreate,
                vec![opts.name().to_owned()],
            ),
            ResourceOperation::CreateNetwork(opts) => (
                WslcResourceKind::Network,
                TaskKind::WslcResourceCreate,
                vec![opts.name.clone()],
            ),
            ResourceOperation::Remove { kind, id } => {
                let consent = confirmation
                    .as_ref()
                    .filter(|c| {
                        c.resources.len() == 1
                            && c.resources[0].kind == *kind
                            && c.resources[0].id == *id
                            && c.resources[0].session == expected.id
                    })
                    .ok_or_else(|| DomainError::new(ErrorKind::ConfirmationRequired))?;
                if is_vhd_volume(&consent.resources[0]) && !consent.destroy_vhd {
                    return Err(DomainError::new(ErrorKind::ConfirmationRequired));
                }
                (*kind, TaskKind::WslcResourceRemove, vec![id.clone()])
            }
            ResourceOperation::Prune(kind) => {
                let consent = confirmation
                    .as_ref()
                    .filter(|c| {
                        c.resources
                            .iter()
                            .all(|r| r.kind == *kind && r.session == expected.id)
                    })
                    .ok_or_else(|| DomainError::new(ErrorKind::ConfirmationRequired))?;
                (
                    *kind,
                    TaskKind::WslcPrune,
                    consent.resources.iter().map(|r| r.id.clone()).collect(),
                )
            }
        };
        let gateway = cx.global::<AppServices>().wslc().clone();
        let scope =
            ResourceDispatch {
                session: Some(expected.id.clone()),
                kind,
                task,
                locks: std::iter::once(ResourceLock::WslcSessionShared(expected.id.clone()))
                    .chain(ids.into_iter().map(|id| {
                        ResourceLock::WslcResourceExclusive(expected.id.clone(), kind, id)
                    }))
                    .collect(),
            };
        self.dispatch_wslc_resource(
            scope,
            move || {
                fresh_session(gateway.as_ref(), &expected)?;
                let mut operation = operation;
                match &operation {
                    ResourceOperation::Remove { kind, id } => {
                        let fresh = gateway.inspect_resource(&expected.id, *kind, id)?;
                        let consent = confirmation.as_ref().unwrap();
                        if fresh.len() != 1 || &fresh[0] != consent.resources[0].properties() {
                            return Err(DomainError::new(ErrorKind::ConfirmationRequired));
                        }
                        let reference = &consent.resources[0].name;
                        if *kind == WslcResourceKind::Image && reference != id {
                            let has_tag = fresh[0]
                                .get("RepoTags")
                                .and_then(|v| v.as_array())
                                .is_some_and(|tags| {
                                    tags.iter().any(|t| t.as_str() == Some(reference))
                                });
                            if !has_tag {
                                return Err(DomainError::new(ErrorKind::ConfirmationRequired));
                            }
                            operation = ResourceOperation::Remove {
                                kind: *kind,
                                id: reference.clone(),
                            };
                        }
                    }
                    ResourceOperation::Prune(kind) => {
                        let fresh = gateway.prune_candidates(&expected.id, *kind)?;
                        let consent = confirmation.as_ref().unwrap();
                        if resource_ids(&fresh) != resource_ids(&consent.resources) {
                            return Err(DomainError::new(ErrorKind::ConfirmationRequired));
                        }
                        if fresh.is_empty() {
                            return Ok(());
                        }
                    }
                    _ => {}
                }
                gateway.resource_operation(&expected.id, &operation, &CancellationToken::default())
            },
            cx,
        )
    }

    pub fn wslc_registry_login(
        &mut self,
        expected: Option<WslcSession>,
        server: String,
        username: String,
        password: Vec<u8>,
        cx: &mut Context<Self>,
    ) -> DomainResult<()> {
        validate_registry(&server, &username, &password)?;
        let gateway = cx.global::<AppServices>().wslc().clone();
        let session = expected.as_ref().map(|s| s.id.clone());
        let (locked_session, session_lock) = if let Some(s) = &expected {
            if !is_session_ready(s) {
                return Err(DomainError::new(ErrorKind::PermissionDenied));
            }
            (s.id.clone(), ResourceLock::WslcSessionShared(s.id.clone()))
        } else {
            let name = gateway.default_session_name()?;
            (name.clone(), ResourceLock::WslcSessionExclusive(name))
        };
        let scope = ResourceDispatch {
            session: Some(locked_session),
            kind: WslcResourceKind::Registry,
            task: TaskKind::WslcRegistryLogin,
            locks: vec![session_lock, registry_lock(&server)],
        };
        self.dispatch_wslc_resource(
            scope,
            move || {
                if let Some(expected) = &expected {
                    fresh_session(gateway.as_ref(), expected)?;
                }
                gateway.registry_login(
                    session.as_deref(),
                    &server,
                    &username,
                    &password,
                    &CancellationToken::default(),
                )
            },
            cx,
        )
    }

    pub fn wslc_registry_logout(
        &mut self,
        server: String,
        cx: &mut Context<Self>,
    ) -> DomainResult<()> {
        validate_registry_server(&server)?;
        let gateway = cx.global::<AppServices>().wslc().clone();
        let scope = ResourceDispatch {
            session: None,
            kind: WslcResourceKind::Registry,
            task: TaskKind::WslcRegistryLogout,
            locks: vec![registry_lock(&server)],
        };
        self.dispatch_wslc_resource(
            scope,
            move || gateway.registry_logout(&server, &CancellationToken::default()),
            cx,
        )
    }

    fn dispatch_wslc_resource(
        &mut self,
        scope: ResourceDispatch,
        job: impl FnOnce() -> DomainResult<()> + Send + 'static,
        cx: &mut Context<Self>,
    ) -> DomainResult<()> {
        let guard = cx.global::<AppServices>().locks().try_acquire(
            TaskId::new(0),
            scope.task,
            scope.locks,
        )?;
        self.stores().wslc().update(cx, |s, cx| s.begin_action(cx));
        let sender = self.worker_sender();
        send_io(&sender, move || {
            WorkerMessage::WslcResourceFinished(scope.session, scope.kind, catch_domain(job), guard)
        });
        Ok(())
    }
}

pub(crate) fn registry_lock(server: &str) -> ResourceLock {
    ResourceLock::WslcResourceExclusive(
        "__registry_credentials__".into(),
        WslcResourceKind::Registry,
        server.to_ascii_lowercase(),
    )
}

fn resource_ids(resources: &[WslcResource]) -> std::collections::BTreeSet<&str> {
    resources.iter().map(|r| r.id.as_str()).collect()
}
