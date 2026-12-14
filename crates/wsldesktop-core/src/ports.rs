use std::{
    collections::BTreeMap,
    ffi::OsString,
    fmt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde::{Deserialize, Serialize};

use crate::{
    app_data_dir::ElevatedIpcDir,
    configuration::{
        ConfigBackup, ConfigSnapshot, ConfigSourceApproval, GuestConfigRequest, HostConfigKind,
        HostConfigRequest,
    },
    diagnostic::{
        CommandEngine, CommandId, CommandOrigin, DiagnosticContext, LocalPrivacy, LogLevel,
        redact_text,
    },
    error::{DomainError, DomainResult, ErrorKind},
    migration::{MigrationBackup, MigrationUser, WslVersion},
    resource_lock::WslcResourceKind,
    settings::TerminalProfile,
    task::TaskProgress,
    telemetry::{
        AppAutostartRegistration, AppAutostartStatus, HostCpuSample, OverviewStatus,
        TelemetryRequest,
    },
    tray::{TrayRegistration, TraySink, TraySnapshot},
    wsl::DiskObservation,
    wsl_config::WslConfigDocument,
    wsl_install::{OnlineDistro, OnlinePackage},
    wsl_lifecycle::ExportFormat,
    wslc::{
        ImageTransfer, TransferProgressSink, WslcFailure, WslcStats, WslcStreamRequest,
        WslcStreamSink,
        credentials::RegistryCredential,
        resources::{ImageSearchResult, ResourceOperation},
        run::RunContainerOptions,
    },
};

fn unsupported<T>() -> DomainResult<T> {
    Err(DomainError::new(ErrorKind::UnsupportedCapability))
}

#[derive(Clone, Debug, Default)]
pub struct CancellationToken(Arc<AtomicBool>);

impl CancellationToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct CommandSpec {
    program: PathBuf,
    args: Vec<OsString>,
    env: BTreeMap<OsString, OsString>,
    stdin: Option<Vec<u8>>,
    hold_stdin: bool,
    timeout: Option<Duration>,
    origin: CommandOrigin,
}

impl CommandSpec {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            env: BTreeMap::from([
                ("WSL_UTF8".into(), "1".into()),
                ("NO_COLOR".into(), "1".into()),
            ]),
            stdin: None,
            hold_stdin: false,
            timeout: Some(Duration::from_secs(10)),
            origin: CommandOrigin::UserOperation,
        }
    }
    pub fn with_args(mut self, args: impl IntoIterator<Item = impl Into<OsString>>) -> Self {
        self.args = args.into_iter().map(Into::into).collect();
        self
    }
    pub fn with_env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.env.insert(key.into(), value.into());
        self
    }
    pub fn with_stdin(mut self, bytes: impl Into<Vec<u8>>) -> Self {
        self.stdin = Some(bytes.into());
        self.hold_stdin = false;
        self
    }
    pub fn with_open_stdin(mut self) -> Self {
        self.stdin = None;
        self.hold_stdin = true;
        self
    }
    pub fn is_stdin_held(&self) -> bool {
        self.hold_stdin
    }
    pub fn with_timeout(mut self, timeout: Option<Duration>) -> Self {
        self.timeout = timeout;
        self
    }
    pub fn with_origin(mut self, origin: CommandOrigin) -> Self {
        self.origin = origin;
        self
    }
    pub fn program(&self) -> &Path {
        &self.program
    }
    pub fn args(&self) -> &[OsString] {
        &self.args
    }
    pub fn env(&self) -> &BTreeMap<OsString, OsString> {
        &self.env
    }
    pub fn stdin(&self) -> Option<&[u8]> {
        self.stdin.as_deref()
    }
    pub fn timeout(&self) -> Option<Duration> {
        self.timeout
    }
    pub fn diagnostic_context(&self, id: CommandId, engine: CommandEngine) -> DiagnosticContext {
        let mut context = DiagnosticContext::new(
            id,
            engine,
            self.program.to_string_lossy(),
            self.args
                .iter()
                .map(|arg| arg.to_string_lossy().into_owned()),
        )
        .with_origin(self.origin)
        .with_environment(self.env.iter().map(|(key, value)| {
            (
                key.to_string_lossy().into_owned(),
                value.to_string_lossy().into_owned(),
            )
        }));
        if let Some(stdin) = &self.stdin {
            context = context.with_stdin_bytes(stdin.len());
        } else if self.hold_stdin {
            context = context.with_stdin_bytes(0);
        }
        context
    }
}

impl fmt::Debug for CommandSpec {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let env: BTreeMap<_, _> = self
            .env
            .iter()
            .filter(|(key, _)| {
                matches!(
                    key.to_str(),
                    Some("WSL_UTF8" | "NO_COLOR" | "WSL_DISTRO_NAME")
                )
            })
            .map(|(key, value)| (key, redact_text(&value.to_string_lossy())))
            .collect();
        formatter
            .debug_struct("CommandSpec")
            .field(
                "diagnostic",
                &self.diagnostic_context(CommandId::default(), CommandEngine::Other),
            )
            .field("env", &env)
            .field("timeout", &self.timeout)
            .finish()
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct CommandOutput {
    exit_code: Option<i32>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    duration_ms: u64,
    diagnostic: Option<Box<DiagnosticContext>>,
}

impl CommandOutput {
    pub fn new(
        exit_code: Option<i32>,
        stdout: impl Into<Vec<u8>>,
        stderr: impl Into<Vec<u8>>,
    ) -> Self {
        Self {
            exit_code,
            stdout: stdout.into(),
            stderr: stderr.into(),
            duration_ms: 0,
            diagnostic: None,
        }
    }
    pub fn with_duration_ms(mut self, duration: u64) -> Self {
        self.duration_ms = duration;
        self
    }
    pub fn with_diagnostic(mut self, context: DiagnosticContext) -> Self {
        self.diagnostic = Some(Box::new(context));
        self
    }
    pub fn diagnostic(&self) -> Option<&DiagnosticContext> {
        self.diagnostic.as_deref()
    }
    pub fn exit_code(&self) -> Option<i32> {
        self.exit_code
    }
    pub fn stdout(&self) -> &[u8] {
        &self.stdout
    }
    pub fn stderr(&self) -> &[u8] {
        &self.stderr
    }
    pub fn duration_ms(&self) -> u64 {
        self.duration_ms
    }
}

impl fmt::Debug for CommandOutput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CommandOutput")
            .field("exit_code", &self.exit_code)
            .field("stdout_bytes", &self.stdout.len())
            .field("stderr_bytes", &self.stderr.len())
            .field("duration_ms", &self.duration_ms)
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct RegistryDistro {
    pub id: String,
    pub name: String,
    pub base_path: PathBuf,
    pub vhd_file_name: Option<String>,
    pub flags: u32,
    pub default_uid: u32,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub flavor: Option<String>,
    #[serde(default)]
    pub os_version: Option<String>,
}

impl RegistryDistro {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        base_path: impl Into<PathBuf>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            base_path: base_path.into(),
            vhd_file_name: None,
            flags: 0,
            default_uid: 0,
            is_default: false,
            flavor: None,
            os_version: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WslEnvironment {
    NotInstalled,
    ServiceUnavailable,
    Ready,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DistroState {
    Stopped,
    Running,
    Installing,
    Uninstalling,
    Converting,
    Exporting,
    Compacting,
    Importing,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct WslDistro {
    pub name: String,
    pub state: DistroState,
    pub version: WslVersion,
    pub base_path: Option<PathBuf>,
    pub is_default: bool,
    pub is_managed: bool,
    pub is_orphaned: bool,
    pub allocated_bytes: Option<u64>,
    pub capacity_bytes: Option<u64>,
    #[serde(default)]
    pub registry_id: Option<String>,
    #[serde(default)]
    pub default_uid: u32,
    #[serde(default)]
    pub flags: u32,
    #[serde(default)]
    pub flavor: Option<String>,
    #[serde(default)]
    pub os_version: Option<String>,
    #[serde(default)]
    pub disk_path: Option<PathBuf>,
    #[serde(default)]
    pub logical_bytes: Option<u64>,
    #[serde(default)]
    pub is_sparse: bool,
    #[serde(default)]
    pub is_fixed: bool,
    #[serde(default)]
    pub disk_error: Option<crate::error::DomainError>,
}

impl WslDistro {
    pub fn new(name: impl Into<String>, version: WslVersion) -> Self {
        Self {
            name: name.into(),
            state: DistroState::Stopped,
            version,
            base_path: None,
            is_default: false,
            is_managed: false,
            is_orphaned: false,
            allocated_bytes: None,
            capacity_bytes: None,
            registry_id: None,
            default_uid: 0,
            flags: 0,
            flavor: None,
            os_version: None,
            disk_path: None,
            logical_bytes: None,
            is_sparse: false,
            is_fixed: false,
            disk_error: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct WslSnapshot {
    pub environment: WslEnvironment,
    pub version: Option<String>,
    pub distros: Vec<WslDistro>,
    #[serde(default)]
    pub diagnostic: Option<crate::error::DomainError>,
    #[serde(default)]
    pub default_version: Option<WslVersion>,
}

impl Default for WslSnapshot {
    fn default() -> Self {
        Self {
            environment: WslEnvironment::NotInstalled,
            version: None,
            distros: Vec::new(),
            diagnostic: None,
            default_version: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WslAction {
    RestoreMigrationMetadata {
        name: String,
        registry_id: String,
        base_path: PathBuf,
        default_uid: Option<u32>,
        flags: u32,
    },
    ImportMigration {
        name: String,
        location: PathBuf,
        archive: PathBuf,
        version: WslVersion,
    },
    InitializeLegacyPackage {
        source_name: String,
        family: String,
        archive: PathBuf,
    },
    UnregisterMigrationSource {
        name: String,
        registry_id: String,
        base_path: PathBuf,
    },
    VerifyDefaultUid {
        name: String,
        expected_uid: u32,
    },
    Move {
        name: String,
        location: PathBuf,
        registry_id: String,
        base_path: PathBuf,
    },
    InstallPackage {
        name: String,
        location: PathBuf,
        archive: PathBuf,
        version: WslVersion,
        vhd_size_bytes: Option<u64>,
    },
    ImportInPlace {
        name: String,
        archive: PathBuf,
    },
    Start(String),
    Stop(String),
    Shutdown,
    SetDefault(String),
    Unregister(String),
    Export {
        name: String,
        archive: PathBuf,
    },
    Import {
        name: String,
        location: PathBuf,
        archive: PathBuf,
        version: WslVersion,
    },
    ExportFormatted {
        name: String,
        archive: PathBuf,
        format: ExportFormat,
    },
    SetSparse {
        name: String,
        enabled: bool,
        allow_unsafe: bool,
    },
    Compact(String),
    RestoreCloneMetadata {
        name: String,
        default_uid: u32,
        flags: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum ElevatedAction {
    EnableWslFeatures,
    WslUpdate,
    OptimizeVhdCompact { vhdx_path: PathBuf },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElevationOutcome {
    result: DomainResult<()>,
    logs: Vec<DiagnosticContext>,
}
impl ElevationOutcome {
    pub fn new(result: DomainResult<()>, logs: Vec<DiagnosticContext>) -> Self {
        Self { result, logs }
    }
    pub fn result(&self) -> &DomainResult<()> {
        &self.result
    }
    pub fn logs(&self) -> &[DiagnosticContext] {
        &self.logs
    }
    pub fn into_result(self) -> DomainResult<()> {
        self.result
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LegacyCompactionSupport {
    Available,
    #[default]
    UnsupportedEdition,
    ModuleMissing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FilePickerRequest {
    DiagnosticsExport {
        title: String,
        directory: PathBuf,
        file_name: String,
    },
    ConfigFile {
        title: String,
        directory: PathBuf,
        file_name: String,
        create: bool,
    },
    Import {
        title: String,
        directory: PathBuf,
    },
    Folder {
        title: String,
        directory: PathBuf,
    },
    Export {
        title: String,
        directory: PathBuf,
        file_name: String,
        format: ExportFormat,
    },
}

pub trait WslProgressSink: Send + Sync {
    fn progress(&self, progress: TaskProgress) -> DomainResult<()>;
    fn diagnostic(&self, _: DiagnosticContext) -> DomainResult<()> {
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WslcEnvironment {
    NotInstalled,
    DisabledByPolicy,
    UnsupportedVersion,
    ServiceUnavailable,
    PermissionDenied,
    Standby,
    Ready,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct WslcSession {
    pub id: String,
    pub is_active: bool,
    pub is_accessible: bool,
    #[serde(default)]
    pub creator_pid: Option<u32>,
    #[serde(default)]
    pub runtime_id: Option<u64>,
}

impl WslcSession {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            is_active: false,
            is_accessible: true,
            creator_pid: None,
            runtime_id: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct WslcSnapshot {
    pub environment: WslcEnvironment,
    pub version: Option<String>,
    pub sessions: Vec<WslcSession>,
    #[serde(default)]
    pub settings_file: Option<PathBuf>,
    #[serde(default)]
    pub failure: Option<WslcFailure>,
    #[serde(default)]
    pub diagnostic: Option<DomainError>,
}

impl Default for WslcSnapshot {
    fn default() -> Self {
        Self::new(WslcEnvironment::NotInstalled)
    }
}

impl WslcSnapshot {
    pub fn new(environment: WslcEnvironment) -> Self {
        Self {
            environment,
            version: None,
            sessions: Vec::new(),
            settings_file: None,
            failure: None,
            diagnostic: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct WslcResource {
    pub session: String,
    pub kind: WslcResourceKind,
    pub id: String,
    pub name: String,
    #[serde(default)]
    properties: serde_json::Map<String, serde_json::Value>,
}

impl WslcResource {
    pub fn new(
        session: impl Into<String>,
        kind: WslcResourceKind,
        id: impl Into<String>,
        name: impl Into<String>,
    ) -> Self {
        Self {
            session: session.into(),
            kind,
            id: id.into(),
            name: name.into(),
            properties: serde_json::Map::new(),
        }
    }
    pub fn with_properties(
        mut self,
        properties: serde_json::Map<String, serde_json::Value>,
    ) -> Self {
        self.properties = properties;
        self
    }
    pub fn properties(&self) -> &serde_json::Map<String, serde_json::Value> {
        &self.properties
    }
    pub fn is_running(&self) -> bool {
        self.kind == WslcResourceKind::Container
            && self
                .properties
                .get("State")
                .and_then(serde_json::Value::as_str)
                == Some("running")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WslcAction {
    StartDefaultSession,
    StartSession(String),
    TerminateSession(String),
    StartContainer {
        session: String,
        id: String,
    },
    StopContainer {
        session: String,
        id: String,
    },
    RestartContainer {
        session: String,
        id: String,
    },
    RemoveContainer {
        session: String,
        id: String,
        force: bool,
    },
    RemoveResource {
        session: String,
        kind: WslcResourceKind,
        id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalTarget {
    DefaultWsl,
    WslDistro(String),
    WslcSession(String),
    WslcContainer {
        session: String,
        id: String,
    },
    WslcRun {
        session: String,
        options: Box<RunContainerOptions>,
    },
}

#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct HostTelemetrySnapshot {
    pub warnings: Vec<DomainError>,
    pub cpu_sample: Option<HostCpuSample>,
    pub wsl_storage_bytes: Option<u64>,
    pub wslc_storage_bytes: Option<u64>,
    pub memory_total_bytes: u64,
    pub memory_available_bytes: u64,
    pub host_cpu_percent: Option<f64>,
    pub wsl_memory_bytes: u64,
    pub wsl_cpu_percent: Option<f64>,
    pub wslc_memory_bytes: u64,
    pub wslc_cpu_percent: Option<f64>,
    pub disks: Vec<DiskTelemetry>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct DiskTelemetry {
    pub root: PathBuf,
    pub free_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct UpdateRequest {
    pub current_version: String,
    pub include_prerelease: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ReleaseAsset {
    pub name: String,
    pub url: String,
    pub size: Option<u64>,
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ReleaseInfo {
    pub version: String,
    pub url: String,
    pub notes: String,
    pub is_prerelease: bool,
    pub installer_asset: Option<ReleaseAsset>,
    pub portable_asset: Option<ReleaseAsset>,
    pub checksums_url: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateInstallMode {
    Installer,
    Portable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct UpdateDownloadRequest {
    pub release: ReleaseInfo,
    pub mode: UpdateInstallMode,
    pub locale_tag: String,
    pub data_dir: PathBuf,
}

impl UpdateDownloadRequest {
    pub fn new(
        release: ReleaseInfo,
        mode: UpdateInstallMode,
        locale_tag: impl Into<String>,
        data_dir: impl Into<PathBuf>,
    ) -> Self {
        Self {
            release,
            mode,
            locale_tag: locale_tag.into(),
            data_dir: data_dir.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateDownloadOutcome {
    InstallerLaunched,
    PortableReadyToRestart,
}

pub trait UpdateProgressSink: Send + Sync {
    fn progress(&self, transferred_bytes: u64, total_bytes: Option<u64>);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandStream {
    Stdout,
    Stderr,
}

pub trait CommandLineSink: Send + Sync {
    fn line(&self, stream: CommandStream, text: &str) -> DomainResult<()>;
}

pub trait CommandRunner: Send + Sync {
    fn supports_concurrent_queries(&self) -> bool {
        false
    }
    fn run_streaming(
        &self,
        _: &CommandSpec,
        _: &CancellationToken,
        _: &dyn CommandLineSink,
    ) -> DomainResult<CommandOutput> {
        unsupported()
    }
    fn start_background(
        &self,
        _: &CommandSpec,
        _: &CancellationToken,
    ) -> DomainResult<Box<dyn Send>> {
        unsupported()
    }
    fn run(
        &self,
        command: &CommandSpec,
        cancellation: &CancellationToken,
    ) -> DomainResult<CommandOutput>;
}

pub trait RegistryPort: Send + Sync {
    fn list_wsl_distros(&self) -> DomainResult<Vec<RegistryDistro>>;
    fn restore_clone_metadata(&self, _: &str, _: u32, _: u32) -> DomainResult<()> {
        unsupported()
    }
    fn restore_migration_metadata(
        &self,
        _: &RegistryDistro,
        _: Option<u32>,
        _: u32,
    ) -> DomainResult<()> {
        unsupported()
    }
}

pub trait DiskMetadataPort: Send + Sync {
    fn inspect(&self, path: &Path) -> DiskObservation;
}

pub trait WslGateway: Send + Sync {
    fn load_distro_config(&self, _: &GuestConfigRequest) -> DomainResult<ConfigSnapshot> {
        unsupported()
    }
    fn save_distro_config(
        &self,
        _: &GuestConfigRequest,
        _: &ConfigSnapshot,
        _: &[u8],
    ) -> DomainResult<ConfigSnapshot> {
        unsupported()
    }
    fn distro_config_backups(&self, _: &GuestConfigRequest) -> DomainResult<Vec<ConfigBackup>> {
        unsupported()
    }
    fn preview_distro_config_backup(
        &self,
        _: &GuestConfigRequest,
        _: &ConfigBackup,
    ) -> DomainResult<ConfigSnapshot> {
        unsupported()
    }
    fn restore_distro_config(
        &self,
        _: &GuestConfigRequest,
        _: &ConfigSnapshot,
        _: &ConfigBackup,
    ) -> DomainResult<ConfigSnapshot> {
        unsupported()
    }
    fn migration_user(
        &self,
        _: &str,
        _: &CancellationToken,
        _: &dyn WslProgressSink,
    ) -> DomainResult<MigrationUser> {
        unsupported()
    }
    fn inspect_migration_backup(
        &self,
        _: &Path,
        _: &CancellationToken,
        _: &dyn WslProgressSink,
    ) -> DomainResult<MigrationBackup> {
        unsupported()
    }
    fn migration_size(&self, name: &str) -> DomainResult<u64> {
        self.allocated_bytes(name)?
            .ok_or_else(|| DomainError::new(ErrorKind::UnsupportedCapability))
    }
    fn same_volume(&self, _: &Path, _: &Path) -> DomainResult<bool> {
        unsupported()
    }
    fn cleanup_migration_source(&self, _: &Path) -> DomainResult<bool> {
        unsupported()
    }
    fn cleanup_migration_backup(
        &self,
        _: &MigrationBackup,
        _: &CancellationToken,
        _: &dyn WslProgressSink,
    ) -> DomainResult<()> {
        unsupported()
    }
    fn available_disk_space(&self, _: &Path) -> DomainResult<u64> {
        unsupported()
    }
    fn validate_in_place_destination(&self, name: &str, archive: &Path) -> DomainResult<()> {
        crate::wsl_install::validate_in_place_destination(name, archive, &self.discover()?.distros)
    }
    fn online_distros(&self) -> DomainResult<Vec<OnlineDistro>> {
        unsupported()
    }
    fn refresh_online_distros(&self) -> DomainResult<Vec<OnlineDistro>> {
        self.online_distros()
    }
    fn download_package(
        &self,
        _: &OnlinePackage,
        _: &Path,
        _: &CancellationToken,
        _: &dyn WslProgressSink,
    ) -> DomainResult<()> {
        unsupported()
    }
    fn discover(&self) -> DomainResult<WslSnapshot>;
    fn execute(&self, action: &WslAction, cancellation: &CancellationToken) -> DomainResult<()>;
    fn execute_with_progress(
        &self,
        action: &WslAction,
        cancellation: &CancellationToken,
        _: &dyn WslProgressSink,
    ) -> DomainResult<()> {
        self.execute(action, cancellation)
    }
    fn allocated_bytes(&self, _: &str) -> DomainResult<Option<u64>> {
        Ok(None)
    }
    fn validate_clone_destination(&self, name: &str, path: &Path) -> DomainResult<()> {
        crate::wsl_lifecycle::validate_clone_destination(name, path, &self.discover()?.distros)
    }
    fn start_keepalive(
        &self,
        name: &str,
        cancellation: &CancellationToken,
    ) -> DomainResult<Box<dyn Send>> {
        self.execute(&WslAction::Start(name.into()), cancellation)?;
        Ok(Box::new(()))
    }
}

pub trait WslcGateway: Send + Sync {
    fn diagnostic_system_info(
        &self,
        _: &CancellationToken,
    ) -> DomainResult<Option<serde_json::Value>> {
        unsupported()
    }
    fn start_workload(
        &self,
        action: &WslcAction,
        cancellation: &CancellationToken,
        skip_remaining: &CancellationToken,
    ) -> DomainResult<()> {
        if !matches!(
            action,
            WslcAction::StartDefaultSession
                | WslcAction::StartSession(_)
                | WslcAction::StartContainer { .. }
        ) {
            return unsupported();
        }
        if skip_remaining.is_cancelled() {
            return Err(DomainError::new(ErrorKind::Cancelled));
        }
        self.execute(action, cancellation)
    }
    fn default_session_name(&self) -> DomainResult<String> {
        unsupported()
    }
    fn resource_operation(
        &self,
        _: &str,
        _: &ResourceOperation,
        _: &CancellationToken,
    ) -> DomainResult<()> {
        unsupported()
    }
    fn prune_candidates(&self, _: &str, _: WslcResourceKind) -> DomainResult<Vec<WslcResource>> {
        unsupported()
    }
    fn registry_login(
        &self,
        _: Option<&str>,
        _: &str,
        _: &str,
        _: &[u8],
        _: &CancellationToken,
    ) -> DomainResult<()> {
        unsupported()
    }
    fn registry_logout(&self, _: &str, _: &CancellationToken) -> DomainResult<()> {
        unsupported()
    }
    fn run_container(
        &self,
        _: &str,
        _: &RunContainerOptions,
        _: &CancellationToken,
    ) -> DomainResult<String> {
        unsupported()
    }
    fn transfer_image(
        &self,
        _: &str,
        _: &ImageTransfer,
        _: &CancellationToken,
        _: &dyn TransferProgressSink,
    ) -> DomainResult<()> {
        unsupported()
    }
    fn registry_credentials(&self, _: Option<&Path>) -> DomainResult<Vec<RegistryCredential>> {
        unsupported()
    }
    fn subscribe(
        &self,
        _: &str,
        _: &WslcStreamRequest,
        _: &CancellationToken,
        _: Arc<dyn WslcStreamSink>,
    ) -> DomainResult<Box<dyn Send>> {
        unsupported()
    }
    fn discover(&self) -> DomainResult<WslcSnapshot>;
    fn list_resources(&self, session: &str) -> DomainResult<Vec<WslcResource>>;
    fn list_resource_kind(
        &self,
        session: &str,
        kind: WslcResourceKind,
    ) -> DomainResult<Vec<WslcResource>> {
        Ok(self
            .list_resources(session)?
            .into_iter()
            .filter(|resource| resource.kind == kind)
            .collect())
    }
    fn search_images(&self, _query: &str) -> DomainResult<Vec<ImageSearchResult>> {
        Ok(Vec::new())
    }
    fn inspect_resource(
        &self,
        _: &str,
        _: WslcResourceKind,
        _: &str,
    ) -> DomainResult<Vec<serde_json::Map<String, serde_json::Value>>> {
        unsupported()
    }
    fn inspect_resources(
        &self,
        session: &str,
        kind: WslcResourceKind,
        ids: &[String],
    ) -> DomainResult<Vec<serde_json::Map<String, serde_json::Value>>> {
        let mut records = Vec::new();
        for id in ids {
            records.extend(self.inspect_resource(session, kind, id)?);
        }
        Ok(records)
    }
    fn container_stats(&self, _: &str, _: &str) -> DomainResult<Vec<WslcStats>> {
        unsupported()
    }
    fn container_stats_with_cancellation(
        &self,
        session: &str,
        id: &str,
        cancellation: &CancellationToken,
    ) -> DomainResult<Vec<WslcStats>> {
        if cancellation.is_cancelled() {
            return Err(DomainError::new(ErrorKind::Cancelled));
        }
        self.container_stats(session, id)
    }
    fn execute(&self, action: &WslcAction, cancellation: &CancellationToken) -> DomainResult<()>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IntegratedTerminalEvent {
    Output(Vec<u8>),
    Exited(Option<i32>),
}

pub trait IntegratedTerminalSink: Send + Sync {
    fn emit(&self, event: IntegratedTerminalEvent);
}

pub trait IntegratedTerminalSession: Send + Sync {
    fn write_input(&self, data: &[u8]) -> DomainResult<()>;
    fn resize(&self, cols: u16, rows: u16) -> DomainResult<()>;
    fn close(&self);
}

pub trait HostIntegration: Send + Sync {
    fn local_privacy(&self) -> DomainResult<LocalPrivacy> {
        unsupported()
    }
    fn log_level(&self) -> LogLevel {
        LogLevel::Info
    }
    fn log_error(&self) -> Option<DomainError> {
        None
    }
    fn set_log_level(&self, _: LogLevel) -> DomainResult<()> {
        unsupported()
    }
    fn start_tray(
        &self,
        _: TraySnapshot,
        _: Arc<dyn TraySink>,
    ) -> DomainResult<Box<dyn TrayRegistration>> {
        unsupported()
    }
    fn overview_status(&self, _: &Path) -> DomainResult<OverviewStatus> {
        Ok(OverviewStatus::default())
    }
    fn create_guest_config_copy(&self, _: &Path, _: &str) -> DomainResult<PathBuf> {
        unsupported()
    }
    fn load_guest_config_copy(&self, _: &Path) -> DomainResult<ConfigSnapshot> {
        unsupported()
    }
    fn open_config_copy(&self, path: &Path) -> DomainResult<()> {
        self.open_path(path)
    }
    fn open_host_config(&self, _: HostConfigKind) -> DomainResult<()> {
        unsupported()
    }
    fn windows_build_number(&self) -> DomainResult<u32> {
        unsupported()
    }
    fn load_host_config(&self, _: &HostConfigRequest) -> DomainResult<ConfigSnapshot> {
        unsupported()
    }
    fn save_host_config(
        &self,
        _: &HostConfigRequest,
        _: &ConfigSnapshot,
        _: &[u8],
    ) -> DomainResult<ConfigSnapshot> {
        unsupported()
    }
    fn host_config_backups(&self, _: &HostConfigRequest) -> DomainResult<Vec<ConfigBackup>> {
        unsupported()
    }
    fn save_host_config_source(
        &self,
        request: &HostConfigRequest,
        expected: &ConfigSnapshot,
        bytes: &[u8],
        approval: &ConfigSourceApproval,
    ) -> DomainResult<ConfigSnapshot> {
        if !approval.matches_source(bytes) {
            return Err(DomainError::new(ErrorKind::ConfirmationRequired));
        }
        self.save_host_config(request, expected, bytes)
    }
    fn preview_host_config_backup(
        &self,
        _: &HostConfigRequest,
        _: &ConfigBackup,
    ) -> DomainResult<ConfigSnapshot> {
        unsupported()
    }
    fn restore_host_config(
        &self,
        _: &HostConfigRequest,
        _: &ConfigSnapshot,
        _: &ConfigBackup,
    ) -> DomainResult<ConfigSnapshot> {
        unsupported()
    }
    fn load_wsl_config(&self) -> DomainResult<Option<WslConfigDocument>> {
        unsupported()
    }
    fn set_wsl_install_location(
        &self,
        _: &Path,
        _: Option<[u8; 32]>,
        _: &Path,
    ) -> DomainResult<()> {
        unsupported()
    }
    fn pick_file(&self, _: &FilePickerRequest) -> DomainResult<Option<PathBuf>> {
        unsupported()
    }
    fn open_path(&self, path: &Path) -> DomainResult<()>;
    fn open_terminal(&self, target: &TerminalTarget, profile: &TerminalProfile)
    -> DomainResult<()>;
    fn spawn_integrated_terminal(
        &self,
        _: &TerminalTarget,
        _: u16,
        _: u16,
        _: Arc<dyn IntegratedTerminalSink>,
    ) -> DomainResult<Arc<dyn IntegratedTerminalSession>> {
        unsupported()
    }
    fn app_autostart_status(&self) -> DomainResult<AppAutostartStatus> {
        unsupported()
    }
    fn set_app_autostart(&self, enabled: bool) -> DomainResult<()>;
    fn app_autostart_registration(&self) -> DomainResult<AppAutostartRegistration> {
        self.app_autostart_status()
            .map(AppAutostartRegistration::new)
    }
    fn reconcile_app_autostart(&self) -> DomainResult<AppAutostartRegistration> {
        self.app_autostart_registration()
    }
    fn validate_elevated_ipc(&self, directory: &ElevatedIpcDir) -> DomainResult<()>;
    fn elevate(&self, _: &ElevatedAction) -> DomainResult<ElevationOutcome> {
        unsupported()
    }
    fn legacy_compaction_support(&self) -> DomainResult<LegacyCompactionSupport> {
        Ok(LegacyCompactionSupport::UnsupportedEdition)
    }
}

pub trait HostTelemetryPort: Send + Sync {
    fn sample(&self) -> DomainResult<HostTelemetrySnapshot>;
    fn sample_for(&self, _: &TelemetryRequest) -> DomainResult<HostTelemetrySnapshot> {
        self.sample()
    }
}

pub trait UpdateCheckerPort: Send + Sync {
    fn check(&self, request: &UpdateRequest) -> DomainResult<Option<ReleaseInfo>>;
    fn download_and_install(
        &self,
        _request: &UpdateDownloadRequest,
        _cancellation: &CancellationToken,
        _progress: &dyn UpdateProgressSink,
    ) -> DomainResult<UpdateDownloadOutcome> {
        unsupported()
    }
}
