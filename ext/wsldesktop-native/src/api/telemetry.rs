//! Telemetry sampling request and snapshot DTOs.

use nsh_core::prelude::JsObject;
use serde::{Deserialize, Serialize};

/// Request specifying which drives/paths to sample in telemetry.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct TelemetryRequest {
    /// Drive roots to inspect (e.g. `["C:\\", "D:\\"]`).
    pub drives: Vec<String>,
    /// Optional WSL storage directories or disk files.
    pub wsl_paths: Vec<String>,
    /// Optional WSLC storage directories or disk files.
    pub wslc_paths: Vec<String>,
}

/// Free/total space snapshot for a single drive.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct DriveSpace {
    /// Drive root string (e.g. `"C:\\"`).
    pub drive: String,
    /// Free bytes available to caller.
    pub free_bytes: u64,
    /// Total capacity bytes.
    pub total_bytes: u64,
}

/// Pure Win32 telemetry snapshot (never wakes WSL or WSLC).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct TelemetrySnapshot {
    /// Host CPU usage percentage (null on first sample).
    pub host_cpu_percent: Option<f64>,
    /// Host total physical memory bytes.
    pub memory_total_bytes: u64,
    /// Host used physical memory bytes.
    pub memory_used_bytes: u64,
    /// Estimated WSL CPU percentage (null on first sample).
    pub wsl_cpu_percent: Option<f64>,
    /// Total WSL process working set memory bytes.
    pub wsl_memory_bytes: u64,
    /// Estimated WSLC CPU percentage (null on first sample).
    pub wslc_cpu_percent: Option<f64>,
    /// Total WSLC process working set memory bytes.
    pub wslc_memory_bytes: u64,
    /// Physical bytes occupied by WSL virtual disks.
    pub wsl_storage_bytes: u64,
    /// Physical bytes occupied by WSLC storage disks.
    pub wslc_storage_bytes: u64,
    /// Drive free/total statistics.
    pub drives: Vec<DriveSpace>,
    /// Non-fatal warnings for inaccessible drives or paths.
    pub warnings: Vec<String>,
    /// Unix timestamp in milliseconds when sampled.
    pub sampled_at: u64,
}
