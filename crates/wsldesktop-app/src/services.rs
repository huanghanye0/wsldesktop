use async_channel::{Receiver, Sender};
use gpui_kit::Global;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use wsldesktop_core::{
    app_data_dir::AppDataDir,
    log_ring::CommandLogRing,
    persistence::JsonStore,
    ports::{HostIntegration, HostTelemetryPort, UpdateCheckerPort, WslGateway, WslcGateway},
    resource_lock::ResourceLockManager,
};

pub use wsldesktop_core::tray::{EffectiveLocale, TrayAction, TraySnapshot};

pub struct AppServices {
    wsl: Arc<dyn WslGateway>,
    wslc: Arc<dyn WslcGateway>,
    host: Arc<dyn HostIntegration>,
    telemetry: Arc<dyn HostTelemetryPort>,
    updates: Arc<dyn UpdateCheckerPort>,
    locks: ResourceLockManager,
    commands: Arc<Mutex<CommandLogRing>>,
    keepalive: BTreeMap<String, Box<dyn Send>>,
    persistence: JsonStore,
    portable_relaunch: Arc<Mutex<Option<PathBuf>>>,
    tray_snapshots: (Sender<TraySnapshot>, Receiver<TraySnapshot>),
    tray_actions: (Sender<TrayAction>, Receiver<TrayAction>),
}

impl Global for AppServices {}

impl AppServices {
    pub fn new(
        root: AppDataDir,
        wsl: Arc<dyn WslGateway>,
        wslc: Arc<dyn WslcGateway>,
        host: Arc<dyn HostIntegration>,
        telemetry: Arc<dyn HostTelemetryPort>,
        updates: Arc<dyn UpdateCheckerPort>,
    ) -> Self {
        Self {
            wsl,
            wslc,
            host,
            telemetry,
            updates,
            locks: ResourceLockManager::new(),
            commands: wsldesktop_adapters::command::command_log(),
            keepalive: BTreeMap::new(),
            persistence: JsonStore::new(root),
            portable_relaunch: Arc::new(Mutex::new(None)),
            tray_snapshots: async_channel::bounded(1),
            tray_actions: async_channel::bounded(16),
        }
    }

    pub fn wsl(&self) -> &Arc<dyn WslGateway> {
        &self.wsl
    }
    pub fn wslc(&self) -> &Arc<dyn WslcGateway> {
        &self.wslc
    }
    pub fn host(&self) -> &Arc<dyn HostIntegration> {
        &self.host
    }
    pub fn telemetry(&self) -> &Arc<dyn HostTelemetryPort> {
        &self.telemetry
    }
    pub fn updates(&self) -> &Arc<dyn UpdateCheckerPort> {
        &self.updates
    }
    pub fn locks(&self) -> &ResourceLockManager {
        &self.locks
    }
    pub fn command_log(&self) -> &Arc<Mutex<CommandLogRing>> {
        &self.commands
    }
    pub fn persistence(&self) -> &JsonStore {
        &self.persistence
    }
    pub fn data_dir(&self) -> &AppDataDir {
        self.persistence.root()
    }
    pub fn portable_relaunch_slot(&self) -> Arc<Mutex<Option<PathBuf>>> {
        Arc::clone(&self.portable_relaunch)
    }
    pub fn request_portable_relaunch(&self, executable: PathBuf) {
        *self
            .portable_relaunch
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(executable);
    }
    pub fn take_portable_relaunch(&self) -> Option<PathBuf> {
        self.portable_relaunch
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }
    pub fn tray_snapshots(&self) -> Receiver<TraySnapshot> {
        self.tray_snapshots.1.clone()
    }
    pub fn tray_action_sender(&self) -> Sender<TrayAction> {
        self.tray_actions.0.clone()
    }
    pub(crate) fn tray_actions(&self) -> Receiver<TrayAction> {
        self.tray_actions.1.clone()
    }

    pub(crate) fn publish_tray(&self, snapshot: TraySnapshot) {
        let _ = self.tray_snapshots.1.try_recv();
        let _ = self.tray_snapshots.0.try_send(snapshot);
    }

    pub fn register_keepalive(&mut self, distro: impl Into<String>, handle: impl Send + 'static) {
        self.keepalive.insert(distro.into(), Box::new(handle));
    }
    pub fn release_keepalive(&mut self, distro: &str) {
        self.keepalive.remove(distro);
    }
    pub(crate) fn take_keepalive(&mut self, distro: &str) -> Option<Box<dyn Send>> {
        let key = self
            .keepalive
            .keys()
            .find(|name| name.eq_ignore_ascii_case(distro))
            .cloned()?;
        self.keepalive.remove(&key)
    }
    pub(crate) fn take_all_keepalive(&mut self) -> Vec<Box<dyn Send>> {
        std::mem::take(&mut self.keepalive).into_values().collect()
    }
    pub fn release_all_keepalive(&mut self) {
        self.keepalive.clear();
    }
    pub fn keepalive_distros(&self) -> impl Iterator<Item = &str> {
        self.keepalive.keys().map(String::as_str)
    }
}
