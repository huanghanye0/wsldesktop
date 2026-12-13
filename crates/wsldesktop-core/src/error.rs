use std::{fmt, path::PathBuf};

use serde::{Deserialize, Serialize};

use crate::diagnostic::DiagnosticContext;
use crate::task::{TaskId, TaskKind};

pub type DomainResult<T> = Result<T, DomainError>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ErrorKind {
    WslNotInstalled,
    WslServiceUnavailable,
    WslcNotInstalled,
    WslcDisabledByPolicy,
    PermissionDenied,
    UacCancelled,
    RebootRequired,
    PathNotEmpty,
    DiskSpaceInsufficient {
        required_bytes: u64,
        available_bytes: u64,
    },
    ConfigConflict,
    DefaultUserUnverified {
        user: String,
    },
    ConfigSyntaxError {
        line: u32,
        column: u32,
    },
    StoppedStateRestoreFailed {
        distro: String,
        operation_error: Option<Box<DomainError>>,
        restore_error: Box<DomainError>,
    },
    CommandTimeout,
    CommandFailed,
    Cancelled,
    NonInterruptible,
    UnsupportedCapability,
    ConfirmationRequired,
    SparseRestoreFailed {
        distro: String,
    },
    ValidationFailed {
        field: String,
        code: ValidationCode,
    },
    ResourceLocked {
        holder_task_id: TaskId,
        holder_kind: TaskKind,
    },
    InvalidIdentifier {
        value: String,
    },
    UnsupportedSchema {
        found: u64,
        supported: u32,
    },
    SerializationFailed,
    InvalidPath {
        path: PathBuf,
    },
    AppAutostartCommandTooLong,
    IoFailure {
        operation: IoOperation,
        path: PathBuf,
        code: Option<i32>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ValidationCode {
    Required,
    InvalidValue,
    OutOfRange,
    PathOverlap,
    IncompatibleOptions,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum IoOperation {
    CreateDirectory,
    Read,
    Write,
    Flush,
    Replace,
    Quarantine,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DomainError {
    kind: ErrorKind,
    diagnostic: Option<Box<DiagnosticContext>>,
}

impl DomainError {
    pub fn new(kind: ErrorKind) -> Self {
        Self {
            kind,
            diagnostic: None,
        }
    }

    pub fn kind(&self) -> &ErrorKind {
        &self.kind
    }

    pub fn with_diagnostic(mut self, context: DiagnosticContext) -> Self {
        self.diagnostic = Some(Box::new(context));
        self
    }

    pub fn diagnostic(&self) -> Option<&DiagnosticContext> {
        self.diagnostic.as_deref()
    }

    pub(crate) fn io(
        operation: IoOperation,
        path: impl Into<PathBuf>,
        error: &std::io::Error,
    ) -> Self {
        Self::new(ErrorKind::IoFailure {
            operation,
            path: path.into(),
            code: error.raw_os_error(),
        })
    }
}

impl fmt::Display for DomainError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:?}", self.kind)
    }
}

impl std::error::Error for DomainError {}
