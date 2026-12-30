//! Host application status DTO.

use nsh_core::prelude::JsObject;
use serde::{Deserialize, Serialize};

/// Host application status, startup registration, and environment metadata.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct HostStatus {
    /// Auto-start status: `"enabled"`, `"disabled"`, `"notRegistered"`, or `"unknown"`.
    pub autostart_status: String,
    /// Whether the startup command fits within Windows' 260-character limit.
    pub autostart_supported: bool,
    /// Registered Run command value if present.
    pub autostart_command: Option<String>,
    /// Current executable path.
    pub exe_path: String,
    /// Resolved persistent data directory.
    pub data_dir: String,
    /// Run mode: `"portable"`, `"custom"`, or `"standard"`.
    pub run_mode: String,
    /// Discovered crash log filenames.
    pub crash_logs: Vec<String>,
    /// Current app version.
    pub version: String,
    /// Anonymized/display host user label.
    pub user_label: String,
    /// Windows build number when available.
    pub windows_build: Option<u32>,
    /// Whether the process currently runs elevated.
    pub is_elevated: bool,
}
