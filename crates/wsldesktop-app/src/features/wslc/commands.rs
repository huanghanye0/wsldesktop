use super::{is_session_ready, same_session_identity};
use crate::{
    coordinator::{AppCoordinator, WorkerMessage},
    features::tasks::worker::TaskJob,
    io::{catch_domain, send_io},
    services::AppServices,
};
use async_channel::Sender;
use gpui_kit::Context;
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    ports::{
        CancellationToken, HostIntegration, TerminalTarget, WslcAction, WslcGateway, WslcSession,
    },
    resource_lock::{ResourceLock, WslcResourceKind},
    settings::TerminalProfile,
    task::{TaskId, TaskKind, TaskTarget},
    task_engine::TaskRequest,
    wslc::run::{RunContainerOptions, RunMode},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContainerCommand {
    Start,
    Stop,
    Restart,
    Remove,
    Exec,
}

#[derive(Clone, Debug)]
pub enum WslcCommand {
    StartDefaultSession,
    SessionShell,
    TerminateSession,
    Containers {
        ids: Vec<String>,
        command: ContainerCommand,
    },
    RunInteractive(Box<RunContainerOptions>),
}

impl WslcCommand {
    fn kind(&self) -> TaskKind {
        match self {
            Self::StartDefaultSession => TaskKind::WslcSessionStart,
            Self::TerminateSession => TaskKind::WslcSessionTerminate,
            Self::RunInteractive(_) => TaskKind::WslcRun,
            Self::SessionShell => TaskKind::WslcStart,
            Self::Containers { command, .. } => match command {
                ContainerCommand::Stop => TaskKind::WslcStop,
                ContainerCommand::Restart => TaskKind::WslcRestart,
                ContainerCommand::Remove => TaskKind::WslcResourceRemove,
                ContainerCommand::Start | ContainerCommand::Exec => TaskKind::WslcStart,
            },
        }
    }

    pub(crate) fn locks(&self, session: Option<&WslcSession>) -> Vec<ResourceLock> {
        let name = session.map_or("__default__", |s| s.id.as_str());
        match self {
            Self::StartDefaultSession | Self::TerminateSession => {
                vec![ResourceLock::WslcSessionExclusive(name.into())]
            }
            Self::Containers { ids, .. } => {
                std::iter::once(ResourceLock::WslcSessionShared(name.into()))
                    .chain(ids.iter().map(|id| {
                        ResourceLock::WslcResourceExclusive(
                            name.into(),
                            WslcResourceKind::Container,
                            id.clone(),
                        )
                    }))
                    .collect()
            }
            _ => vec![ResourceLock::WslcSessionShared(name.into())],
        }
    }
}

impl AppCoordinator {
    pub fn wslc_command(
        &mut self,
        expected: Option<WslcSession>,
        command: WslcCommand,
        confirmed: bool,
        cx: &mut Context<Self>,
    ) -> DomainResult<()> {
        if !matches!(command, WslcCommand::StartDefaultSession)
            && !expected.as_ref().is_some_and(is_session_ready)
        {
            return Err(DomainError::new(ErrorKind::PermissionDenied));
        }
        if matches!(command, WslcCommand::TerminateSession) && !confirmed {
            return Err(DomainError::new(ErrorKind::ConfirmationRequired));
        }
        if let WslcCommand::RunInteractive(options) = &command {
            options.validate()?;
        }
        let services = cx.global::<AppServices>();
        let locks = if matches!(command, WslcCommand::StartDefaultSession) {
            vec![ResourceLock::WslcSessionExclusive(
                services.wslc().default_session_name()?,
            )]
        } else {
            command.locks(expected.as_ref())
        };
        let guard = services
            .locks()
            .try_acquire(TaskId::new(0), command.kind(), locks)?;
        let (gateway, host) = (services.wslc().clone(), services.host().clone());
        let profile = self
            .stores()
            .settings()
            .read(cx)
            .preferences()
            .terminal_profile
            .clone();
        self.stores().wslc().update(cx, |s, cx| s.begin_action(cx));
        let sender = self.worker_sender();
        let worker_sender = sender.clone();
        send_io(&sender, move || {
            let session = expected.as_ref().map(|s| s.id.clone());
            let result = catch_domain(|| {
                let cancellation = CancellationToken::default();
                if matches!(command, WslcCommand::StartDefaultSession) {
                    return gateway.execute(&WslcAction::StartDefaultSession, &cancellation);
                }
                let expected = expected
                    .as_ref()
                    .ok_or_else(|| DomainError::new(ErrorKind::PermissionDenied))?;
                fresh_session(gateway.as_ref(), expected)?;
                let exec = ExecContext {
                    gateway: gateway.as_ref(),
                    host: host.as_ref(),
                    sender: &worker_sender,
                    profile: &profile,
                    cancellation: &cancellation,
                };
                match command {
                    WslcCommand::SessionShell => {
                        exec.open_terminal(TerminalTarget::WslcSession(expected.id.clone()))
                    }
                    WslcCommand::TerminateSession => gateway.execute(
                        &WslcAction::TerminateSession(expected.id.clone()),
                        &cancellation,
                    ),
                    WslcCommand::RunInteractive(options) => {
                        exec.open_terminal(TerminalTarget::WslcRun {
                            session: expected.id.clone(),
                            options,
                        })
                    }
                    WslcCommand::Containers { ids, command } => {
                        exec.run_containers(&expected.id, ids, command, confirmed)
                    }
                    WslcCommand::StartDefaultSession => unreachable!(),
                }
            });
            WorkerMessage::WslcInstantFinished(session, result, guard)
        });
        Ok(())
    }

    pub fn run_wslc_container(
        &mut self,
        expected: WslcSession,
        options: RunContainerOptions,
        cx: &mut Context<Self>,
    ) -> DomainResult<Option<TaskId>> {
        options.validate()?;
        if !is_session_ready(&expected) {
            return Err(DomainError::new(ErrorKind::PermissionDenied));
        }
        if options.mode == RunMode::Interactive {
            self.wslc_command(
                Some(expected),
                WslcCommand::RunInteractive(Box::new(options)),
                false,
                cx,
            )?;
            return Ok(None);
        }
        let gateway = cx.global::<AppServices>().wslc().clone();
        let sender = self.worker_sender();
        let request = TaskRequest::new(
            TaskKind::WslcRun,
            TaskTarget::WslcSession(expected.id.clone()),
        );
        self.submit(
            request,
            TaskJob::new(move |reporter| {
                fresh_session(gateway.as_ref(), &expected)?;
                let id = gateway.run_container(&expected.id, &options, reporter.cancellation())?;
                reporter.log(&id)?;
                let _ = sender.send_blocking(WorkerMessage::WslcContainersChanged(expected.id));
                Ok(())
            }),
            cx,
        )
        .map(Some)
    }
}

struct ExecContext<'a> {
    gateway: &'a dyn WslcGateway,
    host: &'a dyn HostIntegration,
    sender: &'a Sender<WorkerMessage>,
    profile: &'a TerminalProfile,
    cancellation: &'a CancellationToken,
}

impl ExecContext<'_> {
    fn open_terminal(&self, target: TerminalTarget) -> DomainResult<()> {
        if *self.profile == TerminalProfile::Integrated {
            let _ = self
                .sender
                .send_blocking(WorkerMessage::OpenIntegratedTerminal(target));
            Ok(())
        } else {
            self.host.open_terminal(&target, self.profile)
        }
    }

    fn run_containers(
        &self,
        session_id: &str,
        ids: Vec<String>,
        command: ContainerCommand,
        confirmed: bool,
    ) -> DomainResult<()> {
        if ids.is_empty() {
            return Err(DomainError::new(ErrorKind::UnsupportedCapability));
        }
        let resources = self
            .gateway
            .list_resource_kind(session_id, WslcResourceKind::Container)?;
        for id in &ids {
            let resource = resources.iter().find(|r| &r.id == id).ok_or_else(|| {
                DomainError::new(ErrorKind::InvalidIdentifier { value: id.clone() })
            })?;
            let needs_confirm = command == ContainerCommand::Remove
                || (resource.is_running()
                    && matches!(command, ContainerCommand::Stop | ContainerCommand::Restart));
            if !confirmed && needs_confirm {
                return Err(DomainError::new(ErrorKind::ConfirmationRequired));
            }
            if command == ContainerCommand::Exec && !resource.is_running() {
                return Err(DomainError::new(ErrorKind::UnsupportedCapability));
            }
        }
        for id in ids {
            let running = resources.iter().any(|r| r.id == id && r.is_running());
            if (command == ContainerCommand::Start && running)
                || (command == ContainerCommand::Stop && !running)
            {
                continue;
            }
            let session = session_id.to_owned();
            let action = match command {
                ContainerCommand::Start => WslcAction::StartContainer { session, id },
                ContainerCommand::Stop => WslcAction::StopContainer { session, id },
                ContainerCommand::Restart => WslcAction::RestartContainer { session, id },
                ContainerCommand::Remove => WslcAction::RemoveContainer {
                    session,
                    id,
                    force: running,
                },
                ContainerCommand::Exec => {
                    self.open_terminal(TerminalTarget::WslcContainer { session, id })?;
                    continue;
                }
            };
            self.gateway.execute(&action, self.cancellation)?;
        }
        Ok(())
    }
}

pub(super) fn fresh_session(gateway: &dyn WslcGateway, expected: &WslcSession) -> DomainResult<()> {
    let snapshot = gateway.discover()?;
    if let Some(error) = snapshot.diagnostic {
        return Err(error);
    }
    if !snapshot
        .sessions
        .iter()
        .any(|s| is_session_ready(s) && same_session_identity(s, expected))
    {
        return Err(DomainError::new(ErrorKind::InvalidIdentifier {
            value: expected.id.clone(),
        }));
    }
    Ok(())
}
