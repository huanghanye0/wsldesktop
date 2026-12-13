use super::{ConfigApproval, ConfigSaved, ConfigTarget, backups_dir};
use crate::{
    coordinator::{AppCoordinator, WorkerMessage},
    features::tasks::worker::TaskJob,
    io::catch_domain,
    services::AppServices,
};
use gpui_kit::Context;
use std::path::PathBuf;
use wsldesktop_core::{
    configuration::{
        ConfigChanges, ConfigSnapshot, GuestConfigRequest, HostConfigKind, HostConfigRequest,
    },
    error::{DomainError, DomainResult, ErrorKind},
    resource_lock::ResourceLock,
    task::{TaskId, TaskKind, TaskTarget},
    task_engine::TaskRequest,
};

impl AppCoordinator {
    fn submit_with_reply<T: Send + 'static>(
        &mut self,
        request: TaskRequest,
        run: impl FnOnce(
            TaskId,
            async_channel::Sender<WorkerMessage>,
            async_channel::Sender<DomainResult<T>>,
        ) -> DomainResult<()>
        + Send
        + 'static,
        cx: &mut Context<Self>,
    ) -> DomainResult<(TaskId, async_channel::Receiver<DomainResult<T>>)> {
        let messages = self.worker_sender();
        let (reply, receiver) = async_channel::bounded(1);
        let job = TaskJob::new(move |reporter| run(reporter.id(), messages, reply));
        let id = self.submit(request, job, cx)?;
        Ok((id, receiver))
    }

    pub(crate) fn save_install_location(
        &mut self,
        root: PathBuf,
        expected: Option<[u8; 32]>,
        cx: &mut Context<Self>,
    ) -> DomainResult<async_channel::Receiver<DomainResult<()>>> {
        let host = cx.global::<AppServices>().host().clone();
        let backups = backups_dir(cx).join("wslconfig");
        let request = TaskRequest::new(TaskKind::ConfigWrite, TaskTarget::Host)
            .with_locks([ResourceLock::WslGlobalExclusive]);
        let (_, receiver) = self.submit_with_reply(
            request,
            move |id, messages, reply| {
                let result =
                    catch_domain(|| host.set_wsl_install_location(&root, expected, &backups));
                messages
                    .send_blocking(WorkerMessage::InstallLocationResult(
                        id,
                        root,
                        result.clone(),
                        reply,
                    ))
                    .map_err(|_| DomainError::new(ErrorKind::Cancelled))?;
                result
            },
            cx,
        )?;
        Ok(receiver)
    }

    pub(crate) fn load_distro_configuration(
        &mut self,
        request: GuestConfigRequest,
        cx: &mut Context<Self>,
    ) -> DomainResult<async_channel::Receiver<DomainResult<ConfigSnapshot>>> {
        let name = request.distro().name.clone();
        let gateway = cx.global::<AppServices>().wsl().clone();
        let task_req = TaskRequest::new(TaskKind::ConfigRead, TaskTarget::WslDistro(name.clone()))
            .with_locks([
                ResourceLock::WslGlobalShared,
                ResourceLock::WslDistroExclusive(name),
            ]);
        let (_, receiver) = self.submit_with_reply(
            task_req,
            move |id, messages, reply| {
                let result = catch_domain(|| gateway.load_distro_config(&request));
                let status = result.as_ref().map(|_| ()).map_err(Clone::clone);
                messages
                    .send_blocking(WorkerMessage::ConfigurationResult(id, result, reply))
                    .map_err(|_| DomainError::new(ErrorKind::Cancelled))?;
                status
            },
            cx,
        )?;
        Ok(receiver)
    }

    pub(crate) fn save_configuration(
        &mut self,
        target: ConfigTarget,
        expected: ConfigSnapshot,
        bytes: Vec<u8>,
        changes: ConfigChanges,
        approval: Option<ConfigApproval>,
        cx: &mut Context<Self>,
    ) -> DomainResult<(
        TaskId,
        async_channel::Receiver<DomainResult<ConfigSnapshot>>,
    )> {
        let services = cx.global::<AppServices>();
        let (host, wsl, wslc) = (
            services.host().clone(),
            services.wsl().clone(),
            services.wslc().clone(),
        );
        let backups = backups_dir(cx);
        let (task_target, locks) = match &target {
            ConfigTarget::Host(HostConfigKind::WslConfig) => {
                (TaskTarget::Host, vec![ResourceLock::WslGlobalExclusive])
            }
            ConfigTarget::Host(_) => (
                TaskTarget::Host,
                self.stores()
                    .wslc()
                    .read(cx)
                    .snapshot()
                    .sessions
                    .iter()
                    .map(|s| ResourceLock::WslcSessionExclusive(s.id.clone()))
                    .chain(
                        wslc.default_session_name()
                            .ok()
                            .map(ResourceLock::WslcSessionExclusive),
                    )
                    .collect(),
            ),
            ConfigTarget::Distro(request) => (
                TaskTarget::WslDistro(request.distro().name.clone()),
                vec![
                    ResourceLock::WslGlobalShared,
                    ResourceLock::WslDistroExclusive(request.distro().name.clone()),
                ],
            ),
        };
        let task_req = TaskRequest::new(TaskKind::ConfigWrite, task_target).with_locks(locks);
        self.submit_with_reply(
            task_req,
            move |id, messages, reply| {
                let result = catch_domain(|| match &target {
                    ConfigTarget::Host(kind) => {
                        let req = HostConfigRequest::new(*kind, backups);
                        match &approval {
                            Some(ConfigApproval::WslcSource(a)) => {
                                host.save_host_config_source(&req, &expected, &bytes, a)
                            }
                            Some(ConfigApproval::DefaultUser(_)) => {
                                Err(DomainError::new(ErrorKind::UnsupportedCapability))
                            }
                            None => host.save_host_config(&req, &expected, &bytes),
                        }
                    }
                    ConfigTarget::Distro(request) => {
                        let req = match &approval {
                            Some(ConfigApproval::DefaultUser(a)) => request
                                .as_ref()
                                .clone()
                                .with_default_user_approval(a.as_ref().clone()),
                            Some(ConfigApproval::WslcSource(_)) => {
                                return Err(DomainError::new(ErrorKind::UnsupportedCapability));
                            }
                            None => request.as_ref().clone(),
                        };
                        wsl.save_distro_config(&req, &expected, &bytes)
                    }
                });
                match result {
                    Ok(snapshot) => {
                        let runtime =
                            (matches!(target, ConfigTarget::Host(HostConfigKind::WslcSettings))
                                && changes.is_restart_required())
                            .then(|| catch_domain(|| wslc.discover()));
                        let mut event = ConfigSaved::new(target, snapshot, changes);
                        if let Some(runtime) = runtime {
                            event = event.with_wslc_runtime(runtime);
                        }
                        messages
                            .send_blocking(WorkerMessage::ConfigurationSaved(id, event, reply))
                            .map_err(|_| DomainError::new(ErrorKind::Cancelled))
                    }
                    Err(error) => {
                        let _ = messages.send_blocking(WorkerMessage::ConfigurationResult(
                            id,
                            Err(error.clone()),
                            reply,
                        ));
                        Err(error)
                    }
                }
            },
            cx,
        )
    }
}
