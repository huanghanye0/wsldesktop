//! WSL snapshot and action DTOs.

use nsh_core::prelude::JsObject;
use serde::{Deserialize, Serialize};

/// Discovered WSL distribution metadata.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct WslDistro {
    /// Distribution name.
    pub name: String,
    /// Lifecycle state (`"Running"`, `"Stopped"`, `"Installing"`, etc.).
    pub state: String,
    /// WSL architecture version (1 or 2).
    pub version: u32,
    /// Whether this is the default distribution.
    pub is_default: bool,
    /// Registry subkey GUID under `HKCU\...\Lxss`.
    pub registry_id: Option<String>,
    /// Installation base folder path.
    pub base_path: Option<String>,
    /// Virtual disk file path (`.vhdx` / `.vhd`).
    pub disk_path: Option<String>,
    /// Default Linux user ID.
    pub default_uid: Option<u32>,
    /// Registry flags value.
    pub flags: Option<u32>,
    /// Flavor string from registry.
    pub flavor: Option<String>,
    /// OS version string from registry.
    pub os_version: Option<String>,
    /// Physical bytes allocated on the host disk.
    pub allocated_bytes: Option<u64>,
    /// Virtual logical bytes reported inside the disk image.
    pub logical_bytes: Option<u64>,
    /// Maximum virtual disk capacity in bytes.
    pub capacity_bytes: Option<u64>,
    /// Whether the disk file carries the NTFS sparse attribute.
    pub is_sparse: bool,
    /// Whether the disk is fixed-size rather than dynamic.
    pub is_fixed: bool,
    /// Whether the distro is managed by an external tool (Docker/Rancher/Podman).
    pub is_managed: bool,
    /// Whether the registry entry points to missing files on disk.
    pub is_orphaned: bool,
    /// Whether WSLDesktop currently holds a keepalive handle for this distro.
    pub keepalive_active: bool,
}

/// Snapshot of the WSL host environment.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct WslSnapshot {
    /// Environment state: `"ready"`, `"notInstalled"`, `"serviceUnavailable"`, or `"error"`.
    pub status: String,
    /// WSL package version string if available.
    pub wsl_version: Option<String>,
    /// Linux kernel version string if available.
    pub kernel_version: Option<String>,
    /// WSLg version string if available.
    pub wslg_version: Option<String>,
    /// Windows build string reported by `wsl --version`.
    pub windows_version: Option<String>,
    /// Default WSL version (1 or 2).
    pub default_version: Option<u32>,
    /// Default distribution name.
    pub default_distro: Option<String>,
    /// Installed distributions ordered with default first and managed/orphaned last.
    pub distros: Vec<WslDistro>,
    /// Incomplete migration journals available for resume or rollback.
    pub migrations: Vec<MigrationRecord>,
    /// Diagnostic message when degraded or unavailable.
    pub diagnostic: Option<String>,
    /// Unix timestamp in milliseconds when refreshed.
    pub updated_at: u64,
}

/// Online catalog entry from Microsoft WSL `DistributionInfo.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct OnlineDistro {
    /// Internal distribution identifier/name.
    pub name: String,
    /// Display-friendly name.
    pub friendly_name: String,
    /// Package delivery format: `"modern"` (`.wsl`) or `"legacy"` (Appx).
    pub package_kind: String,
    /// Download URL (HTTPS allowlisted).
    pub url: Option<String>,
    /// Expected SHA-256 hex digest when provided.
    pub sha256: Option<String>,
    /// Legacy Appx package family name.
    pub package_family_name: Option<String>,
    /// Whether this entry is the default variant for its distro.
    pub is_default: bool,
}

/// Persisted WSL migration transaction journal.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct MigrationRecord {
    /// Unique migration transaction ID.
    pub id: String,
    /// Source distribution name.
    pub source_name: String,
    /// Target distribution name.
    pub target_name: String,
    /// Target directory path.
    pub target_location: String,
    /// Original directory of the source distribution before migration.
    #[serde(default)]
    pub source_location: Option<String>,
    /// Optional staging tar archive path.
    pub staging_archive: Option<String>,
    /// Source registry ID before unregistering.
    pub registry_id: Option<String>,
    /// Preserved default Linux UID.
    pub default_uid: Option<u32>,
    /// Preserved registry flags.
    pub flags: Option<u32>,
    /// WSL version of the migrated distribution.
    #[serde(default)]
    pub version: Option<u32>,
    /// Current migration phase.
    pub phase: String,
    /// Error message if interrupted or failed.
    pub error: Option<String>,
    /// Unix timestamp in milliseconds when created.
    pub created_at: u64,
    /// Unix timestamp in milliseconds when last updated.
    pub updated_at: u64,
}

/// Space estimate for moving/migrating a WSL distribution.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct MoveSpacePlan {
    /// Chosen strategy: `"native"` or `"exportImport"`.
    pub strategy: String,
    /// Bytes required in the target directory.
    pub target_needed_bytes: u64,
    /// Bytes required in the staging directory (0 when using the target directory).
    pub staging_needed_bytes: u64,
    /// Free bytes in the target filesystem, when known.
    pub free_bytes: Option<u64>,
    /// Whether the estimated free space satisfies the operation.
    pub sufficient: bool,
}

/// Request payload for `Backend.wslAction(request)`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct WslActionRequest {
    /// Action kind: `"start"`, `"stop"`, `"restart"`, `"shutdown"`, `"setDefault"`, `"unregister"`, `"export"`, `"import"`, `"installOnline"`, `"clone"`, `"move"`, `"resumeMigration"`, `"rollbackMigration"`, `"cleanupMigration"`, `"compact"`, `"setSparse"`, `"enableFeatures"`, or `"updateWsl"`.
    pub kind: String,
    /// Target distro name (or migration ID for migration recovery actions).
    pub name: Option<String>,
    /// Secondary name (e.g., clone destination name).
    pub target_name: Option<String>,
    /// Destination directory or output archive path.
    pub location: Option<String>,
    /// Optional staging directory for export/import migration.
    pub staging_dir: Option<String>,
    /// Source archive/VHDX path for import.
    pub source_path: Option<String>,
    /// Export format: `"vhd"`, `"tar"`, or `"tarGz"`.
    pub format: Option<String>,
    /// WSL version (1 or 2) for install/import.
    pub version: Option<u32>,
    /// Maximum VHD size in GiB for install/import.
    pub vhd_size_gib: Option<u64>,
    /// Register an existing `.vhdx` in place without copying.
    pub in_place: Option<bool>,
    /// Target sparse flag for `setSparse`.
    pub sparse: Option<bool>,
    /// Download URL for `installOnline`.
    pub url: Option<String>,
    /// Expected SHA-256 digest for `installOnline`.
    pub sha256: Option<String>,
    /// Online package kind (`"modern"` or `"legacy"`).
    pub package_kind: Option<String>,
    /// Package family name for legacy Appx install.
    pub package_family_name: Option<String>,
}
