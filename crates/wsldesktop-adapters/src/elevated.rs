use serde::{Deserialize, Serialize};
use std::ffi::OsString;
pub use wsldesktop_core::ports::{ElevatedAction, ElevationOutcome};
use wsldesktop_core::{
    app_data_dir::ElevatedIpcDir,
    error::{DomainError, DomainResult, ErrorKind},
};

#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub(crate) use windows::PinnedDirectory;

use wsldesktop_core::diagnostic::DiagnosticContext;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    schema_version: u32,
    ipc_id: String,
    action: ElevatedAction,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Response {
    schema_version: u32,
    ipc_id: String,
    result: DomainResult<()>,
    logs: Vec<DiagnosticContext>,
}

pub struct ElevatedHelper;
impl ElevatedHelper {
    pub fn request(
        action: ElevatedAction,
    ) -> DomainResult<async_channel::Receiver<DomainResult<ElevationOutcome>>> {
        let (sender, receiver) = async_channel::bounded(1);
        std::thread::Builder::new()
            .name("uac-sta".into())
            .spawn(move || {
                #[cfg(windows)]
                let result = windows::request(action);
                #[cfg(not(windows))]
                let result = {
                    let _ = action;
                    crate::unsupported()
                };
                let _ = sender.send_blocking(result);
            })
            .map_err(|_| DomainError::new(ErrorKind::CommandFailed))?;
        Ok(receiver)
    }
}

pub fn dispatch_elevated_helper(args: &[OsString]) -> DomainResult<bool> {
    if args.first().is_none_or(|arg| arg != "--elevated-helper") {
        return Ok(false);
    }
    if args.len() != 3 || args[1] != "--ipc-id" {
        return Err(crate::invalid_id("elevated-helper arguments"));
    }
    let id = args[2]
        .to_str()
        .filter(|id| id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or_else(|| crate::invalid_id("ipc-id"))?;
    #[cfg(windows)]
    {
        windows::run_helper(id)?;
        Ok(true)
    }
    #[cfg(not(windows))]
    {
        let _ = id;
        crate::unsupported()
    }
}

pub fn validate_elevated_ipc(directory: &ElevatedIpcDir) -> DomainResult<()> {
    #[cfg(windows)]
    {
        windows::PinnedDirectory::open(directory.path(), false)?.validate_files()
    }
    #[cfg(not(windows))]
    {
        let _ = directory;
        crate::unsupported()
    }
}

pub fn prepare_elevated_ipc(directory: &ElevatedIpcDir) -> DomainResult<()> {
    #[cfg(windows)]
    {
        windows::PinnedDirectory::open(directory.path(), true)?.secure()
    }
    #[cfg(not(windows))]
    {
        let _ = directory;
        crate::unsupported()
    }
}

pub fn ensure_non_elevated_main() -> DomainResult<()> {
    #[cfg(windows)]
    {
        if windows::is_process_elevated()? {
            return Err(DomainError::new(ErrorKind::PermissionDenied));
        }
    }
    Ok(())
}
