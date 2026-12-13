use crate::unsupported;
use std::path::Path;
use wsldesktop_core::{
    app_data_dir::ElevatedIpcDir, error::DomainResult, ports::*, settings::TerminalProfile,
};

pub struct BootstrapPorts;

impl WslGateway for BootstrapPorts {
    fn discover(&self) -> DomainResult<WslSnapshot> {
        unsupported()
    }
    fn execute(&self, _: &WslAction, _: &CancellationToken) -> DomainResult<()> {
        unsupported()
    }
}

impl WslcGateway for BootstrapPorts {
    fn discover(&self) -> DomainResult<WslcSnapshot> {
        unsupported()
    }
    fn list_resources(&self, _: &str) -> DomainResult<Vec<WslcResource>> {
        unsupported()
    }
    fn execute(&self, _: &WslcAction, _: &CancellationToken) -> DomainResult<()> {
        unsupported()
    }
}

impl HostIntegration for BootstrapPorts {
    fn open_path(&self, _: &Path) -> DomainResult<()> {
        unsupported()
    }
    fn open_terminal(
        &self,
        target: &TerminalTarget,
        profile: &TerminalProfile,
    ) -> DomainResult<()> {
        crate::terminal::TerminalLauncher.launch(target, profile)
    }
    fn set_app_autostart(&self, _: bool) -> DomainResult<()> {
        unsupported()
    }
    fn validate_elevated_ipc(&self, directory: &ElevatedIpcDir) -> DomainResult<()> {
        crate::elevated::validate_elevated_ipc(directory)
    }
}

impl HostTelemetryPort for BootstrapPorts {
    fn sample(&self) -> DomainResult<HostTelemetrySnapshot> {
        unsupported()
    }
}

impl UpdateCheckerPort for BootstrapPorts {
    fn check(&self, _: &UpdateRequest) -> DomainResult<Option<ReleaseInfo>> {
        unsupported()
    }
}
