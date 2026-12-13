use std::sync::Arc;
use wsldesktop_core::{
    error::DomainResult,
    tray::{TrayRegistration, TraySink, TraySnapshot},
};

#[cfg(windows)]
mod windows;

pub(crate) fn start(
    snapshot: TraySnapshot,
    sink: Arc<dyn TraySink>,
) -> DomainResult<Box<dyn TrayRegistration>> {
    #[cfg(windows)]
    {
        windows::start(snapshot, sink)
    }
    #[cfg(not(windows))]
    {
        let _ = (snapshot, sink);
        crate::unsupported()
    }
}
