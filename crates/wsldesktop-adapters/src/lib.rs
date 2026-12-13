pub mod bootstrap;
pub mod command;
pub mod configuration;
pub mod diagnostic_bundle;
pub mod elevated;
pub mod host;
pub mod instance;
pub mod locale;
pub mod logging;
pub mod pty;
pub mod startup;
pub mod telemetry;
pub mod terminal;
mod tray;
pub mod update;
pub mod window;
pub mod wsl;
pub mod wsl_config;
pub mod wsl_online;
pub mod wslc;

use std::{
    fs::OpenOptions,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind, IoOperation},
    ports::CancellationToken,
};

pub(crate) fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn io_failure(operation: IoOperation, path: &Path, error: io::Error) -> DomainError {
    DomainError::new(ErrorKind::IoFailure {
        operation,
        path: path.to_owned(),
        code: error.raw_os_error(),
    })
}

pub(crate) fn read_io(path: &Path, error: io::Error) -> DomainError {
    io_failure(IoOperation::Read, path, error)
}

pub(crate) fn write_io(path: &Path, error: io::Error) -> DomainError {
    io_failure(IoOperation::Write, path, error)
}

pub(crate) fn unsupported<T>() -> DomainResult<T> {
    Err(DomainError::new(ErrorKind::UnsupportedCapability))
}

pub(crate) fn invalid_path(path: &Path) -> DomainError {
    DomainError::new(ErrorKind::InvalidPath {
        path: path.to_owned(),
    })
}

pub(crate) fn invalid_id(value: impl Into<String>) -> DomainError {
    DomainError::new(ErrorKind::InvalidIdentifier {
        value: value.into(),
    })
}

pub(crate) fn parent_path(path: &Path) -> DomainResult<&Path> {
    path.parent().ok_or_else(|| invalid_path(path))
}

pub(crate) fn check_cancelled(cancellation: &CancellationToken) -> DomainResult<()> {
    if cancellation.is_cancelled() {
        Err(DomainError::new(ErrorKind::Cancelled))
    } else {
        Ok(())
    }
}

pub(crate) fn is_not_found_domain_error(error: &DomainError) -> bool {
    matches!(
        error.kind(),
        ErrorKind::IoFailure {
            code: Some(2 | 3),
            ..
        }
    )
}

pub(crate) fn validate_host_path_or_abs(path: &Path) -> DomainResult<()> {
    #[cfg(windows)]
    {
        wsl::validate_host_path(path)
    }
    #[cfg(not(windows))]
    {
        if path.is_absolute() {
            Ok(())
        } else {
            Err(invalid_path(path))
        }
    }
}

pub(crate) fn normalize_windows_path(path: &Path) -> String {
    let replaced = path.to_string_lossy().replace('/', "\\");
    replaced
        .strip_prefix(r"\\?\")
        .unwrap_or(&replaced)
        .trim_end_matches('\\')
        .to_lowercase()
}

pub(crate) fn truncate_utf8(text: &str, limit: usize) -> &str {
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

pub(crate) fn read_bounded(
    reader: &mut impl Read,
    limit: usize,
    path: &Path,
) -> DomainResult<Vec<u8>> {
    let mut bytes = Vec::new();
    Read::take(reader, limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| io_failure(IoOperation::Read, path, error))?;
    if bytes.len() > limit {
        return Err(DomainError::new(ErrorKind::SerializationFailed));
    }
    Ok(bytes)
}

pub(crate) fn http_agent(global: Option<Duration>, io: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(true)
        .timeout_global(global)
        .timeout_connect(Some(io))
        .timeout_per_read(Some(io))
        .build()
        .into()
}

pub(crate) fn http_error(error: ureq::Error) -> DomainError {
    DomainError::new(if matches!(error, ureq::Error::Timeout(_)) {
        ErrorKind::CommandTimeout
    } else {
        ErrorKind::CommandFailed
    })
}

pub(crate) struct TemporaryPartFile {
    pub(crate) path: PathBuf,
    committed: bool,
}

impl TemporaryPartFile {
    pub(crate) fn new(
        destination: &Path,
        prefix: &str,
        include_file_name: bool,
    ) -> DomainResult<Self> {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let parent = parent_path(destination)?;
        let stem = if include_file_name {
            let name = destination
                .file_name()
                .ok_or_else(|| invalid_path(destination))?;
            format!(".{}.{prefix}", name.to_string_lossy())
        } else {
            format!(".{prefix}")
        };
        for _ in 0..32 {
            let path = parent.join(format!(
                "{stem}-{}-{}.part",
                std::process::id(),
                SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(_) => {
                    return Ok(Self {
                        path,
                        committed: false,
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(io_failure(IoOperation::Write, &path, error)),
            }
        }
        Err(DomainError::new(ErrorKind::PathNotEmpty))
    }

    pub(crate) fn commit(&mut self, destination: &Path, replace: bool) -> DomainResult<()> {
        if replace {
            validate_host_path_or_abs(destination)?;
        }
        wsl_config::move_file(&self.path, destination, replace)?;
        self.committed = true;
        Ok(())
    }
}

impl Drop for TemporaryPartFile {
    fn drop(&mut self) {
        if !self.committed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

pub(crate) struct SamplingGuard<'a>(pub(crate) &'a AtomicBool);
impl Drop for SamplingGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
