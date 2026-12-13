use crate::{invalid_path, lock_unpoisoned};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use wsldesktop_core::{
    app_data_dir::ElevatedIpcDir,
    configuration::{
        ConfigBackup, ConfigFormat, ConfigSnapshot, ConfigSourceApproval, HostConfigKind,
        HostConfigRequest,
    },
    diagnostic::{LocalPrivacy, LogLevel},
    error::{DomainError, DomainResult, ErrorKind},
    ports::{
        CancellationToken, CommandRunner, CommandSpec, ElevatedAction, ElevationOutcome,
        FilePickerRequest, HostIntegration, IntegratedTerminalSession, IntegratedTerminalSink,
        LegacyCompactionSupport, TerminalTarget,
    },
    settings::TerminalProfile,
    telemetry::{AppAutostartRegistration, AppAutostartStatus, OverviewStatus},
    tray::{TrayRegistration, TraySink, TraySnapshot},
    wsl_config::WslConfigDocument,
};
#[cfg(windows)]
mod autostart;
#[cfg(windows)]
mod overview;

#[cfg(not(windows))]
mod autostart {
    use super::*;
    pub(super) fn status() -> DomainResult<AppAutostartStatus> {
        crate::unsupported()
    }
    pub(super) fn set(_: bool) -> DomainResult<()> {
        crate::unsupported()
    }
    pub(super) fn registration(_: bool) -> DomainResult<AppAutostartRegistration> {
        crate::unsupported()
    }
}

#[cfg(not(windows))]
mod overview {
    use super::*;
    pub(super) fn status(_: &Path) -> DomainResult<OverviewStatus> {
        Ok(OverviewStatus::default())
    }
}

pub struct NativeHostIntegration {
    runner: Arc<dyn CommandRunner>,
    wsl_config: Option<PathBuf>,
    wslc_settings: Option<PathBuf>,
}
impl NativeHostIntegration {
    pub fn new(runner: Arc<dyn CommandRunner>) -> Self {
        Self {
            runner,
            wsl_config: None,
            wslc_settings: None,
        }
    }
    pub fn system() -> Self {
        let mut host = Self::new(Arc::new(crate::command::Win32CommandRunner));
        host.wsl_config = std::env::var_os("USERPROFILE")
            .map(|profile| PathBuf::from(profile).join(".wslconfig"));
        host.wslc_settings = std::env::var_os("LOCALAPPDATA")
            .map(|directory| PathBuf::from(directory).join("wslc/settings.yaml"));
        host
    }
    pub fn with_wsl_config(mut self, path: PathBuf) -> Self {
        self.wsl_config = Some(path);
        self
    }
    pub fn with_wslc_settings(mut self, path: PathBuf) -> Self {
        self.wslc_settings = Some(path);
        self
    }
    fn host_config_path(&self, kind: HostConfigKind) -> DomainResult<&PathBuf> {
        match kind {
            HostConfigKind::WslConfig => &self.wsl_config,
            HostConfigKind::WslcSettings => &self.wslc_settings,
        }
        .as_ref()
        .ok_or_else(|| DomainError::new(ErrorKind::UnsupportedCapability))
    }
    fn config_file(
        &self,
        request: &HostConfigRequest,
    ) -> DomainResult<crate::configuration::ConfigFile> {
        Ok(crate::configuration::ConfigFile::new(
            self.host_config_path(request.kind())?.clone(),
            request.backups_directory().to_owned(),
            request.kind().format(),
        ))
    }
}

#[cfg(windows)]
fn shell_open(file: &[u16], params: windows::core::PCWSTR) -> DomainResult<()> {
    use windows::{
        Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
        core::{PCWSTR, w},
    };
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(file.as_ptr()),
            params,
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if result.0 as usize <= 32 {
        return Err(DomainError::new(ErrorKind::CommandFailed));
    }
    Ok(())
}

impl HostIntegration for NativeHostIntegration {
    fn local_privacy(&self) -> DomainResult<LocalPrivacy> {
        #[cfg(windows)]
        {
            crate::logging::local_privacy()
        }
        #[cfg(not(windows))]
        {
            crate::unsupported()
        }
    }
    fn log_level(&self) -> LogLevel {
        crate::logging::level()
    }
    fn log_error(&self) -> Option<DomainError> {
        crate::logging::error()
    }
    fn set_log_level(&self, level: LogLevel) -> DomainResult<()> {
        crate::logging::set_level(level)
    }
    fn start_tray(
        &self,
        snapshot: TraySnapshot,
        sink: Arc<dyn TraySink>,
    ) -> DomainResult<Box<dyn TrayRegistration>> {
        crate::tray::start(snapshot, sink)
    }
    fn overview_status(&self, directory: &Path) -> DomainResult<OverviewStatus> {
        overview::status(directory)
    }
    fn create_guest_config_copy(&self, directory: &Path, source: &str) -> DomainResult<PathBuf> {
        if source.len() as u64 > crate::wsl_config::MAX_BYTES {
            return Err(DomainError::new(ErrorKind::SerializationFailed));
        }
        crate::validate_host_path_or_abs(directory)?;
        let _directory = crate::wsl_config::pin_backups(directory)?;
        let staged = crate::wsl_config::StagedFile::write(directory, source.as_bytes())?;
        let path = staged.path.with_extension("conf");
        crate::wsl_config::move_file(&staged.path, &path, false)?;
        Ok(path)
    }
    fn load_guest_config_copy(&self, path: &Path) -> DomainResult<ConfigSnapshot> {
        crate::validate_host_path_or_abs(path)?;
        let snapshot = crate::configuration::ConfigFile::new(
            path.into(),
            PathBuf::new(),
            ConfigFormat::WslConf,
        )
        .load()?;
        if snapshot.bytes().is_none() {
            return Err(invalid_path(path));
        }
        Ok(snapshot)
    }
    fn open_host_config(&self, kind: HostConfigKind) -> DomainResult<()> {
        self.open_config_copy(self.host_config_path(kind)?)
    }
    fn open_config_copy(&self, path: &Path) -> DomainResult<()> {
        #[cfg(windows)]
        {
            use crate::command::windows::{wide_os, wide_str};
            use windows::core::PCWSTR;
            crate::wsl::validate_host_path(path)?;
            if !path.is_file() {
                return Err(invalid_path(path));
            }
            match self.open_path(path) {
                Ok(()) => return Ok(()),
                Err(error) if error.kind() == &ErrorKind::CommandFailed => {}
                Err(error) => return Err(error),
            }
            let notepad = wide_os(
                crate::wsl::system_directory()?
                    .join("notepad.exe")
                    .as_os_str(),
            );
            let arguments = wide_str(&format!("\"{}\"", path.display()));
            shell_open(&notepad, PCWSTR(arguments.as_ptr()))
        }
        #[cfg(not(windows))]
        {
            let _ = path;
            crate::unsupported()
        }
    }
    fn windows_build_number(&self) -> DomainResult<u32> {
        #[cfg(windows)]
        {
            use windows::{
                Wdk::System::SystemServices::RtlGetVersion,
                Win32::System::SystemInformation::OSVERSIONINFOW,
            };
            let mut version = OSVERSIONINFOW {
                dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
                ..Default::default()
            };
            unsafe { RtlGetVersion(&mut version) }
                .ok()
                .map_err(|_| DomainError::new(ErrorKind::CommandFailed))?;
            Ok(version.dwBuildNumber)
        }
        #[cfg(not(windows))]
        {
            crate::unsupported()
        }
    }
    fn load_host_config(&self, request: &HostConfigRequest) -> DomainResult<ConfigSnapshot> {
        self.config_file(request)?.load()
    }
    fn save_host_config(
        &self,
        request: &HostConfigRequest,
        expected: &ConfigSnapshot,
        bytes: &[u8],
    ) -> DomainResult<ConfigSnapshot> {
        self.config_file(request)?.save(expected, bytes)
    }
    fn host_config_backups(&self, request: &HostConfigRequest) -> DomainResult<Vec<ConfigBackup>> {
        self.config_file(request)?.backups()
    }
    fn save_host_config_source(
        &self,
        request: &HostConfigRequest,
        expected: &ConfigSnapshot,
        bytes: &[u8],
        approval: &ConfigSourceApproval,
    ) -> DomainResult<ConfigSnapshot> {
        self.config_file(request)?
            .save_source(expected, bytes, approval)
    }
    fn preview_host_config_backup(
        &self,
        request: &HostConfigRequest,
        backup: &ConfigBackup,
    ) -> DomainResult<ConfigSnapshot> {
        self.config_file(request)?.preview_backup(backup)
    }
    fn restore_host_config(
        &self,
        request: &HostConfigRequest,
        expected: &ConfigSnapshot,
        backup: &ConfigBackup,
    ) -> DomainResult<ConfigSnapshot> {
        self.config_file(request)?.restore(expected, backup)
    }
    fn load_wsl_config(&self) -> DomainResult<Option<WslConfigDocument>> {
        let path = self.host_config_path(HostConfigKind::WslConfig)?;
        crate::wsl_config::WslConfigFile::new(path.clone(), PathBuf::new()).load()
    }
    fn set_wsl_install_location(
        &self,
        root: &Path,
        expected: Option<[u8; 32]>,
        backups: &Path,
    ) -> DomainResult<()> {
        let path = self.host_config_path(HostConfigKind::WslConfig)?;
        crate::wsl_config::WslConfigFile::new(path.clone(), backups.to_owned())
            .set_install_location(root, expected)
    }
    fn pick_file(&self, request: &FilePickerRequest) -> DomainResult<Option<PathBuf>> {
        #[cfg(windows)]
        {
            let base = |title: &str, directory: &Path| -> DomainResult<rfd::FileDialog> {
                crate::wsl::validate_host_path(directory)?;
                Ok(rfd::FileDialog::new()
                    .set_title(title)
                    .set_directory(directory))
            };
            Ok(match request {
                FilePickerRequest::DiagnosticsExport {
                    title,
                    directory,
                    file_name,
                } => base(title, directory)?
                    .set_file_name(file_name)
                    .add_filter("ZIP", &["zip"])
                    .save_file(),
                FilePickerRequest::ConfigFile {
                    title,
                    directory,
                    file_name,
                    create,
                } => {
                    let dialog = base(title, directory)?.set_file_name(file_name);
                    if *create {
                        dialog.save_file()
                    } else {
                        dialog.pick_file()
                    }
                }
                FilePickerRequest::Import { title, directory } => base(title, directory)?
                    .add_filter("WSL", &["wsl", "tar", "gz", "vhdx"])
                    .pick_file(),
                FilePickerRequest::Folder { title, directory } => {
                    base(title, directory)?.pick_folder()
                }
                FilePickerRequest::Export {
                    title,
                    directory,
                    file_name,
                    format,
                } => base(title, directory)?
                    .set_file_name(file_name)
                    .add_filter(format.extension(), &[format.extension()])
                    .save_file(),
            })
        }
        #[cfg(not(windows))]
        {
            let _ = request;
            crate::unsupported()
        }
    }
    fn open_path(&self, path: &Path) -> DomainResult<()> {
        #[cfg(windows)]
        {
            let path_text =
                crate::command::windows::wide(path.as_os_str()).map_err(|_| invalid_path(path))?;
            if !path
                .to_string_lossy()
                .replace('/', "\\")
                .to_ascii_lowercase()
                .starts_with(r"\\wsl.localhost\")
            {
                crate::wsl::validate_host_path(path)?;
            }
            shell_open(&path_text, windows::core::PCWSTR::null())
        }
        #[cfg(not(windows))]
        {
            let _ = path;
            crate::unsupported()
        }
    }
    fn open_terminal(
        &self,
        target: &TerminalTarget,
        profile: &TerminalProfile,
    ) -> DomainResult<()> {
        crate::terminal::TerminalLauncher.launch(target, profile)
    }
    fn spawn_integrated_terminal(
        &self,
        target: &TerminalTarget,
        cols: u16,
        rows: u16,
        sink: Arc<dyn IntegratedTerminalSink>,
    ) -> DomainResult<Arc<dyn IntegratedTerminalSession>> {
        crate::pty::spawn_integrated_terminal(target, cols, rows, sink)
    }
    fn app_autostart_status(&self) -> DomainResult<AppAutostartStatus> {
        autostart::status()
    }
    fn set_app_autostart(&self, enabled: bool) -> DomainResult<()> {
        autostart::set(enabled)
    }
    fn app_autostart_registration(&self) -> DomainResult<AppAutostartRegistration> {
        autostart::registration(false)
    }
    fn reconcile_app_autostart(&self) -> DomainResult<AppAutostartRegistration> {
        autostart::registration(true)
    }
    fn validate_elevated_ipc(&self, directory: &ElevatedIpcDir) -> DomainResult<()> {
        crate::elevated::validate_elevated_ipc(directory)
    }
    fn elevate(&self, action: &ElevatedAction) -> DomainResult<ElevationOutcome> {
        let outcome = crate::elevated::ElevatedHelper::request(action.clone())?
            .recv_blocking()
            .map_err(|_| DomainError::new(ErrorKind::CommandFailed))??;
        let outcome = lock_unpoisoned(&crate::command::command_log()).record_elevation(outcome);
        for context in outcome.logs() {
            tracing::info!(context = ?context, "Elevated command completed");
        }
        Ok(outcome)
    }
    fn legacy_compaction_support(&self) -> DomainResult<LegacyCompactionSupport> {
        #[cfg(windows)]
        {
            use windows::{
                Win32::{
                    Foundation::ERROR_SUCCESS,
                    System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW},
                },
                core::w,
            };
            let mut edition = [0u16; 256];
            let mut size = (edition.len() * 2) as u32;
            let result = unsafe {
                RegGetValueW(
                    HKEY_LOCAL_MACHINE,
                    w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"),
                    w!("EditionID"),
                    RRF_RT_REG_SZ,
                    None,
                    Some(edition.as_mut_ptr().cast()),
                    Some(&mut size),
                )
            };
            if result != ERROR_SUCCESS {
                return Err(DomainError::new(ErrorKind::CommandFailed));
            }
            let edition =
                String::from_utf16_lossy(crate::command::windows::decode_utf16_nul(&edition));
            if !edition.starts_with("Professional") && !edition.starts_with("Enterprise") {
                return Ok(LegacyCompactionSupport::UnsupportedEdition);
            }
            let command = CommandSpec::new(
                crate::wsl::system_directory()?.join("WindowsPowerShell/v1.0/powershell.exe"),
            )
            .with_args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "if (Get-Command Optimize-VHD -ErrorAction SilentlyContinue) { exit 0 } else { exit 1 }",
            ]);
            let output = self.runner.run(&command, &CancellationToken::default())?;
            Ok(if output.exit_code() == Some(0) {
                LegacyCompactionSupport::Available
            } else {
                LegacyCompactionSupport::ModuleMissing
            })
        }
        #[cfg(not(windows))]
        {
            Ok(LegacyCompactionSupport::UnsupportedEdition)
        }
    }
}
