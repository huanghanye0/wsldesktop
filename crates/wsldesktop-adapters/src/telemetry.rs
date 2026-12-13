use wsldesktop_core::{
    error::DomainResult,
    ports::{HostTelemetryPort, HostTelemetrySnapshot},
    telemetry::TelemetryRequest,
};

#[cfg(windows)]
mod windows;

pub struct NativeHostTelemetryPort;

impl HostTelemetryPort for NativeHostTelemetryPort {
    fn sample(&self) -> DomainResult<HostTelemetrySnapshot> {
        self.sample_for(&TelemetryRequest::default())
    }
    fn sample_for(&self, request: &TelemetryRequest) -> DomainResult<HostTelemetrySnapshot> {
        #[cfg(windows)]
        {
            windows::sample(request)
        }
        #[cfg(not(windows))]
        {
            let _ = request;
            crate::unsupported()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessSample {
    pid: u32,
    session_id: u32,
    name: String,
    private_working_set_bytes: u64,
    working_set_bytes: u64,
    created_100ns: u64,
    kernel_time_100ns: u64,
    user_time_100ns: u64,
}

impl ProcessSample {
    pub fn pid(&self) -> u32 {
        self.pid
    }
    pub fn session_id(&self) -> u32 {
        self.session_id
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn private_working_set_bytes(&self) -> u64 {
        self.private_working_set_bytes
    }
    pub fn working_set_bytes(&self) -> u64 {
        self.working_set_bytes
    }
    pub fn created_100ns(&self) -> u64 {
        self.created_100ns
    }
    pub fn kernel_time_100ns(&self) -> u64 {
        self.kernel_time_100ns
    }
    pub fn user_time_100ns(&self) -> u64 {
        self.user_time_100ns
    }
}

pub fn query_process(pid: u32) -> DomainResult<Option<ProcessSample>> {
    #[cfg(windows)]
    {
        windows::process_by_pid(pid)
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        crate::unsupported()
    }
}

pub fn query_processes() -> DomainResult<Vec<ProcessSample>> {
    #[cfg(windows)]
    {
        windows::processes()
    }
    #[cfg(not(windows))]
    {
        crate::unsupported()
    }
}
