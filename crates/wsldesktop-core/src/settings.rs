use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemePreference {
    #[default]
    FollowSystem,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LocalePreference {
    #[default]
    FollowSystem,
    ZhCn,
    En,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CloseAction {
    #[default]
    Ask,
    MinimizeToTray,
    Quit,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TerminalProfile {
    #[default]
    Integrated,
    WtReuse,
    WtNewWindow,
    Conhost,
    Custom {
        template: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct WslcContainerRef {
    pub session: String,
    pub id: String,
}

impl WslcContainerRef {
    pub fn new(session: impl Into<String>, id: impl Into<String>) -> Self {
        Self {
            session: session.into(),
            id: id.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct AppSettings {
    pub theme_preference: ThemePreference,
    pub locale_preference: LocalePreference,
    pub ui_font_family: Option<String>,
    pub close_action: CloseAction,
    pub autostart_start_minimized: bool,
    pub suppress_keepalive_exit_prompt: bool,
    pub default_install_location: Option<PathBuf>,
    pub default_image_registry: Option<String>,
    pub terminal_profile: TerminalProfile,
    pub autostart_delay_secs: u64,
    pub autostart_wsl_distros: Vec<String>,
    pub autostart_wslc_default_session: bool,
    pub autostart_wslc_containers: Vec<WslcContainerRef>,
    pub hide_wslc_nav: bool,
    pub dismissed_wslc_promo: bool,
    pub acknowledged_crash_logs: BTreeSet<String>,
    pub update_check_enabled: bool,
    pub include_prerelease: bool,
    pub skipped_version: Option<String>,
    pub last_update_check_at: Option<u64>,
}

impl AppSettings {
    pub fn new(local_app_data: impl AsRef<Path>, distribution_install_path: Option<&Path>) -> Self {
        Self {
            default_install_location: Some(
                distribution_install_path
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| local_app_data.as_ref().join("wsl")),
            ),
            ..Self::default()
        }
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme_preference: ThemePreference::FollowSystem,
            locale_preference: LocalePreference::FollowSystem,
            ui_font_family: None,
            close_action: CloseAction::Ask,
            autostart_start_minimized: true,
            suppress_keepalive_exit_prompt: false,
            default_install_location: None,
            default_image_registry: None,
            terminal_profile: TerminalProfile::Integrated,
            autostart_delay_secs: 5,
            autostart_wsl_distros: Vec::new(),
            autostart_wslc_default_session: false,
            autostart_wslc_containers: Vec::new(),
            hide_wslc_nav: false,
            dismissed_wslc_promo: false,
            acknowledged_crash_logs: BTreeSet::new(),
            update_check_enabled: true,
            include_prerelease: false,
            skipped_version: None,
            last_update_check_at: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct WindowState {
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            x: None,
            y: None,
            width: 1280,
            height: 800,
            maximized: false,
        }
    }
}
