//! Settings and startup DTOs.

use nsh_core::prelude::JsObject;
use serde::{Deserialize, Serialize};

/// Information returned by `Backend.init()`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsObject)]
pub struct InitInfo {
    /// Application version string.
    pub version: String,
    /// Resolved persistent data directory.
    pub data_dir: String,
    /// Runtime storage mode: `"portable"`, `"custom"`, or `"standard"`.
    pub run_mode: String,
    /// Whether this binary runs on Windows.
    pub is_windows: bool,
    /// Non-fatal startup warnings (e.g. quarantined corrupt settings file).
    pub warnings: Vec<String>,
    /// Incomplete WSL migration journal IDs discovered on startup.
    pub pending_migrations: Vec<String>,
}

/// Terminal launch profile preferences.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct TerminalProfile {
    /// Profile kind: `"integrated"`, `"wtReuse"`, `"wtNew"`, `"conhost"`, or `"custom"`.
    pub kind: String,
    /// Custom command template when `kind == "custom"`; must contain `{command}` once.
    pub template: Option<String>,
}

impl Default for TerminalProfile {
    fn default() -> Self {
        Self {
            kind: "integrated".to_owned(),
            template: None,
        }
    }
}

/// Auto-start container specification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct AutostartContainer {
    /// WSLC session name.
    pub session: String,
    /// Container ID or name.
    pub id: String,
}

/// Persisted application settings (`settings.json`, schema version 1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsObject)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    /// Theme preference: `"system"`, `"light"`, or `"dark"`.
    pub theme_preference: String,
    /// Locale preference: `"system"`, `"zh-CN"`, or `"en"`.
    pub locale_preference: String,
    /// Optional custom UI font stack; empty/null restores `theme.json`.
    pub ui_font_family: Option<String>,
    /// Close button action: `"ask"`, `"minimizeToTray"`, or `"quit"`.
    pub close_action: String,
    /// Whether to start minimized to the tray when launched with `--autostart`.
    pub autostart_start_minimized: bool,
    /// Suppress confirmation prompt when exiting while keepalive sessions are held.
    pub suppress_keepalive_exit_prompt: bool,
    /// Optional default directory for WSL distro installation/import.
    pub default_install_location: Option<String>,
    /// Optional default container image registry mirror prefix.
    pub default_image_registry: Option<String>,
    /// Terminal launch profile.
    pub terminal_profile: TerminalProfile,
    /// Delay in seconds before launching workload auto-start tasks.
    pub autostart_delay_secs: u64,
    /// WSL distro names to start and keep alive on launch.
    pub autostart_wsl_distros: Vec<String>,
    /// Whether to start the default WSLC session on launch.
    pub autostart_wslc_default_session: bool,
    /// WSLC containers to start on launch.
    pub autostart_wslc_containers: Vec<AutostartContainer>,
    /// Hide WSLC navigation items in the sidebar.
    pub hide_wslc_nav: bool,
    /// Whether the WSLC overview promotion alert was dismissed.
    pub dismissed_wslc_promo: bool,
    /// Crash log filenames already acknowledged by the user.
    pub acknowledged_crash_logs: Vec<String>,
    /// Whether automatic update checks are enabled.
    pub update_check_enabled: bool,
    /// Whether to include prerelease updates when a beta channel is configured.
    pub include_prerelease: bool,
    /// Version tag skipped by the user.
    pub skipped_version: Option<String>,
    /// Unix timestamp in milliseconds of the last update check.
    pub last_update_check_at: Option<u64>,
    /// Whether the sidebar is collapsed.
    #[serde(default)]
    pub sidebar_collapsed: bool,
    /// Expanded sidebar width in points.
    #[serde(default = "default_sidebar_width")]
    pub sidebar_width: u32,
    /// Terminal dock height in points.
    #[serde(default = "default_terminal_dock_height")]
    pub terminal_dock_height: u32,
}

/// Default expanded sidebar width in points.
const DEFAULT_SIDEBAR_WIDTH: u32 = 248;
/// Default terminal dock height in points.
const DEFAULT_TERMINAL_DOCK_HEIGHT: u32 = 280;

fn default_sidebar_width() -> u32 {
    DEFAULT_SIDEBAR_WIDTH
}

fn default_terminal_dock_height() -> u32 {
    DEFAULT_TERMINAL_DOCK_HEIGHT
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme_preference: "system".to_owned(),
            locale_preference: "system".to_owned(),
            ui_font_family: None,
            close_action: "ask".to_owned(),
            autostart_start_minimized: false,
            suppress_keepalive_exit_prompt: false,
            default_install_location: None,
            default_image_registry: None,
            terminal_profile: TerminalProfile::default(),
            autostart_delay_secs: 5,
            autostart_wsl_distros: Vec::new(),
            autostart_wslc_default_session: false,
            autostart_wslc_containers: Vec::new(),
            hide_wslc_nav: false,
            dismissed_wslc_promo: false,
            acknowledged_crash_logs: Vec::new(),
            update_check_enabled: true,
            include_prerelease: false,
            skipped_version: None,
            last_update_check_at: None,
            sidebar_collapsed: false,
            sidebar_width: DEFAULT_SIDEBAR_WIDTH,
            terminal_dock_height: DEFAULT_TERMINAL_DOCK_HEIGHT,
        }
    }
}
