//! Task, progress, command log, and diagnostics export DTOs.

use nsh_core::prelude::JsObject;
use serde::{Deserialize, Serialize};

/// Layer transfer progress for image pull/push.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct LayerProgress {
    /// Layer digest prefix.
    pub id: String,
    /// Normalized phase: `"pending"`, `"downloading"`, `"uploading"`, `"verifying"`, `"extracting"`, or `"complete"`.
    pub status: String,
    /// Human-readable status text.
    pub detail: String,
}

/// Progress snapshot for a running task.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct TaskProgress {
    /// Progress kind: `"indeterminate"`, `"steps"`, `"bytes"`, or `"layers"`.
    pub kind: String,
    /// Completed step count.
    pub completed: Option<u64>,
    /// Total step count.
    pub total: Option<u64>,
    /// Transferred bytes.
    pub transferred_bytes: Option<u64>,
    /// Total expected bytes.
    pub total_bytes: Option<u64>,
    /// Per-layer progress items for image transfers.
    pub layers: Vec<LayerProgress>,
}

/// Task record exposed to the UI queue and history views.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct TaskRecord {
    /// Monotonic numeric task ID.
    pub id: u64,
    /// Task operation kind string.
    pub kind: String,
    /// Human-readable target identifier.
    pub target: String,
    /// Task state: `"queued"`, `"running"`, `"cancelling"`, `"succeeded"`, `"failed"`, or `"cancelled"`.
    pub state: String,
    /// Progress information.
    pub progress: TaskProgress,
    /// Cancellation policy: `"cancellable"` or `"nonInterruptible"`.
    pub cancellation: String,
    /// Optional parent task ID (e.g. workload auto-start batch).
    pub parent_id: Option<u64>,
    /// Created unix timestamp in milliseconds.
    pub created_at: u64,
    /// Started unix timestamp in milliseconds.
    pub started_at: Option<u64>,
    /// Finished unix timestamp in milliseconds.
    pub finished_at: Option<u64>,
    /// Error code and message on failure.
    pub error: Option<String>,
    /// Concise completion summary.
    pub outcome: Option<String>,
}

/// Lightweight command log entry sent to the UI; captured output is fetched on demand.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct CommandLogSummary {
    /// Monotonic log entry ID.
    pub id: u64,
    /// Engine name: `"wsl"`, `"wslc"`, `"elevated"`, or `"system"`.
    pub engine: String,
    /// Origin: `"user"` or `"probe"`.
    pub origin: String,
    /// Whether the command exited non-zero or errored.
    pub failed: bool,
    /// Executable path or name.
    pub program: String,
    /// Redacted argument list.
    pub args: Vec<String>,
    /// Process exit code when available.
    pub exit_code: Option<i32>,
    /// Elapsed wall duration in milliseconds.
    pub duration_ms: u64,
    /// Number of bytes written to stdin (contents never logged).
    pub stdin_bytes: u64,
    /// Short single-line summary.
    pub summary: String,
    /// Optional associated task ID.
    pub task_id: Option<u64>,
    /// Unix timestamp in milliseconds when executed.
    pub timestamp: u64,
}

/// Redacted, truncated stdout/stderr for one command log entry.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct CommandLogOutput {
    /// Redacted, truncated standard output.
    pub stdout: String,
    /// Redacted, truncated standard error.
    pub stderr: String,
}

/// Redacted CLI command execution log entry with its full captured output.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandLogEntry {
    /// Monotonic log entry ID.
    pub id: u64,
    /// Engine name: `"wsl"`, `"wslc"`, `"elevated"`, or `"system"`.
    pub engine: String,
    /// Origin: `"user"` or `"probe"`.
    pub origin: String,
    /// Whether the command exited non-zero or errored.
    pub failed: bool,
    /// Executable path or name.
    pub program: String,
    /// Redacted argument list.
    pub args: Vec<String>,
    /// Process exit code when available.
    pub exit_code: Option<i32>,
    /// Elapsed wall duration in milliseconds.
    pub duration_ms: u64,
    /// Redacted, truncated standard output.
    pub stdout: String,
    /// Redacted, truncated standard error.
    pub stderr: String,
    /// Number of bytes written to stdin (contents never logged).
    pub stdin_bytes: u64,
    /// Short single-line summary.
    pub summary: String,
    /// Optional associated task ID.
    pub task_id: Option<u64>,
    /// Unix timestamp in milliseconds when executed.
    pub timestamp: u64,
}

impl CommandLogEntry {
    /// Builds the lightweight UI summary without captured output.
    pub fn summary(&self) -> CommandLogSummary {
        CommandLogSummary {
            id: self.id,
            engine: self.engine.clone(),
            origin: self.origin.clone(),
            failed: self.failed,
            program: self.program.clone(),
            args: self.args.clone(),
            exit_code: self.exit_code,
            duration_ms: self.duration_ms,
            stdin_bytes: self.stdin_bytes,
            summary: self.summary.clone(),
            task_id: self.task_id,
            timestamp: self.timestamp,
        }
    }
}

/// Summary returned after exporting a diagnostics ZIP archive.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct ExportSummary {
    /// Output ZIP path.
    pub path: String,
    /// Output ZIP size in bytes.
    pub bytes: u64,
    /// Number of files bundled into the archive.
    pub entries: u32,
    /// Whether anonymization was applied.
    pub anonymized: bool,
}
