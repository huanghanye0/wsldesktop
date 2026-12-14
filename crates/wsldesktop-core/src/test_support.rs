use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

use crate::{
    app_data_dir::ElevatedIpcDir,
    configuration::{
        ConfigBackup, ConfigFormat, ConfigSnapshot, ConfigSourceApproval, GuestConfigRequest,
        HostConfigKind, HostConfigRequest,
    },
    diagnostic::{LocalPrivacy, LogLevel},
    error::{DomainError, DomainResult, ErrorKind, IoOperation},
    ports::*,
    resource_lock::WslcResourceKind,
    settings::TerminalProfile,
    task::TaskProgress,
    telemetry::{AppAutostartRegistration, AppAutostartStatus, OverviewStatus},
    tray::{TrayAction, TrayRegistration, TraySink, TraySnapshot},
    wsl::DiskObservation,
    wsl_config::WslConfigDocument,
    wsl_install::{OnlineDistro, OnlinePackage},
    wslc::{
        ImageTransfer, TransferProgressSink, WslcStats, WslcStreamMessage, WslcStreamRequest,
        WslcStreamSink, credentials::RegistryCredential, resources::*, run::RunContainerOptions,
    },
};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

macro_rules! getters {
    ($ty:ty { $($name:ident -> $ret:ty),* $(,)? }) => {
        impl $ty {
            $(pub fn $name(&self) -> &$ret { &self.$name })*
        }
    };
}

#[derive(Debug)]
struct Script<Call, Response> {
    calls: Vec<Call>,
    response: Response,
    pending: VecDeque<DomainResult<Response>>,
}

#[derive(Debug)]
pub struct Fake<Call, Response> {
    script: Mutex<Script<Call, Response>>,
}

impl<Call, Response: Default> Default for Fake<Call, Response> {
    fn default() -> Self {
        Self::new(Response::default())
    }
}

impl<Call, Response> Fake<Call, Response> {
    pub fn new(response: Response) -> Self {
        Self {
            script: Mutex::new(Script {
                calls: Vec::new(),
                response,
                pending: VecDeque::new(),
            }),
        }
    }
    pub fn with_response(self, response: Response) -> Self {
        lock(&self.script).response = response;
        self
    }
    pub fn set_response(&self, response: Response) {
        lock(&self.script).response = response;
    }
    pub fn push_response(&self, response: DomainResult<Response>) {
        lock(&self.script).pending.push_back(response);
    }
    pub fn fail_next(&self, error: DomainError) {
        self.push_response(Err(error));
    }
}

impl<Call: Clone, Response: Clone> Fake<Call, Response> {
    pub fn calls(&self) -> Vec<Call> {
        lock(&self.script).calls.clone()
    }
    fn invoke(&self, call: Call) -> DomainResult<Response> {
        let mut script = lock(&self.script);
        script.calls.push(call);
        script
            .pending
            .pop_front()
            .unwrap_or_else(|| Ok(script.response.clone()))
    }
    fn invoke_with_cancellation(
        &self,
        call: Call,
        cancellation: &CancellationToken,
    ) -> DomainResult<Response> {
        let result = self.invoke(call);
        if cancellation.is_cancelled() {
            Err(DomainError::new(ErrorKind::Cancelled))
        } else {
            result
        }
    }
}

pub type FakeCommandRunner = Fake<CommandSpec, CommandOutput>;
pub type FakeRegistryPort = Fake<(), Vec<RegistryDistro>>;
pub type FakeDiskMetadataPort = Fake<PathBuf, DiskObservation>;
pub type FakeHostTelemetryPort = Fake<(), HostTelemetrySnapshot>;
pub type FakeWslcInspect =
    Fake<(String, WslcResourceKind, String), Vec<serde_json::Map<String, serde_json::Value>>>;

#[derive(Debug)]
pub struct FakeUpdateCheckerPort {
    checks: Fake<UpdateRequest, Option<ReleaseInfo>>,
    downloads: Fake<UpdateDownloadRequest, UpdateDownloadOutcome>,
}

impl Default for FakeUpdateCheckerPort {
    fn default() -> Self {
        Self {
            checks: Fake::default(),
            downloads: Fake::new(UpdateDownloadOutcome::InstallerLaunched),
        }
    }
}

impl std::ops::Deref for FakeUpdateCheckerPort {
    type Target = Fake<UpdateRequest, Option<ReleaseInfo>>;
    fn deref(&self) -> &Self::Target {
        &self.checks
    }
}

impl FakeUpdateCheckerPort {
    pub fn downloads(&self) -> &Fake<UpdateDownloadRequest, UpdateDownloadOutcome> {
        &self.downloads
    }
}

impl DiskMetadataPort for FakeDiskMetadataPort {
    fn inspect(&self, path: &Path) -> DiskObservation {
        self.invoke(path.to_owned())
            .unwrap_or_else(|error| DiskObservation {
                error: Some(error),
                ..Default::default()
            })
    }
}
impl CommandRunner for FakeCommandRunner {
    fn run(
        &self,
        command: &CommandSpec,
        cancellation: &CancellationToken,
    ) -> DomainResult<CommandOutput> {
        self.invoke_with_cancellation(command.clone(), cancellation)
    }
}
impl RegistryPort for FakeRegistryPort {
    fn list_wsl_distros(&self) -> DomainResult<Vec<RegistryDistro>> {
        self.invoke(())
    }
}
impl HostTelemetryPort for FakeHostTelemetryPort {
    fn sample(&self) -> DomainResult<HostTelemetrySnapshot> {
        self.invoke(())
    }
}
impl UpdateCheckerPort for FakeUpdateCheckerPort {
    fn check(&self, request: &UpdateRequest) -> DomainResult<Option<ReleaseInfo>> {
        self.checks.invoke(request.clone())
    }
    fn download_and_install(
        &self,
        request: &UpdateDownloadRequest,
        cancellation: &CancellationToken,
        progress: &dyn UpdateProgressSink,
    ) -> DomainResult<UpdateDownloadOutcome> {
        let total = match request.mode {
            UpdateInstallMode::Installer => request
                .release
                .installer_asset
                .as_ref()
                .and_then(|a| a.size),
            UpdateInstallMode::Portable => {
                request.release.portable_asset.as_ref().and_then(|a| a.size)
            }
        };
        if let Some(total) = total {
            progress.progress(total / 2, Some(total));
        }
        let outcome = self
            .downloads
            .invoke_with_cancellation(request.clone(), cancellation)?;
        if let Some(total) = total {
            progress.progress(total, Some(total));
        }
        Ok(outcome)
    }
}

#[derive(Debug, Default)]
pub struct FakeWslGateway {
    distro_config_loads: Fake<GuestConfigRequest, Option<ConfigSnapshot>>,
    distro_config_saves:
        Fake<(GuestConfigRequest, ConfigSnapshot, Vec<u8>), Option<ConfigSnapshot>>,
    available_space: Mutex<Option<u64>>,
    after_action: Mutex<Option<WslSnapshot>>,
    online: Fake<(), Vec<OnlineDistro>>,
    downloads: Fake<(OnlinePackage, PathBuf), ()>,
    discovery: Fake<(), WslSnapshot>,
    actions: Fake<WslAction, ()>,
    disk_usage: Fake<String, Option<u64>>,
}

getters!(FakeWslGateway {
    distro_config_loads -> Fake<GuestConfigRequest, Option<ConfigSnapshot>>,
    distro_config_saves -> Fake<(GuestConfigRequest, ConfigSnapshot, Vec<u8>), Option<ConfigSnapshot>>,
    online -> Fake<(), Vec<OnlineDistro>>,
    downloads -> Fake<(OnlinePackage, PathBuf), ()>,
    disk_usage -> Fake<String, Option<u64>>,
    discovery -> Fake<(), WslSnapshot>,
    actions -> Fake<WslAction, ()>,
});

impl FakeWslGateway {
    pub fn set_available_disk_space(&self, bytes: u64) {
        *lock(&self.available_space) = Some(bytes);
    }
    pub fn set_snapshot_after_action(&self, snapshot: WslSnapshot) {
        *lock(&self.after_action) = Some(snapshot);
    }
    pub fn with_snapshot(mut self, snapshot: WslSnapshot) -> Self {
        self.discovery = Fake::new(snapshot);
        self
    }
}

impl WslGateway for FakeWslGateway {
    fn load_distro_config(&self, request: &GuestConfigRequest) -> DomainResult<ConfigSnapshot> {
        let response = self.distro_config_loads.invoke(request.clone())?;
        if request.distro().state == DistroState::Stopped && !request.is_wakeup_allowed() {
            return Err(DomainError::new(ErrorKind::ConfirmationRequired));
        }
        response.map_or_else(
            || ConfigSnapshot::from_bytes(ConfigFormat::WslConf, None),
            Ok,
        )
    }
    fn save_distro_config(
        &self,
        request: &GuestConfigRequest,
        expected: &ConfigSnapshot,
        bytes: &[u8],
    ) -> DomainResult<ConfigSnapshot> {
        self.distro_config_saves
            .invoke((request.clone(), expected.clone(), bytes.to_vec()))?
            .map_or_else(
                || ConfigSnapshot::from_bytes(ConfigFormat::WslConf, Some(bytes.to_vec())),
                Ok,
            )
    }
    fn available_disk_space(&self, _: &Path) -> DomainResult<u64> {
        Ok(lock(&self.available_space).unwrap_or(u64::MAX))
    }
    fn online_distros(&self) -> DomainResult<Vec<OnlineDistro>> {
        self.online.invoke(())
    }
    fn download_package(
        &self,
        package: &OnlinePackage,
        path: &Path,
        cancellation: &CancellationToken,
        sink: &dyn WslProgressSink,
    ) -> DomainResult<()> {
        self.downloads
            .invoke_with_cancellation((package.clone(), path.to_owned()), cancellation)?;
        std::fs::write(path, b"sanitized package")
            .map_err(|error| DomainError::io(IoOperation::Write, path, &error))?;
        sink.progress(TaskProgress::ByteStream {
            transferred_bytes: 17,
            total_bytes: Some(17),
        })
    }
    fn allocated_bytes(&self, name: &str) -> DomainResult<Option<u64>> {
        self.disk_usage.invoke(name.into())
    }
    fn discover(&self) -> DomainResult<WslSnapshot> {
        self.discovery.invoke(())
    }
    fn execute(&self, action: &WslAction, cancellation: &CancellationToken) -> DomainResult<()> {
        self.actions
            .invoke_with_cancellation(action.clone(), cancellation)?;
        if let Some(snapshot) = lock(&self.after_action).take() {
            self.discovery.set_response(snapshot);
        }
        Ok(())
    }
}

#[derive(Debug, Default)]
pub struct FakeWslcGateway {
    discovery: Fake<(), WslcSnapshot>,
    diagnostic_info: Fake<(), Option<serde_json::Value>>,
    resources: Fake<String, Vec<WslcResource>>,
    actions: Fake<WslcAction, ()>,
    transfers: Fake<(String, ImageTransfer), ()>,
    runs: Fake<(String, RunContainerOptions), String>,
    inspect: FakeWslcInspect,
    stats: Fake<(String, String), Vec<WslcStats>>,
    streams: Fake<(String, WslcStreamRequest), ()>,
    log_history: Mutex<Vec<String>>,
    resource_operations: Fake<(String, ResourceOperation), ()>,
    prune_previews: Fake<(String, WslcResourceKind), Vec<WslcResource>>,
    registry_logins: Fake<(Option<String>, String, String, usize), ()>,
    registry_logouts: Fake<String, ()>,
    registry_index: Fake<Option<PathBuf>, Vec<RegistryCredential>>,
    image_searches: Fake<String, Vec<ImageSearchResult>>,
}

getters!(FakeWslcGateway {
    image_searches -> Fake<String, Vec<ImageSearchResult>>,
    diagnostic_info -> Fake<(), Option<serde_json::Value>>,
    resource_operations -> Fake<(String, ResourceOperation), ()>,
    prune_previews -> Fake<(String, WslcResourceKind), Vec<WslcResource>>,
    registry_logins -> Fake<(Option<String>, String, String, usize), ()>,
    registry_logouts -> Fake<String, ()>,
    registry_index -> Fake<Option<PathBuf>, Vec<RegistryCredential>>,
    streams -> Fake<(String, WslcStreamRequest), ()>,
    runs -> Fake<(String, RunContainerOptions), String>,
    inspect -> FakeWslcInspect,
    stats -> Fake<(String, String), Vec<WslcStats>>,
    transfers -> Fake<(String, ImageTransfer), ()>,
    discovery -> Fake<(), WslcSnapshot>,
    resources -> Fake<String, Vec<WslcResource>>,
    actions -> Fake<WslcAction, ()>,
});

impl FakeWslcGateway {
    pub fn set_log_history(&self, lines: Vec<String>) {
        *self.log_history.lock().unwrap() = lines;
    }
    pub fn with_snapshot(mut self, snapshot: WslcSnapshot) -> Self {
        self.discovery = Fake::new(snapshot);
        self
    }
    pub fn with_resources(mut self, resources: Vec<WslcResource>) -> Self {
        self.resources = Fake::new(resources);
        self
    }
}

impl WslcGateway for FakeWslcGateway {
    fn diagnostic_system_info(
        &self,
        cancellation: &CancellationToken,
    ) -> DomainResult<Option<serde_json::Value>> {
        let mut value = self
            .diagnostic_info
            .invoke_with_cancellation((), cancellation)?;
        if let Some(value) = &mut value {
            crate::diagnostic_bundle::redact_json(value);
        }
        Ok(value)
    }
    fn default_session_name(&self) -> DomainResult<String> {
        Ok("wslc-cli-<USER>".into())
    }
    fn resource_operation(
        &self,
        session: &str,
        operation: &ResourceOperation,
        cancellation: &CancellationToken,
    ) -> DomainResult<()> {
        operation.arguments()?;
        self.resource_operations
            .invoke_with_cancellation((session.into(), operation.clone()), cancellation)
    }
    fn prune_candidates(
        &self,
        session: &str,
        kind: WslcResourceKind,
    ) -> DomainResult<Vec<WslcResource>> {
        self.prune_previews.invoke((session.into(), kind))
    }
    fn search_images(&self, query: &str) -> DomainResult<Vec<ImageSearchResult>> {
        self.image_searches.invoke(query.to_owned())
    }
    fn registry_login(
        &self,
        session: Option<&str>,
        server: &str,
        username: &str,
        password: &[u8],
        cancellation: &CancellationToken,
    ) -> DomainResult<()> {
        validate_registry(server, username, password)?;
        self.registry_logins.invoke_with_cancellation(
            (
                session.map(str::to_owned),
                server.into(),
                username.into(),
                password.len(),
            ),
            cancellation,
        )
    }
    fn registry_logout(&self, server: &str, cancellation: &CancellationToken) -> DomainResult<()> {
        validate_registry_server(server)?;
        self.registry_logouts
            .invoke_with_cancellation(server.into(), cancellation)
    }
    fn registry_credentials(
        &self,
        settings_file: Option<&Path>,
    ) -> DomainResult<Vec<RegistryCredential>> {
        self.registry_index
            .invoke(settings_file.map(Path::to_owned))
    }
    fn subscribe(
        &self,
        session: &str,
        request: &WslcStreamRequest,
        cancellation: &CancellationToken,
        sink: Arc<dyn WslcStreamSink>,
    ) -> DomainResult<Box<dyn Send>> {
        self.streams
            .invoke_with_cancellation((session.to_owned(), request.clone()), cancellation)?;
        if matches!(request, WslcStreamRequest::Logs { .. }) {
            for text in self.log_history.lock().unwrap().iter() {
                sink.publish(
                    WslcStreamMessage::Line {
                        stream: CommandStream::Stdout,
                        text: text.clone(),
                    },
                    cancellation,
                )?;
            }
        }
        Ok(Box::new(sink))
    }
    fn run_container(
        &self,
        session: &str,
        options: &RunContainerOptions,
        cancellation: &CancellationToken,
    ) -> DomainResult<String> {
        options.validate()?;
        self.runs
            .invoke_with_cancellation((session.into(), options.clone()), cancellation)
    }
    fn inspect_resource(
        &self,
        session: &str,
        kind: WslcResourceKind,
        id: &str,
    ) -> DomainResult<Vec<serde_json::Map<String, serde_json::Value>>> {
        self.inspect.invoke((session.into(), kind, id.into()))
    }
    fn container_stats(&self, session: &str, id: &str) -> DomainResult<Vec<WslcStats>> {
        self.stats.invoke((session.into(), id.into()))
    }
    fn transfer_image(
        &self,
        session: &str,
        transfer: &ImageTransfer,
        cancellation: &CancellationToken,
        sink: &dyn TransferProgressSink,
    ) -> DomainResult<()> {
        self.transfers
            .invoke_with_cancellation((session.to_owned(), transfer.clone()), cancellation)?;
        sink.progress(TaskProgress::Indeterminate)
    }
    fn discover(&self) -> DomainResult<WslcSnapshot> {
        self.discovery.invoke(())
    }
    fn list_resources(&self, session: &str) -> DomainResult<Vec<WslcResource>> {
        self.resources.invoke(session.to_owned()).map(|resources| {
            resources
                .into_iter()
                .filter(|resource| resource.session == session)
                .collect()
        })
    }
    fn execute(&self, action: &WslcAction, cancellation: &CancellationToken) -> DomainResult<()> {
        self.actions
            .invoke_with_cancellation(action.clone(), cancellation)
    }
}

#[derive(Default)]
pub struct FakeTray {
    snapshots: Fake<TraySnapshot, ()>,
    sink: Mutex<Option<Arc<dyn TraySink>>>,
}

impl std::fmt::Debug for FakeTray {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FakeTray")
            .field("snapshots", &self.snapshots)
            .finish_non_exhaustive()
    }
}

impl FakeTray {
    pub fn snapshots(&self) -> &Fake<TraySnapshot, ()> {
        &self.snapshots
    }
    pub fn is_registered(&self) -> bool {
        self.sink.lock().unwrap().is_some()
    }
    pub fn action(&self, action: TrayAction) {
        if let Some(sink) = self.sink.lock().unwrap().clone() {
            sink.action(action);
        }
    }
    pub fn report_status(&self, status: DomainResult<()>) {
        if let Some(sink) = self.sink.lock().unwrap().clone() {
            sink.status_changed(status);
        }
    }
}

struct FakeTrayRegistration(Arc<FakeTray>);
impl TrayRegistration for FakeTrayRegistration {
    fn update(&self, snapshot: TraySnapshot) -> DomainResult<()> {
        self.0.snapshots.invoke(snapshot)
    }
}
impl Drop for FakeTrayRegistration {
    fn drop(&mut self) {
        self.0.sink.lock().unwrap().take();
    }
}

#[derive(Debug, Default)]
pub struct FakeHostIntegration {
    privacy: Fake<(), LocalPrivacy>,
    log_levels: Fake<LogLevel, ()>,
    log_level: Mutex<LogLevel>,
    tray: Arc<FakeTray>,
    overview: Fake<PathBuf, OverviewStatus>,
    guest_config_copies: Fake<(PathBuf, String), PathBuf>,
    guest_copy_loads: Fake<PathBuf, Option<ConfigSnapshot>>,
    host_config_edits: Fake<HostConfigKind, ()>,
    windows_builds: Fake<(), u32>,
    host_backups: Fake<HostConfigRequest, Vec<ConfigBackup>>,
    host_backup_previews: Fake<(HostConfigRequest, ConfigBackup), Option<ConfigSnapshot>>,
    host_source_approvals: Fake<ConfigSourceApproval, ()>,
    host_config_loads: Fake<HostConfigRequest, Option<ConfigSnapshot>>,
    host_config_saves: Fake<(HostConfigRequest, ConfigSnapshot, Vec<u8>), Option<ConfigSnapshot>>,
    wsl_config: Fake<(), Option<WslConfigDocument>>,
    install_locations: Fake<PathBuf, ()>,
    paths: Fake<PathBuf, ()>,
    terminals: Fake<(TerminalTarget, TerminalProfile), ()>,
    autostart: Fake<bool, ()>,
    autostart_status: Fake<(), AppAutostartStatus>,
    autostart_registration: Fake<(), Option<AppAutostartRegistration>>,
    elevated_ipc: Fake<ElevatedIpcDir, ()>,
    elevations: Fake<ElevatedAction, ()>,
    compaction_support: Fake<(), LegacyCompactionSupport>,
    file_picks: Fake<FilePickerRequest, Option<PathBuf>>,
}

getters!(FakeHostIntegration {
    privacy -> Fake<(), LocalPrivacy>,
    log_levels -> Fake<LogLevel, ()>,
    autostart_status -> Fake<(), AppAutostartStatus>,
    autostart_registration -> Fake<(), Option<AppAutostartRegistration>>,
    tray -> Arc<FakeTray>,
    overview -> Fake<PathBuf, OverviewStatus>,
    guest_config_copies -> Fake<(PathBuf, String), PathBuf>,
    guest_copy_loads -> Fake<PathBuf, Option<ConfigSnapshot>>,
    host_config_edits -> Fake<HostConfigKind, ()>,
    host_backups -> Fake<HostConfigRequest, Vec<ConfigBackup>>,
    host_backup_previews -> Fake<(HostConfigRequest, ConfigBackup), Option<ConfigSnapshot>>,
    windows_builds -> Fake<(), u32>,
    host_source_approvals -> Fake<ConfigSourceApproval, ()>,
    host_config_loads -> Fake<HostConfigRequest, Option<ConfigSnapshot>>,
    host_config_saves -> Fake<(HostConfigRequest, ConfigSnapshot, Vec<u8>), Option<ConfigSnapshot>>,
    wsl_config -> Fake<(), Option<WslConfigDocument>>,
    install_locations -> Fake<PathBuf, ()>,
    file_picks -> Fake<FilePickerRequest, Option<PathBuf>>,
    elevations -> Fake<ElevatedAction, ()>,
    compaction_support -> Fake<(), LegacyCompactionSupport>,
    paths -> Fake<PathBuf, ()>,
    terminals -> Fake<(TerminalTarget, TerminalProfile), ()>,
    autostart -> Fake<bool, ()>,
    elevated_ipc -> Fake<ElevatedIpcDir, ()>,
});

impl FakeHostIntegration {
    pub fn with_compaction_support(mut self, support: LegacyCompactionSupport) -> Self {
        self.compaction_support = Fake::new(support);
        self
    }
}

impl HostIntegration for FakeHostIntegration {
    fn local_privacy(&self) -> DomainResult<LocalPrivacy> {
        self.privacy.invoke(())
    }
    fn log_level(&self) -> LogLevel {
        *self.log_level.lock().unwrap()
    }
    fn set_log_level(&self, level: LogLevel) -> DomainResult<()> {
        self.log_levels.invoke(level)?;
        *self.log_level.lock().unwrap() = level;
        Ok(())
    }
    fn start_tray(
        &self,
        snapshot: TraySnapshot,
        sink: Arc<dyn TraySink>,
    ) -> DomainResult<Box<dyn TrayRegistration>> {
        self.tray.snapshots.invoke(snapshot)?;
        *self.tray.sink.lock().unwrap() = Some(sink.clone());
        sink.status_changed(Ok(()));
        Ok(Box::new(FakeTrayRegistration(self.tray.clone())))
    }
    fn overview_status(&self, directory: &Path) -> DomainResult<OverviewStatus> {
        self.overview.invoke(directory.to_owned())
    }
    fn create_guest_config_copy(&self, directory: &Path, source: &str) -> DomainResult<PathBuf> {
        self.guest_config_copies
            .invoke((directory.into(), source.into()))
    }
    fn load_guest_config_copy(&self, path: &Path) -> DomainResult<ConfigSnapshot> {
        self.guest_copy_loads
            .invoke(path.into())?
            .ok_or_else(|| DomainError::new(ErrorKind::InvalidPath { path: path.into() }))
    }
    fn open_host_config(&self, kind: HostConfigKind) -> DomainResult<()> {
        self.host_config_edits.invoke(kind)
    }
    fn host_config_backups(&self, request: &HostConfigRequest) -> DomainResult<Vec<ConfigBackup>> {
        self.host_backups.invoke(request.clone())
    }
    fn preview_host_config_backup(
        &self,
        request: &HostConfigRequest,
        backup: &ConfigBackup,
    ) -> DomainResult<ConfigSnapshot> {
        self.host_backup_previews
            .invoke((request.clone(), backup.clone()))?
            .ok_or_else(|| DomainError::new(ErrorKind::SerializationFailed))
    }
    fn windows_build_number(&self) -> DomainResult<u32> {
        self.windows_builds.invoke(())
    }
    fn load_host_config(&self, request: &HostConfigRequest) -> DomainResult<ConfigSnapshot> {
        self.host_config_loads.invoke(request.clone())?.map_or_else(
            || ConfigSnapshot::from_bytes(request.kind().format(), None),
            Ok,
        )
    }
    fn save_host_config(
        &self,
        request: &HostConfigRequest,
        expected: &ConfigSnapshot,
        bytes: &[u8],
    ) -> DomainResult<ConfigSnapshot> {
        self.host_config_saves
            .invoke((request.clone(), expected.clone(), bytes.to_vec()))?
            .map_or_else(
                || ConfigSnapshot::from_bytes(request.kind().format(), Some(bytes.to_vec())),
                Ok,
            )
    }
    fn load_wsl_config(&self) -> DomainResult<Option<WslConfigDocument>> {
        self.wsl_config.invoke(())
    }
    fn save_host_config_source(
        &self,
        request: &HostConfigRequest,
        expected: &ConfigSnapshot,
        bytes: &[u8],
        approval: &ConfigSourceApproval,
    ) -> DomainResult<ConfigSnapshot> {
        self.host_source_approvals.invoke(approval.clone())?;
        if !approval.matches_source(bytes) {
            return Err(DomainError::new(ErrorKind::ConfirmationRequired));
        }
        self.save_host_config(request, expected, bytes)
    }
    fn set_wsl_install_location(
        &self,
        root: &Path,
        _: Option<[u8; 32]>,
        _: &Path,
    ) -> DomainResult<()> {
        self.install_locations.invoke(root.to_owned())
    }
    fn pick_file(&self, request: &FilePickerRequest) -> DomainResult<Option<PathBuf>> {
        self.file_picks.invoke(request.clone())
    }
    fn elevate(&self, action: &ElevatedAction) -> DomainResult<ElevationOutcome> {
        self.elevations.invoke(action.clone())?;
        Ok(ElevationOutcome::new(Ok(()), Vec::new()))
    }
    fn legacy_compaction_support(&self) -> DomainResult<LegacyCompactionSupport> {
        self.compaction_support.invoke(())
    }
    fn open_path(&self, path: &Path) -> DomainResult<()> {
        self.paths.invoke(path.to_owned())
    }
    fn open_terminal(
        &self,
        target: &TerminalTarget,
        profile: &TerminalProfile,
    ) -> DomainResult<()> {
        self.terminals.invoke((target.clone(), profile.clone()))
    }
    fn spawn_integrated_terminal(
        &self,
        target: &TerminalTarget,
        _cols: u16,
        _rows: u16,
        sink: Arc<dyn IntegratedTerminalSink>,
    ) -> DomainResult<Arc<dyn IntegratedTerminalSession>> {
        self.terminals
            .invoke((target.clone(), TerminalProfile::Integrated))?;
        Ok(Arc::new(FakeIntegratedTerminalSession { sink }))
    }
    fn set_app_autostart(&self, enabled: bool) -> DomainResult<()> {
        self.autostart.invoke(enabled)
    }
    fn app_autostart_status(&self) -> DomainResult<AppAutostartStatus> {
        self.autostart_status.invoke(())
    }
    fn app_autostart_registration(&self) -> DomainResult<AppAutostartRegistration> {
        self.autostart_registration.invoke(())?.map_or_else(
            || {
                self.app_autostart_status()
                    .map(AppAutostartRegistration::new)
            },
            Ok,
        )
    }
    fn validate_elevated_ipc(&self, directory: &ElevatedIpcDir) -> DomainResult<()> {
        self.elevated_ipc.invoke(directory.clone())
    }
}

struct FakeIntegratedTerminalSession {
    sink: Arc<dyn IntegratedTerminalSink>,
}

impl IntegratedTerminalSession for FakeIntegratedTerminalSession {
    fn write_input(&self, data: &[u8]) -> DomainResult<()> {
        self.sink
            .emit(IntegratedTerminalEvent::Output(data.to_vec()));
        Ok(())
    }
    fn resize(&self, _cols: u16, _rows: u16) -> DomainResult<()> {
        Ok(())
    }
    fn close(&self) {
        self.sink.emit(IntegratedTerminalEvent::Exited(Some(0)));
    }
}
