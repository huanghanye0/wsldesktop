//! Data transfer objects exported to TSX via `nsh-core`'s `#[derive(JsObject)]`.

mod common;
mod config;
mod host;
mod settings;
mod tasks;
mod telemetry;
mod terminal;
mod wsl;
mod wslc;

pub use common::KeyValueEntry;
pub use config::{
    ConfigApprovals, ConfigBackup, ConfigDiagnostic, ConfigFieldMeta, ConfigSnapshot,
    GuestConfigRequest,
};
pub use host::HostStatus;
pub use settings::{AppSettings, AutostartContainer, InitInfo, TerminalProfile};
pub use tasks::{
    CommandLogEntry, CommandLogOutput, CommandLogSummary, ExportSummary, LayerProgress,
    TaskProgress, TaskRecord,
};
pub use telemetry::{DriveSpace, TelemetryRequest, TelemetrySnapshot};
pub use terminal::{StreamMessage, TerminalTarget};
pub use wsl::{
    MigrationRecord, MoveSpacePlan, OnlineDistro, WslActionRequest, WslDistro, WslSnapshot,
};
pub use wslc::{
    ImageSearchResult, MountSpec, PortMapping, RegistryCredential, RunContainerOptions,
    WslcActionRequest, WslcResource, WslcSession, WslcSnapshot, WslcStats,
};
