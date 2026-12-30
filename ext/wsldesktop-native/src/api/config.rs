//! Configuration snapshot, field metadata, approvals, and backup DTOs.

use nsh_core::prelude::JsObject;
use serde::{Deserialize, Serialize};

use super::common::KeyValueEntry;

/// Request identifying a guest `/etc/wsl.conf` file inside a WSL distro.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct GuestConfigRequest {
    /// Distribution name.
    pub name: String,
    /// Expected registry ID for identity verification.
    pub registry_id: Option<String>,
    /// Expected base path for identity verification.
    pub base_path: Option<String>,
    /// Expected WSL version (1 or 2).
    pub version: Option<u32>,
    /// Expected SHA-256 fingerprint when saving/restoring.
    pub expected_fingerprint: Option<String>,
    /// Explicit approval to edit a managed distribution's config.
    pub unlock_managed: Option<bool>,
}

/// Explicit safety approvals for configuration saves.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct ConfigApprovals {
    /// Approved unverified default Linux username.
    pub approve_unverified_user: Option<String>,
    /// Approved saving unknown keys.
    pub approve_unknown_keys: Option<bool>,
    /// Approved toggling `sparseVhd`.
    pub approve_sparse_change: Option<bool>,
    /// Approved changing WSLC `credentialStore`.
    pub approve_credential_store_change: Option<bool>,
    /// Approved changing WSLC `storagePath`.
    pub approve_storage_path_change: Option<bool>,
}

/// Configuration field metadata for form rendering.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct ConfigFieldMeta {
    /// Full key path (e.g. `"wsl2.memory"`).
    pub key: String,
    /// Section/group name.
    pub group: String,
    /// Value kind (`"boolean"`, `"choice"`, `"text"`, `"size"`, `"positiveCount"`, `"nonNegativeNumber"`, `"signedTimeout"`, `"windowsPath"`, `"ipv4"`, `"ports"`).
    pub kind: String,
    /// Allowed choices when `kind == "choice"`.
    pub choices: Vec<String>,
    /// Default value display string.
    pub default_value: Option<String>,
    /// Whether this is an advanced setting.
    pub advanced: bool,
    /// Whether this is an experimental setting.
    pub experimental: bool,
    /// Whether this setting applies only to WSL2.
    pub wsl2_only: bool,
    /// Minimum WSL version string when restricted.
    pub min_wsl: Option<String>,
    /// Minimum Windows build when restricted.
    pub min_windows: Option<u32>,
}

/// Syntax or validation error in configuration source text.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct ConfigDiagnostic {
    /// 1-indexed line number.
    pub line: u32,
    /// 1-indexed column number.
    pub column: u32,
    /// Error or warning message.
    pub message: String,
    /// Severity: `"error"` or `"warning"`.
    pub severity: String,
}

/// Loaded configuration file snapshot.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct ConfigSnapshot {
    /// Config kind: `"wslconfig"`, `"wslConf"`, or `"wslcSettings"`.
    pub kind: String,
    /// File or distro path label.
    pub path: String,
    /// Whether the underlying file currently exists.
    pub exists: bool,
    /// Raw UTF-8 text content.
    pub source: String,
    /// SHA-256 hex fingerprint of the loaded bytes.
    pub fingerprint: String,
    /// Detected encoding (`"utf-8"`, `"utf-8-bom"`, or `"utf-16le-bom"`).
    pub encoding: String,
    /// Detected line ending (`"crlf"` or `"lf"`).
    pub line_ending: String,
    /// Parsed key/value pairs currently present in the file.
    pub values: Vec<KeyValueEntry>,
    /// Unknown keys/paths detected in the file.
    pub unknown_keys: Vec<String>,
    /// Syntax or validation diagnostics.
    pub diagnostics: Vec<ConfigDiagnostic>,
    /// Field metadata schema for Form mode.
    pub fields: Vec<ConfigFieldMeta>,
    /// Whether the target is read-only (e.g. managed distro before unlock).
    pub read_only: bool,
    /// Restart scope required after saving: `"none"`, `"wslShutdown"`, `"distroStop"`, or `"wslcSession"`.
    pub restart_scope: String,
}

/// Backup metadata entry for configuration rollback.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct ConfigBackup {
    /// Backup identifier filename.
    pub id: String,
    /// Unix timestamp in milliseconds when saved.
    pub created_at: u64,
    /// Backup size in bytes.
    pub bytes: u64,
    /// SHA-256 hex fingerprint of the backup content.
    pub fingerprint: String,
}
