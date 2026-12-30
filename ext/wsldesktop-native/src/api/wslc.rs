//! WSLC session, resource, and action DTOs.

use nsh_core::prelude::JsObject;
use serde::{Deserialize, Serialize};

use super::common::KeyValueEntry;

/// WSLC session metadata from `wslc system info`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct WslcSession {
    /// Numeric session ID.
    pub id: u64,
    /// Session name (e.g. `"wslc-cli-user"`).
    pub name: String,
    /// Creator process ID.
    pub creator_pid: u32,
    /// Whether the current user token can access this session.
    pub is_accessible: bool,
    /// Whether this matches the default CLI session name for the current user.
    pub is_default: bool,
}

/// Snapshot of the WSLC environment.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct WslcSnapshot {
    /// Environment state: `"ready"`, `"standby"`, `"notInstalled"`, `"unsupportedVersion"`, `"disabled"`, `"serviceUnavailable"`, `"permissionDenied"`, or `"error"`.
    pub status: String,
    /// WSLC client version string.
    pub client_version: Option<String>,
    /// Session manager server version string.
    pub server_version: Option<String>,
    /// Path to `settings.yaml`.
    pub settings_file: Option<String>,
    /// Discovered active sessions.
    pub sessions: Vec<WslcSession>,
    /// Diagnostic message if degraded or unavailable.
    pub diagnostic: Option<String>,
    /// Unix timestamp in milliseconds when refreshed.
    pub updated_at: u64,
}

/// Unified WSLC resource item (container, image, volume, or network).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct WslcResource {
    /// Resource kind: `"container"`, `"image"`, `"volume"`, or `"network"`.
    pub kind: String,
    /// Session owning this resource.
    pub session: String,
    /// Unique identifier.
    pub id: String,
    /// Display name or repository:tag.
    pub name: String,
    /// Resource state (e.g. `"running"`, `"exited"`, `"created"`).
    pub state: Option<String>,
    /// Associated image reference (for containers).
    pub image: Option<String>,
    /// Formatted ports string (for containers).
    pub ports: Option<String>,
    /// Driver name (for volumes/networks).
    pub driver: Option<String>,
    /// Subnet CIDR (for networks).
    pub subnet: Option<String>,
    /// Resource size in bytes when reported.
    pub size_bytes: Option<u64>,
    /// Creation timestamp string or ISO date.
    pub created: Option<String>,
}

/// Live container statistics from `wslc stats`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct WslcStats {
    /// Container ID.
    pub id: String,
    /// Container name.
    pub name: String,
    /// CPU utilization percentage string (e.g. `"1.25%"`).
    pub cpu_percent: String,
    /// Memory usage string (e.g. `"42MiB / 2GiB"`).
    pub mem_usage: String,
    /// Memory utilization percentage string.
    pub mem_percent: String,
    /// Network I/O summary string.
    pub net_io: String,
    /// Block I/O summary string.
    pub block_io: String,
    /// Number of active PIDs.
    pub pids: String,
}

/// Docker Hub repository search result.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct ImageSearchResult {
    /// Repository name (e.g. `"library/nginx"`).
    pub repo_name: String,
    /// Short description.
    pub description: String,
    /// Star count.
    pub star_count: u64,
    /// Whether this is an official image.
    pub is_official: bool,
}

/// Registry credential metadata (passwords are never read or returned).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct RegistryCredential {
    /// Registry server hostname.
    pub server: String,
    /// Stored username.
    pub username: String,
    /// Optional human-readable display name.
    pub display_name: Option<String>,
    /// Backing store: `"file"` or `"wincred"`.
    pub store: String,
}

/// Port mapping for running a container.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct PortMapping {
    /// Optional host bind IP.
    pub host_ip: Option<String>,
    /// Host port number.
    pub host_port: String,
    /// Container port number.
    pub container_port: String,
    /// Protocol: `"tcp"` or `"udp"`.
    pub protocol: String,
}

/// Mount specification for running a container.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct MountSpec {
    /// Mount type: `"bind"` or `"volume"`.
    pub mount_type: String,
    /// Host folder path or named volume.
    pub source: String,
    /// Target path inside container.
    pub target: String,
    /// Read-only mount flag.
    pub readonly: bool,
}
/// Options for `wslc run`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct RunContainerOptions {
    /// Image reference to run.
    pub image: String,
    /// Optional container name.
    pub name: Option<String>,
    /// Run interactively (`-it`) when true, detached (`-d`) when false.
    pub interactive: bool,
    /// Restart policy: `"no"` or `"always"`.
    pub restart_policy: String,
    /// Published ports.
    pub ports: Vec<PortMapping>,
    /// Bind or volume mounts.
    pub mounts: Vec<MountSpec>,
    /// Environment variables.
    pub env: Vec<KeyValueEntry>,
    /// Container labels.
    pub labels: Vec<KeyValueEntry>,
    /// Optional entrypoint override.
    pub entrypoint: Option<String>,
    /// Optional working directory.
    pub workdir: Option<String>,
    /// Optional user specification.
    pub user: Option<String>,
    /// Optional network name.
    pub network: Option<String>,
    /// Optional CPU limit in cores.
    pub cpus: Option<String>,
    /// Optional memory limit in MiB.
    pub memory_mib: Option<u64>,
    /// Automatically remove container on exit (`--rm`).
    pub remove_on_exit: bool,
    /// Optional command arguments.
    pub command: Vec<String>,
}

/// Request payload for `Backend.wslcAction(request)`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct WslcActionRequest {
    /// Action kind: `"sessionStart"`, `"sessionStop"`, `"run"`, `"start"`, `"stop"`, `"restart"`, `"remove"`, `"pull"`, `"push"`, `"save"`, `"load"`, `"volumeCreate"`, `"networkCreate"`, `"prune"`, `"login"`, or `"logout"`.
    pub kind: String,
    /// Target session name.
    pub session: Option<String>,
    /// Resource kind (`"container"`, `"image"`, `"volume"`, `"network"`).
    pub resource_kind: Option<String>,
    /// Target resource ID or name.
    pub id: Option<String>,
    /// Force removal flag.
    pub force: Option<bool>,
    /// Container run options when `kind == "run"`.
    pub run_options: Option<RunContainerOptions>,
    /// Image reference(s) for pull/push/save.
    pub images: Option<Vec<String>>,
    /// File path for save/load.
    pub path: Option<String>,
    /// Volume driver (`"guest"` or `"vhd"`).
    pub volume_driver: Option<String>,
    /// Volume size in GiB for VHD volumes.
    pub volume_size_gib: Option<u64>,
    /// Volume fixed allocation flag.
    pub volume_fixed: Option<bool>,
    /// Network subnet CIDR.
    pub subnet: Option<String>,
    /// Network gateway IP.
    pub gateway: Option<String>,
    /// Enable IPv6 on created network.
    pub ipv6: Option<bool>,
    /// Mark network as internal.
    pub internal: Option<bool>,
    /// Registry server hostname for login/logout.
    pub server: Option<String>,
    /// Registry username for login.
    pub username: Option<String>,
    /// Registry password/PAT passed via stdin and never logged.
    pub password: Option<String>,
}
