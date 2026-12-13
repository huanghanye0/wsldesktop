use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{DomainError, DomainResult, ErrorKind};

pub const SINGLE_INSTANCE_NAMESPACE: &str = "WSLDesktop.SingleInstance.v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum InstanceOperation {
    ShutdownRunning,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShutdownRequest {
    schema_version: u32,
    operation: InstanceOperation,
}
impl Default for ShutdownRequest {
    fn default() -> Self {
        Self {
            schema_version: 1,
            operation: InstanceOperation::ShutdownRunning,
        }
    }
}
impl ShutdownRequest {
    pub fn validate(&self) -> DomainResult<()> {
        if self.schema_version != 1 {
            return Err(DomainError::new(ErrorKind::UnsupportedSchema {
                found: self.schema_version.into(),
                supported: 1,
            }));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShutdownOutcome {
    NotRunning,
    Completed,
    NonInterruptible,
    DirtyDraft,
    ActiveTasks,
    Failed,
}
impl ShutdownOutcome {
    pub fn exit_code(self) -> i32 {
        match self {
            Self::NotRunning | Self::Completed => 0,
            Self::NonInterruptible => 2,
            Self::DirtyDraft => 3,
            Self::ActiveTasks => 4,
            Self::Failed => 1,
        }
    }
    pub fn wire_code(self) -> u8 {
        match self {
            Self::NotRunning | Self::Completed => 16,
            Self::NonInterruptible => 17,
            Self::DirtyDraft => 18,
            Self::ActiveTasks => 19,
            Self::Failed => 20,
        }
    }
    pub fn from_wire(value: u8) -> DomainResult<Self> {
        match value {
            16 => Ok(Self::Completed),
            17 => Ok(Self::NonInterruptible),
            18 => Ok(Self::DirtyDraft),
            19 => Ok(Self::ActiveTasks),
            20 => Ok(Self::Failed),
            _ => Err(DomainError::new(ErrorKind::SerializationFailed)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActivationRequest {
    schema_version: u32,
    sender_exe_path: PathBuf,
    sender_data_dir: PathBuf,
}

impl ActivationRequest {
    pub fn new(executable: impl Into<PathBuf>, data_dir: impl Into<PathBuf>) -> Self {
        Self {
            schema_version: 1,
            sender_exe_path: executable.into(),
            sender_data_dir: data_dir.into(),
        }
    }
    pub fn sender_exe_path(&self) -> &Path {
        &self.sender_exe_path
    }
    pub fn sender_data_dir(&self) -> &Path {
        &self.sender_data_dir
    }
    pub fn validate(&self) -> DomainResult<()> {
        if self.schema_version != 1 {
            return Err(DomainError::new(ErrorKind::UnsupportedSchema {
                found: self.schema_version.into(),
                supported: 1,
            }));
        }
        for path in [&self.sender_exe_path, &self.sender_data_dir] {
            if !path.is_absolute() {
                return Err(DomainError::new(ErrorKind::InvalidPath {
                    path: path.clone(),
                }));
            }
        }
        Ok(())
    }
}
