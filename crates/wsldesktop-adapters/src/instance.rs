use async_channel::Receiver;
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    instance::{ActivationRequest, ShutdownOutcome},
};

pub struct ShutdownCall {
    reply: std::sync::mpsc::SyncSender<ShutdownOutcome>,
    delivery: Receiver<DomainResult<()>>,
    deadline: std::time::Instant,
}
impl ShutdownCall {
    pub fn is_expired(&self) -> bool {
        std::time::Instant::now() >= self.deadline
    }
    pub fn respond(self, outcome: ShutdownOutcome) -> Receiver<DomainResult<()>> {
        if self.reply.try_send(outcome).is_err() {
            let (sender, receiver) = async_channel::bounded(1);
            let _ = sender.try_send(Err(DomainError::new(ErrorKind::CommandTimeout)));
            return receiver;
        }
        self.delivery
    }
}

#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub(crate) fn current_user_sid() -> DomainResult<String> {
    windows::current_sid()
}

pub struct SingleInstance {
    requests: Receiver<ActivationRequest>,
    shutdowns: Receiver<ShutdownCall>,
    pipe_name: String,
    #[cfg(windows)]
    _lease: windows::Lease,
}

impl SingleInstance {
    pub fn shutdown_running(namespace: &str) -> DomainResult<ShutdownOutcome> {
        #[cfg(windows)]
        {
            windows::shutdown_running(namespace)
        }
        #[cfg(not(windows))]
        {
            let _ = namespace;
            crate::unsupported()
        }
    }
    pub fn acquire(namespace: &str) -> DomainResult<Option<Self>> {
        #[cfg(windows)]
        {
            windows::acquire(namespace)
        }
        #[cfg(not(windows))]
        {
            let _ = namespace;
            crate::unsupported()
        }
    }
    pub fn activate(namespace: &str, request: &ActivationRequest) -> DomainResult<()> {
        #[cfg(windows)]
        {
            windows::activate(namespace, request)
        }
        #[cfg(not(windows))]
        {
            let _ = (namespace, request);
            crate::unsupported()
        }
    }
    pub fn activation_requests(&self) -> Receiver<ActivationRequest> {
        self.requests.clone()
    }
    pub fn shutdown_requests(&self) -> Receiver<ShutdownCall> {
        self.shutdowns.clone()
    }
    pub fn pipe_name(&self) -> &str {
        &self.pipe_name
    }
}
