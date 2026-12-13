use super::worker::{TaskJob, TaskReporter};
use crate::{
    coordinator::{AppCoordinator, CoordinatorEvent, WorkerMessage},
    services::AppServices,
};
use async_channel::Sender;
use gpui_kit::{Context, Task};
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    ports::{CancellationToken, DistroState, WslEnvironment, WslcAction, WslcEnvironment},
    settings::{AppSettings, WslcContainerRef},
    task::{TaskId, TaskKind, TaskOutcome, TaskState, TaskTarget},
    task_engine::TaskRequest,
};

#[derive(Default)]
pub(crate) struct WorkloadAutoStart {
    scheduled: bool,
    delay: Option<Task<()>>,
    batch: Option<Batch>,
}

struct Batch {
    reporter: TaskReporter,
    reply: Sender<DomainResult<()>>,
    children: BTreeSet<TaskId>,
    succeeded: u64,
    failed: u64,
    skipped: u64,
    first_error: Option<DomainError>,
    session: Option<TaskId>,
    containers: Vec<WslcContainerRef>,
}

impl AppCoordinator {
    pub(crate) fn reconcile_wsl_keepalive(&self, cx: &mut Context<Self>) {
        let wsl = self.stores().wsl().read(cx);
        if wsl.error().is_some() || wsl.snapshot().environment != WslEnvironment::Ready {
            return;
        }
        let tasks = self.stores().tasks().read(cx);
        let stopped: Vec<_> = cx.global::<AppServices>().keepalive_distros().filter(|name| {
            !wsl.is_action_pending(name)
                && !tasks.records().iter().any(|record| {
                    record.kind == TaskKind::WslStart && record.state == TaskState::Running
                        && matches!(&record.target, TaskTarget::WslDistro(distro) if distro.eq_ignore_ascii_case(name))
                })
                && !wsl.snapshot().distros.iter().any(|distro| {
                    distro.name.eq_ignore_ascii_case(name) && distro.state == DistroState::Running
                })
        }).map(str::to_owned).collect();
        let handles: Vec<_> = stopped
            .iter()
            .filter_map(|name| cx.global_mut::<AppServices>().take_keepalive(name))
            .collect();
        if !handles.is_empty() {
            std::thread::spawn(move || drop(handles));
        }
    }

    pub fn schedule_workload_autostart(&mut self, autostart: bool, cx: &mut Context<Self>) {
        if !autostart || self.workload_autostart.scheduled {
            return;
        }
        self.workload_autostart.scheduled = true;
        let settings = self.stores().settings().read(cx).preferences().clone();
        let timer = cx
            .background_executor()
            .timer(Duration::from_secs(settings.autostart_delay_secs));
        self.workload_autostart.delay = Some(cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| {
                this.workload_autostart.delay = None;
                if settings.autostart_wsl_distros.is_empty()
                    && !settings.autostart_wslc_default_session
                    && settings.autostart_wslc_containers.is_empty()
                {
                    return;
                }
                let messages = this.worker_sender();
                let gateway = cx.global::<AppServices>().wslc().clone();
                let result = this.submit(
                    TaskRequest::new(TaskKind::WorkloadAutoStart, TaskTarget::Host),
                    TaskJob::new(move |reporter| {
                        let (reply, receiver) = async_channel::bounded(1);
                        let session = (settings.autostart_wslc_default_session
                            || !settings.autostart_wslc_containers.is_empty())
                        .then(|| gateway.default_session_name());
                        messages
                            .send_blocking(WorkerMessage::WorkloadAutoStart(
                                reporter, settings, session, reply,
                            ))
                            .map_err(|_| DomainError::new(ErrorKind::Cancelled))?;
                        receiver
                            .recv_blocking()
                            .unwrap_or_else(|_| Err(DomainError::new(ErrorKind::Cancelled)))
                    }),
                    cx,
                );
                if let Err(error) = result {
                    this.stores()
                        .tasks()
                        .update(cx, |store, cx| store.set_action_error(Some(error), cx));
                }
            });
        }));
    }

    pub(crate) fn begin_workload_autostart(
        &mut self,
        reporter: TaskReporter,
        settings: AppSettings,
        session: Option<DomainResult<String>>,
        reply: Sender<DomainResult<()>>,
        cx: &mut Context<Self>,
    ) {
        let mut batch = Batch {
            reporter,
            reply,
            children: BTreeSet::new(),
            succeeded: 0,
            failed: 0,
            skipped: 0,
            first_error: None,
            session: None,
            containers: Vec::new(),
        };
        if batch.reporter.cancellation().is_cancelled() {
            batch.skipped = settings
                .autostart_wsl_distros
                .iter()
                .map(|name| name.to_lowercase())
                .collect::<BTreeSet<_>>()
                .len() as u64
                + u64::from(settings.autostart_wslc_default_session)
                + settings
                    .autostart_wslc_containers
                    .iter()
                    .map(|container| (container.session.to_lowercase(), container.id.clone()))
                    .collect::<BTreeSet<_>>()
                    .len() as u64;
            self.workload_autostart.batch = Some(batch);
            self.reconcile_workload_autostart(cx);
            return;
        }
        let mut names = std::collections::BTreeSet::new();
        for name in settings.autostart_wsl_distros {
            if !names.insert(name.to_lowercase()) {
                continue;
            }
            let gateway = cx.global::<AppServices>().wsl().clone();
            let messages = self.worker_sender();
            let parent = batch.reporter.cancellation().clone();
            let request = TaskRequest::new(TaskKind::WslStart, TaskTarget::WslDistro(name.clone()))
                .with_parent(batch.reporter.id());
            let job = TaskJob::new(move |reporter| {
                check_start_cancellation(&reporter, &parent)?;
                wsldesktop_core::wsl_lifecycle::validate_distro_name(&name)?;
                let handle = retry_start(&reporter, &parent, || {
                    let snapshot = gateway.discover()?;
                    match snapshot.environment {
                        WslEnvironment::NotInstalled => {
                            return Err(DomainError::new(ErrorKind::WslNotInstalled));
                        }
                        WslEnvironment::ServiceUnavailable => {
                            return Err(DomainError::new(ErrorKind::WslServiceUnavailable));
                        }
                        WslEnvironment::Ready => {}
                    }
                    if !snapshot.distros.iter().any(|distro| {
                        distro.name.eq_ignore_ascii_case(&name) && !distro.is_orphaned
                    }) {
                        return Err(DomainError::new(ErrorKind::InvalidIdentifier {
                            value: name.clone(),
                        }));
                    }
                    check_start_cancellation(&reporter, &parent)?;
                    gateway.start_keepalive(&name, reporter.cancellation())
                })?;
                let (reply, receiver) = async_channel::bounded(1);
                messages
                    .send_blocking(WorkerMessage::WorkloadKeepalive(
                        name,
                        handle,
                        reporter.cancellation().clone(),
                        reply,
                    ))
                    .map_err(|_| DomainError::new(ErrorKind::Cancelled))?;
                receiver
                    .recv_blocking()
                    .unwrap_or_else(|_| Err(DomainError::new(ErrorKind::Cancelled)))
            });
            match self.submit(request, job, cx) {
                Ok(id) => {
                    batch.children.insert(id);
                }
                Err(error) => {
                    batch.failed += 1;
                    batch.first_error.get_or_insert(error);
                }
            }
        }
        if let Some(session) = session {
            match session {
                Ok(session) => {
                    let mut containers = BTreeSet::new();
                    for container in settings.autostart_wslc_containers {
                        if !containers
                            .insert((container.session.to_lowercase(), container.id.clone()))
                        {
                            continue;
                        }
                        if !container.session.eq_ignore_ascii_case(&session) {
                            batch.failed += 1;
                            batch.first_error.get_or_insert_with(|| {
                                DomainError::new(ErrorKind::PermissionDenied)
                            });
                        } else {
                            batch.containers.push(container);
                        }
                    }
                    if settings.autostart_wslc_default_session {
                        let gateway = cx.global::<AppServices>().wslc().clone();
                        let action = WslcAction::StartSession(session.clone());
                        let parent = batch.reporter.cancellation().clone();
                        match self.submit(
                            TaskRequest::new(
                                TaskKind::WslcSessionStart,
                                TaskTarget::WslcSession(session),
                            )
                            .with_parent(batch.reporter.id()),
                            TaskJob::new(move |reporter| {
                                retry_start(&reporter, &parent, || {
                                    gateway.start_workload(
                                        &action,
                                        reporter.cancellation(),
                                        &parent,
                                    )
                                })
                            }),
                            cx,
                        ) {
                            Ok(id) => {
                                batch.session = Some(id);
                                batch.children.insert(id);
                            }
                            Err(error) => {
                                batch.failed += 1;
                                batch.first_error.get_or_insert(error);
                                batch.skipped += batch.containers.len() as u64;
                                batch.containers.clear();
                            }
                        }
                    } else {
                        self.submit_autostart_containers(&mut batch, cx);
                    }
                }
                Err(error) => {
                    batch.failed += u64::from(settings.autostart_wslc_default_session)
                        + settings.autostart_wslc_containers.len() as u64;
                    batch.first_error.get_or_insert(error);
                }
            }
        }
        self.workload_autostart.batch = Some(batch);
        self.reconcile_workload_autostart(cx);
    }

    pub(crate) fn reconcile_workload_autostart(&mut self, cx: &mut Context<Self>) {
        let Some(mut batch) = self.workload_autostart.batch.take() else {
            return;
        };
        let tasks = self.stores().tasks().read(cx);
        let completed: Vec<_> = batch
            .children
            .iter()
            .filter_map(|id| {
                let record = tasks.engine.record(*id);
                (!record.is_some_and(|record| {
                    matches!(record.state, TaskState::Queued | TaskState::Running)
                }))
                .then_some((*id, record.cloned()))
            })
            .collect();
        let mut session_ready = false;
        for (id, record) in completed {
            batch.children.remove(&id);
            if batch.session == Some(id) {
                batch.session = None;
                session_ready = record
                    .as_ref()
                    .is_some_and(|record| record.state == TaskState::Succeeded);
                if !session_ready {
                    batch.skipped += batch.containers.len() as u64;
                    batch.containers.clear();
                }
            }
            match record.as_ref().map(|record| record.state) {
                Some(TaskState::Succeeded) => batch.succeeded += 1,
                Some(TaskState::Cancelled) => batch.skipped += 1,
                None if batch.reporter.cancellation().is_cancelled() => batch.skipped += 1,
                _ => {
                    batch.failed += 1;
                    if let Some(error) = record.and_then(|record| record.error) {
                        batch.first_error.get_or_insert(error);
                    }
                }
            }
        }
        if batch.reporter.cancellation().is_cancelled() {
            batch.skipped += batch.containers.len() as u64;
            batch.containers.clear();
        } else if session_ready {
            self.submit_autostart_containers(&mut batch, cx);
        }
        if !batch.children.is_empty() {
            self.workload_autostart.batch = Some(batch);
            return;
        }
        let outcome = TaskOutcome::WorkloadAutoStart {
            succeeded: batch.succeeded,
            failed: batch.failed,
            skipped: batch.skipped,
        };
        self.stores().tasks().update(cx, |store, cx| {
            let _ = store.engine.set_outcome(batch.reporter.id(), outcome);
            store.publish(cx);
        });
        let result = batch.first_error.map_or(Ok(()), Err);
        let _ = batch.reply.try_send(result);
        cx.emit(CoordinatorEvent::WorkloadAutoStartFinished(
            batch.reporter.id(),
        ));
    }
    fn submit_autostart_containers(&mut self, batch: &mut Batch, cx: &mut Context<Self>) {
        for container in std::mem::take(&mut batch.containers) {
            let gateway = cx.global::<AppServices>().wslc().clone();
            let request = TaskRequest::new(
                TaskKind::WslcStart,
                TaskTarget::WslcResource {
                    session: container.session.clone(),
                    id: container.id.clone(),
                },
            )
            .with_parent(batch.reporter.id());
            let parent = batch.reporter.cancellation().clone();
            let job = TaskJob::new(move |reporter| {
                check_start_cancellation(&reporter, &parent)?;
                if container.id.is_empty()
                    || container.id.starts_with('-')
                    || container.id.chars().any(char::is_control)
                {
                    return Err(DomainError::new(ErrorKind::InvalidIdentifier {
                        value: container.id,
                    }));
                }
                retry_start(&reporter, &parent, || {
                    let snapshot = gateway.discover()?;
                    if let Some(error) = snapshot.diagnostic {
                        return Err(error);
                    }
                    if snapshot.environment != WslcEnvironment::Ready {
                        return Err(DomainError::new(ErrorKind::WslcNotInstalled));
                    }
                    let session = snapshot
                        .sessions
                        .iter()
                        .find(|session| session.id.eq_ignore_ascii_case(&container.session))
                        .ok_or_else(|| DomainError::new(ErrorKind::UnsupportedCapability))?;
                    if !session.is_accessible {
                        return Err(DomainError::new(ErrorKind::PermissionDenied));
                    }
                    if !session.is_active {
                        return Err(DomainError::new(ErrorKind::UnsupportedCapability));
                    }
                    check_start_cancellation(&reporter, &parent)?;
                    gateway.start_workload(
                        &WslcAction::StartContainer {
                            session: container.session.clone(),
                            id: container.id.clone(),
                        },
                        reporter.cancellation(),
                        &parent,
                    )
                })
            });
            match self.submit(request, job, cx) {
                Ok(id) => {
                    batch.children.insert(id);
                }
                Err(error) => {
                    batch.failed += 1;
                    batch.first_error.get_or_insert(error);
                }
            }
        }
    }
}

fn retry_start<T>(
    reporter: &TaskReporter,
    parent: &CancellationToken,
    mut start: impl FnMut() -> DomainResult<T>,
) -> DomainResult<T> {
    for attempt in 0..3 {
        check_start_cancellation(reporter, parent)?;
        match start() {
            Err(error)
                if attempt < 2
                    && matches!(
                        error.kind(),
                        ErrorKind::CommandTimeout | ErrorKind::WslServiceUnavailable
                    ) =>
            {
                reporter.log(&format!("Retry {}/2: {}", attempt + 1, error))?;
                let deadline = Instant::now() + Duration::from_secs(1 << attempt);
                while Instant::now() < deadline {
                    check_start_cancellation(reporter, parent)?;
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
            result => return result,
        }
    }
    unreachable!("last attempt returns its result")
}

fn check_start_cancellation(
    reporter: &TaskReporter,
    parent: &CancellationToken,
) -> DomainResult<()> {
    if reporter.cancellation().is_cancelled() || parent.is_cancelled() {
        return Err(DomainError::new(ErrorKind::Cancelled));
    }
    Ok(())
}
