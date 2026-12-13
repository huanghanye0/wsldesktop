use super::AppSettingsStore;
use gpui_kit::Context;
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    settings::{AppSettings, WslcContainerRef},
    telemetry::AppAutostartStatus,
};

#[derive(Clone, Debug)]
pub enum WorkloadAutostartChange {
    WslDistro(String, bool),
    WslcDefaultSession(bool),
    WslcContainer(WslcContainerRef, bool),
    DelaySecs(u64),
}

impl WorkloadAutostartChange {
    fn is_enabling(&self) -> bool {
        matches!(
            self,
            Self::WslDistro(_, true)
                | Self::WslcDefaultSession(true)
                | Self::WslcContainer(_, true)
        )
    }

    fn apply(self, settings: &mut AppSettings) {
        match self {
            Self::WslDistro(name, true) => {
                if !settings
                    .autostart_wsl_distros
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(&name))
                {
                    settings.autostart_wsl_distros.push(name);
                }
            }
            Self::WslDistro(name, false) => {
                settings
                    .autostart_wsl_distros
                    .retain(|existing| !existing.eq_ignore_ascii_case(&name));
            }
            Self::WslcDefaultSession(enabled) => settings.autostart_wslc_default_session = enabled,
            Self::WslcContainer(container, true) => {
                if !settings.autostart_wslc_containers.contains(&container) {
                    settings.autostart_wslc_containers.push(container);
                }
            }
            Self::WslcContainer(container, false) => {
                settings
                    .autostart_wslc_containers
                    .retain(|existing| existing != &container);
            }
            Self::DelaySecs(seconds) => settings.autostart_delay_secs = seconds,
        }
    }
}

impl AppSettingsStore {
    pub fn request_workload_autostart(
        &mut self,
        change: WorkloadAutostartChange,
        enable_app: bool,
        cx: &mut Context<Self>,
    ) -> DomainResult<()> {
        if self.is_autostart_pending() && !matches!(change, WorkloadAutostartChange::DelaySecs(_)) {
            return Ok(());
        }
        if change.is_enabling() && self.autostart() != AppAutostartStatus::Enabled {
            if !enable_app {
                return Err(DomainError::new(ErrorKind::ConfirmationRequired));
            }
            self.pending_workload_change = Some(change);
            self.request_autostart(Some(true), cx);
        } else {
            self.apply_workload_autostart(change, cx);
        }
        Ok(())
    }

    pub(super) fn apply_workload_autostart(
        &mut self,
        change: WorkloadAutostartChange,
        cx: &mut Context<Self>,
    ) {
        self.update_preferences(|settings| change.apply(settings), cx);
    }
}
