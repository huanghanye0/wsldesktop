use crate::{navigation::NavigationSnapshot, refresh::RefreshEpoch};
use wsldesktop_core::resource_lock::WslcResourceKind;
use wsldesktop_core::{settings::AppSettings, task::TaskId};

#[derive(Clone)]
pub(crate) enum StoreEvent {
    PreferencesChanged(AppSettings),
    AppAutostartRequested(Option<bool>),
    LogLevelRequested(wsldesktop_core::diagnostic::LogLevel),
    BackgroundProbesChanged(bool),
    NavigationChanged(NavigationSnapshot),
    RefreshWsl(RefreshEpoch, wsldesktop_core::diagnostic::CommandOrigin),
    RefreshWslc(RefreshEpoch),
    RefreshWslcRegistries {
        epoch: RefreshEpoch,
        settings_file: Option<std::path::PathBuf>,
    },
    RefreshWslcResources {
        session: String,
        epoch: RefreshEpoch,
        kind: Option<WslcResourceKind>,
    },
    WslSnapshotChanged,
    WslcSnapshotChanged,
    WslcResourcesUpdated,
    TasksChanged,
    CancelTask(TaskId),
}
