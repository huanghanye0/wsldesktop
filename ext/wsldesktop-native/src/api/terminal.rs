//! Terminal target and streaming callback DTOs.

use nsh_core::prelude::JsObject;
use serde::{Deserialize, Serialize};

use super::wslc::RunContainerOptions;

/// Target descriptor for integrated or external terminal sessions.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct TerminalTarget {
    /// Target kind: `"defaultWsl"`, `"wslDistro"`, `"wslcSession"`, `"wslcContainer"`, or `"wslcRun"`.
    pub kind: String,
    /// Distro name for `"wslDistro"`.
    pub distro: Option<String>,
    /// WSLC session name for `"wslcSession"`, `"wslcContainer"`, or `"wslcRun"`.
    pub session: Option<String>,
    /// Container ID for `"wslcContainer"`.
    pub container_id: Option<String>,
    /// Interactive run options when `kind == "wslcRun"`.
    pub run_options: Option<RunContainerOptions>,
}

/// Message emitted on streaming callbacks (terminal data, logs, events).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct StreamMessage {
    /// Message kind: `"data"`, `"lines"`, `"error"`, or `"exit"`.
    pub kind: String,
    /// Text payload for `"data"` or `"error"`.
    pub data: Option<String>,
    /// Batched lines for `"lines"`.
    pub lines: Option<Vec<String>>,
    /// Exit code when `kind == "exit"`.
    pub code: Option<i32>,
}
