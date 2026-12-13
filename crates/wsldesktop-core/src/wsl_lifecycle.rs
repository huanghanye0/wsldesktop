use crate::error::{DomainError, DomainResult, ErrorKind, IoOperation, ValidationCode};
use crate::ports::{CommandSpec, WslAction};
use crate::{
    migration::WslVersion,
    ports::{DistroState, WslDistro},
    wsl::WslCapabilities,
};
use std::path::Path;
use std::{ffi::OsString, time::Duration};

pub fn command_spec(executable: &Path, action: &WslAction) -> DomainResult<CommandSpec> {
    let mut args: Vec<OsString> = Vec::new();
    let mut long = false;
    match action {
        WslAction::Move { name, location, .. } => {
            args.extend([
                "--manage".into(),
                name.into(),
                "--move".into(),
                location.as_os_str().into(),
            ]);
            long = true;
        }
        WslAction::VerifyDefaultUid { name, .. } => args.extend([
            "--distribution".into(),
            name.into(),
            "--exec".into(),
            "id".into(),
            "-u".into(),
        ]),
        WslAction::InstallPackage {
            name,
            location,
            archive,
            version,
            vhd_size_bytes,
        } => {
            args.extend([
                "--install".into(),
                "--from-file".into(),
                archive.as_os_str().into(),
                "--name".into(),
                name.into(),
                "--location".into(),
                location.as_os_str().into(),
                "--version".into(),
                if *version == WslVersion::Wsl2 {
                    "2".into()
                } else {
                    "1".into()
                },
                "--no-launch".into(),
            ]);
            long = true;
            if let Some(size) = vhd_size_bytes {
                args.extend(["--vhd-size".into(), size.to_string().into()]);
            }
        }
        WslAction::ImportInPlace { name, archive } => {
            args.extend([
                "--import-in-place".into(),
                name.into(),
                archive.as_os_str().into(),
            ]);
            long = true;
        }
        WslAction::Start(name) => args.extend([
            "--distribution".into(),
            name.into(),
            "--exec".into(),
            "/bin/true".into(),
        ]),
        WslAction::Stop(name) => args.extend(["--terminate".into(), name.into()]),
        WslAction::Shutdown => args.push("--shutdown".into()),
        WslAction::SetDefault(name) => args.extend(["--set-default".into(), name.into()]),
        WslAction::Unregister(name) => args.extend(["--unregister".into(), name.into()]),
        WslAction::Compact(name) => {
            args.extend(["--manage".into(), name.into(), "--compact".into()]);
            long = true;
        }
        WslAction::SetSparse {
            name,
            enabled,
            allow_unsafe,
        } => {
            args.extend([
                "--manage".into(),
                name.into(),
                "--set-sparse".into(),
                if *enabled {
                    "true".into()
                } else {
                    "false".into()
                },
            ]);
            if *allow_unsafe {
                args.push("--allow-unsafe".into());
            }
        }
        WslAction::Export { name, archive }
        | WslAction::ExportFormatted {
            name,
            archive,
            format: ExportFormat::Tar | ExportFormat::TarGz,
        } => {
            args.extend(["--export".into(), name.into(), archive.as_os_str().into()]);
            long = true;
        }
        WslAction::ExportFormatted {
            name,
            archive,
            format: ExportFormat::Vhd,
        } => {
            args.extend([
                "--export".into(),
                name.into(),
                archive.as_os_str().into(),
                "--vhd".into(),
            ]);
            long = true;
        }
        WslAction::Import {
            name,
            location,
            archive,
            version,
        }
        | WslAction::ImportMigration {
            name,
            location,
            archive,
            version,
        } => {
            args.extend([
                "--import".into(),
                name.into(),
                location.as_os_str().into(),
                archive.as_os_str().into(),
                "--version".into(),
                if *version == WslVersion::Wsl2 {
                    "2".into()
                } else {
                    "1".into()
                },
            ]);
            if archive.extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("vhdx") || ext.eq_ignore_ascii_case("vhd")
            }) {
                args.push("--vhd".into());
            }
            long = true;
        }
        WslAction::RestoreCloneMetadata { .. }
        | WslAction::RestoreMigrationMetadata { .. }
        | WslAction::InitializeLegacyPackage { .. }
        | WslAction::UnregisterMigrationSource { .. } => {
            return Err(DomainError::new(ErrorKind::UnsupportedCapability));
        }
    }
    Ok(CommandSpec::new(executable)
        .with_args(args)
        .with_timeout(if long {
            None
        } else {
            Some(Duration::from_secs(60))
        }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DistroCommand {
    Terminal,
    Start,
    Stop,
    Restart,
    SetDefault,
    OpenInstallFolder,
    OpenGuestFiles,
    Export,
    Clone,
    Compact,
    Unregister,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WslConfirmation {
    interruption: bool,
    wakeup: bool,
    sparse: bool,
    typed_name: Option<String>,
}
impl WslConfirmation {
    pub fn with_interruption(mut self) -> Self {
        self.interruption = true;
        self
    }
    pub fn with_wakeup(mut self) -> Self {
        self.wakeup = true;
        self
    }
    pub fn with_sparse_compaction(mut self) -> Self {
        self.sparse = true;
        self
    }
    pub fn with_typed_name(mut self, name: impl Into<String>) -> Self {
        self.typed_name = Some(name.into());
        self
    }
    pub fn is_interruption_allowed(&self) -> bool {
        self.interruption
    }
    pub fn is_sparse_compaction_allowed(&self) -> bool {
        self.sparse
    }
}

pub fn authorize_command(
    distro: &WslDistro,
    command: DistroCommand,
    confirmation: &WslConfirmation,
) -> DomainResult<()> {
    if !command_available(distro, command) {
        return Err(DomainError::new(ErrorKind::UnsupportedCapability));
    }
    if command == DistroCommand::Unregister
        && confirmation.typed_name.as_deref() != Some(distro.name.as_str())
        || distro.state == DistroState::Running
            && matches!(
                command,
                DistroCommand::Stop
                    | DistroCommand::Restart
                    | DistroCommand::Export
                    | DistroCommand::Clone
                    | DistroCommand::Compact
            )
            && !confirmation.interruption
        || distro.state == DistroState::Stopped
            && command == DistroCommand::OpenGuestFiles
            && !confirmation.wakeup
        || command == DistroCommand::Compact && distro.is_sparse && !confirmation.sparse
    {
        return Err(DomainError::new(ErrorKind::ConfirmationRequired));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    Vhd,
    Tar,
    TarGz,
}
impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Vhd => "vhdx",
            Self::Tar => "tar",
            Self::TarGz => "tar.gz",
        }
    }
}

pub fn default_export_format(version: WslVersion, capabilities: WslCapabilities) -> ExportFormat {
    if version == WslVersion::Wsl2 && capabilities.has_vhd_export() {
        ExportFormat::Vhd
    } else {
        ExportFormat::Tar
    }
}

pub fn clone_metadata_flags(flags: u32) -> u32 {
    flags & 0x7
}

pub fn command_available(distro: &WslDistro, command: DistroCommand) -> bool {
    if command == DistroCommand::OpenInstallFolder {
        return distro.base_path.is_some();
    }
    if distro.is_orphaned {
        return command == DistroCommand::Unregister && !distro.is_managed;
    }
    if !matches!(distro.state, DistroState::Running | DistroState::Stopped) {
        return false;
    }
    if distro.is_managed
        && !matches!(
            command,
            DistroCommand::Terminal | DistroCommand::OpenGuestFiles
        )
    {
        return false;
    }
    match command {
        DistroCommand::Start => distro.state == DistroState::Stopped,
        DistroCommand::Stop | DistroCommand::Restart => distro.state == DistroState::Running,
        DistroCommand::SetDefault => !distro.is_default,
        DistroCommand::Compact => distro.version == WslVersion::Wsl2,
        _ => true,
    }
}

pub fn validate_distro_name(name: &str) -> DomainResult<()> {
    if name.is_empty()
        || name.len() > 64
        || name
            .bytes()
            .any(|ch| !ch.is_ascii_alphanumeric() && !b"._-".contains(&ch))
        || matches!(name, "." | "..")
    {
        return Err(DomainError::new(ErrorKind::InvalidIdentifier {
            value: name.into(),
        }));
    }
    Ok(())
}

pub(crate) fn normalized_path(path: &Path) -> String {
    let text = path
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    let prefix = if text.starts_with(r"\\") || text.starts_with("unc\\") {
        r"\\"
    } else if text.starts_with('\\') {
        "\\"
    } else {
        ""
    };
    let text = text.strip_prefix("unc\\").unwrap_or(text);
    format!(
        "{prefix}{}",
        text.split('\\')
            .filter(|segment| !segment.is_empty())
            .collect::<Vec<_>>()
            .join("\\")
    )
}

pub fn validate_export_destination(path: &Path, registered: &[WslDistro]) -> DomainResult<()> {
    let normalized = normalized_path(path);
    if normalized.is_empty()
        || normalized.ends_with(':')
        || normalized.starts_with(r"\\")
        || normalized
            .split('\\')
            .any(|segment| matches!(segment, "." | "..") || segment.ends_with(['.', ' ']))
    {
        return Err(DomainError::new(ErrorKind::InvalidPath {
            path: path.into(),
        }));
    }
    for distro in registered {
        if distro.base_path.as_ref().is_some_and(|base| {
            let base = normalized_path(base);
            normalized == base || normalized.starts_with(&format!("{base}\\"))
        }) || distro
            .disk_path
            .as_ref()
            .is_some_and(|disk| normalized == normalized_path(disk))
        {
            return Err(DomainError::new(ErrorKind::ValidationFailed {
                field: "destination".into(),
                code: ValidationCode::PathOverlap,
            }));
        }
    }
    Ok(())
}

pub fn validate_clone_destination(
    name: &str,
    path: &Path,
    registered: &[WslDistro],
) -> DomainResult<()> {
    validate_distro_name(name)?;
    crate::wsl_config::validate_location(path)?;
    if registered
        .iter()
        .any(|distro| distro.name.eq_ignore_ascii_case(name))
    {
        return Err(DomainError::new(ErrorKind::InvalidIdentifier {
            value: name.into(),
        }));
    }
    let normalized = normalized_path(path);
    if normalized.is_empty()
        || normalized.ends_with(':')
        || normalized.starts_with(r"\\")
        || normalized
            .split('\\')
            .any(|segment| matches!(segment, "." | ".."))
        || normalized
            .split('\\')
            .any(|segment| segment.ends_with(['.', ' ']))
        || (!path.is_absolute()
            && !(normalized.as_bytes().get(1) == Some(&b':')
                && normalized.as_bytes().get(2) == Some(&b'\\')))
    {
        return Err(DomainError::new(ErrorKind::InvalidPath {
            path: path.into(),
        }));
    }
    for distro in registered {
        if let Some(base) = &distro.base_path {
            let base = normalized_path(base);
            if base == normalized
                || normalized.starts_with(&format!("{base}\\"))
                || base.starts_with(&format!("{normalized}\\"))
            {
                return Err(DomainError::new(ErrorKind::ValidationFailed {
                    field: "destination".into(),
                    code: ValidationCode::PathOverlap,
                }));
            }
        }
    }
    match std::fs::read_dir(path) {
        Ok(mut entries) => {
            if entries.next().is_some() {
                Err(DomainError::new(ErrorKind::PathNotEmpty))
            } else {
                Ok(())
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(DomainError::new(ErrorKind::IoFailure {
            operation: IoOperation::Read,
            path: path.into(),
            code: error.raw_os_error(),
        })),
    }
}
