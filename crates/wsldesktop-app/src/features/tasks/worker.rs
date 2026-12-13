use crate::coordinator::WorkerMessage;
use async_channel::Sender;
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::mpsc,
};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    log_ring::TaskLogRing,
    ports::CancellationToken,
    task::{TaskId, TaskProgress},
};

pub struct TaskJob {
    run: Box<dyn FnOnce(TaskReporter) -> DomainResult<()> + Send>,
    cleanup: Option<Box<dyn FnOnce() -> DomainResult<()> + Send>>,
}

impl TaskJob {
    pub fn new(run: impl FnOnce(TaskReporter) -> DomainResult<()> + Send + 'static) -> Self {
        Self {
            run: Box::new(run),
            cleanup: None,
        }
    }
    pub fn with_cleanup(
        mut self,
        cleanup: impl FnOnce() -> DomainResult<()> + Send + 'static,
    ) -> Self {
        self.cleanup = Some(Box::new(cleanup));
        self
    }

    pub(crate) fn start(
        self,
        id: TaskId,
        cancellation: CancellationToken,
        sender: Sender<WorkerMessage>,
        keepalive: Vec<Box<dyn Send>>,
    ) -> DomainResult<()> {
        std::thread::Builder::new()
            .name(format!("task-{}", id.value()))
            .spawn(move || {
                drop(keepalive);
                let reporter = TaskReporter {
                    id,
                    cancellation: cancellation.clone(),
                    sender: sender.clone(),
                };
                let mut result = if cancellation.is_cancelled() {
                    Err(DomainError::new(ErrorKind::Cancelled))
                } else {
                    catch_unwind(AssertUnwindSafe(|| (self.run)(reporter)))
                        .unwrap_or_else(|_| Err(DomainError::new(ErrorKind::CommandFailed)))
                };
                if (cancellation.is_cancelled() || result.is_err())
                    && let Some(cleanup) = self.cleanup
                {
                    let cleanup_result = catch_unwind(AssertUnwindSafe(cleanup))
                        .unwrap_or_else(|_| Err(DomainError::new(ErrorKind::CommandFailed)));
                    if cleanup_result.is_err() {
                        result = cleanup_result;
                    }
                }
                let _ = sender.send_blocking(WorkerMessage::TaskFinished(id, result));
            })
            .map(|_| ())
            .map_err(|_| DomainError::new(ErrorKind::CommandFailed))
    }
}

#[derive(Clone)]
pub struct TaskReporter {
    id: TaskId,
    cancellation: CancellationToken,
    sender: Sender<WorkerMessage>,
}

impl TaskReporter {
    pub fn id(&self) -> TaskId {
        self.id
    }
    pub fn outcome(&self, outcome: wsldesktop_core::task::TaskOutcome) -> DomainResult<()> {
        self.send(WorkerMessage::TaskOutcome(self.id, outcome))
    }
    pub fn cancellation(&self) -> &CancellationToken {
        &self.cancellation
    }
    pub fn progress(&self, progress: TaskProgress) -> DomainResult<()> {
        self.send(WorkerMessage::TaskProgress(self.id, progress))
    }
    pub fn log(&self, text: &str) -> DomainResult<()> {
        let mut ring = TaskLogRing::default();
        ring.append(text);
        self.send(WorkerMessage::TaskLog(self.id, ring))
    }
    pub fn enter_non_interruptible(&self) -> DomainResult<()> {
        let (sender, receiver) = mpsc::sync_channel(1);
        self.send(WorkerMessage::EnterNonInterruptible(self.id, sender))?;
        receiver
            .recv()
            .unwrap_or_else(|_| Err(DomainError::new(ErrorKind::Cancelled)))
    }
    pub fn install_migration(
        &self,
        transaction: wsldesktop_core::migration::MigrationTransaction,
    ) -> DomainResult<()> {
        let (sender, receiver) = mpsc::sync_channel(1);
        self.send(WorkerMessage::InstallMigration(
            self.id,
            transaction,
            sender,
        ))?;
        receiver
            .recv()
            .unwrap_or_else(|_| Err(DomainError::new(ErrorKind::Cancelled)))
    }
    pub fn migration_archived(
        &self,
        id: wsldesktop_core::migration::MigrationId,
    ) -> DomainResult<()> {
        self.send(WorkerMessage::MigrationArchived(id))
    }
    fn send(&self, message: WorkerMessage) -> DomainResult<()> {
        self.sender
            .send_blocking(message)
            .map_err(|_| DomainError::new(ErrorKind::Cancelled))
    }
}

impl wsldesktop_core::ports::WslProgressSink for TaskReporter {
    fn progress(&self, progress: TaskProgress) -> DomainResult<()> {
        TaskReporter::progress(self, progress)
    }
    fn diagnostic(
        &self,
        context: wsldesktop_core::diagnostic::DiagnosticContext,
    ) -> DomainResult<()> {
        self.log(&format!("{context:?}"))
    }
}

impl wsldesktop_core::wslc::TransferProgressSink for TaskReporter {
    fn progress(&self, progress: TaskProgress) -> DomainResult<()> {
        TaskReporter::progress(self, progress)
    }
    fn diagnostic(
        &self,
        context: wsldesktop_core::diagnostic::DiagnosticContext,
    ) -> DomainResult<()> {
        self.log(&format!("{context:?}"))
    }
}
