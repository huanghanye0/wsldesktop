use serde::{Deserialize, Serialize};

use crate::error::DomainError;
use crate::migration::MigrationId;

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct TaskId(u64);

impl TaskId {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }
    pub const fn value(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskKind {
    WslInstall,
    WslImport,
    WslExport,
    WslClone,
    DistroMigration,
    DiskCompaction,
    WslStart,
    WslStop,
    WslShutdown,
    WslUnregister,
    ConfigWrite,
    ConfigRead,
    WslcPull,
    WslcPush,
    WslcSave,
    WslcLoad,
    WslcRun,
    WslcStart,
    WslcStop,
    WslcRestart,
    WslcSessionStart,
    WslcPrune,
    WslcSessionTerminate,
    WslcResourceRemove,
    WslcResourceCreate,
    WslcRegistryLogin,
    WslcRegistryLogout,
    EnableWslFeatures,
    WslUpdate,
    OptimizeVhdCompact,
    WorkloadAutoStart,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskTarget {
    Host,
    WslDistro(String),
    WslcSession(String),
    WslcResource { session: String, id: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CancellationKind {
    Cancellable,
    NonInterruptible,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskState {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    Interrupted,
    RecoveryRequired,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskProgress {
    Indeterminate,
    Determinate {
        completed: u64,
        total: u64,
    },
    ByteStream {
        transferred_bytes: u64,
        total_bytes: Option<u64>,
    },
    Layered {
        layers: Vec<LayerProgress>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskOutcome {
    WorkloadAutoStart {
        succeeded: u64,
        failed: u64,
        skipped: u64,
    },
    DistroMigration {
        name: String,
        location: std::path::PathBuf,
        retained_source: bool,
        retained_backups: Vec<std::path::PathBuf>,
    },
    Install {
        name: String,
        location: std::path::PathBuf,
    },
    Export {
        archive: std::path::PathBuf,
    },
    Clone {
        name: String,
        location: std::path::PathBuf,
    },
    DiskCompaction {
        before_bytes: u64,
        after_bytes: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LayerState {
    Pending,
    Downloading,
    Uploading,
    Verifying,
    Extracting,
    Complete,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct LayerProgress {
    pub id: String,
    pub state: LayerState,
    pub completed_bytes: u64,
    pub total_bytes: Option<u64>,
}

impl LayerProgress {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            state: LayerState::Pending,
            completed_bytes: 0,
            total_bytes: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct TaskRecord {
    pub id: TaskId,
    pub kind: TaskKind,
    pub target: TaskTarget,
    pub state: TaskState,
    pub progress: TaskProgress,
    pub cancellation: CancellationKind,
    pub parent_id: Option<TaskId>,
    #[serde(default)]
    pub migration_id: Option<MigrationId>,
    pub created_at: u64,
    pub started_at: Option<u64>,
    pub finished_at: Option<u64>,
    pub error: Option<DomainError>,
    #[serde(default)]
    pub outcome: Option<TaskOutcome>,
}

impl TaskRecord {
    pub fn new(id: TaskId, kind: TaskKind, target: TaskTarget) -> Self {
        Self {
            id,
            kind,
            target,
            state: TaskState::Queued,
            progress: TaskProgress::Indeterminate,
            cancellation: CancellationKind::Cancellable,
            parent_id: None,
            migration_id: None,
            created_at: 0,
            started_at: None,
            finished_at: None,
            error: None,
            outcome: None,
        }
    }
}

pub const TASK_HISTORY_LIMIT: usize = 50;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "TaskHistoryInput")]
pub struct TaskHistory {
    records: Vec<TaskRecord>,
    active_records: Vec<TaskRecord>,
}

#[derive(Deserialize)]
struct TaskHistoryInput {
    records: Vec<TaskRecord>,
    #[serde(default)]
    active_records: Vec<TaskRecord>,
}

impl From<TaskHistoryInput> for TaskHistory {
    fn from(input: TaskHistoryInput) -> Self {
        Self::new(input.records).with_active_records(input.active_records)
    }
}

impl TaskHistory {
    pub fn new(mut records: Vec<TaskRecord>) -> Self {
        records.truncate(TASK_HISTORY_LIMIT);
        Self {
            records,
            active_records: Vec::new(),
        }
    }

    pub fn with_active_records(mut self, records: Vec<TaskRecord>) -> Self {
        self.active_records = records;
        self
    }

    pub fn active_records(&self) -> &[TaskRecord] {
        &self.active_records
    }

    pub fn records(&self) -> &[TaskRecord] {
        &self.records
    }
}
