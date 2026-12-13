use super::NativeWslGateway;
use crate::{
    SamplingGuard, TemporaryPartFile, check_cancelled, invalid_id, invalid_path, io_failure,
    normalize_windows_path, parent_path, read_io, unsupported, validate_host_path_or_abs, write_io,
    wsl_config::is_reparse,
};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use wsldesktop_core::{
    diagnostic::CommandEngine,
    error::{DomainError, DomainResult, ErrorKind, IoOperation},
    ports::{CancellationToken, CommandSpec, WslAction, WslDistro, WslGateway, WslProgressSink},
    task::TaskProgress,
    wsl_lifecycle::{ExportFormat, command_spec, validate_clone_destination},
};

#[cfg(windows)]
pub(super) type PinGuard = crate::elevated::PinnedDirectory;
#[cfg(not(windows))]
pub(super) type PinGuard = ();

pub(super) fn pin_dir(path: &Path) -> DomainResult<PinGuard> {
    #[cfg(windows)]
    {
        crate::elevated::PinnedDirectory::open(path, false)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Ok(())
    }
}

pub(super) fn pin_parent_dir(path: &Path) -> DomainResult<PinGuard> {
    #[cfg(windows)]
    {
        crate::elevated::PinnedDirectory::open(parent_path(path)?, false)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Ok(())
    }
}

pub(super) fn open_pinned_archive(
    archive: &Path,
    in_place: bool,
) -> DomainResult<(PinGuard, File)> {
    validate_host_path_or_abs(archive)?;
    let parent = pin_parent_dir(archive)?;
    let file = open_archive(archive, in_place)?;
    Ok((parent, file))
}

fn create_pinned_dir(path: &Path) -> DomainResult<(InstallDirectory, PinGuard)> {
    let created = InstallDirectory::create(path)?;
    let pinned = pin_dir(path)?;
    Ok((created, pinned))
}

fn validate_migration_destination(
    gateway: &NativeWslGateway,
    distros: &[WslDistro],
    location: &Path,
) -> DomainResult<()> {
    let validation_name = wsldesktop_core::wsl_install::suggest_name("MigrationTarget", distros);
    validate_destination(gateway, &validation_name, location)
}

pub(super) struct NoProgress;
impl WslProgressSink for NoProgress {
    fn progress(&self, _: TaskProgress) -> DomainResult<()> {
        Ok(())
    }
}

pub(super) fn registered_distros(gateway: &NativeWslGateway) -> DomainResult<Vec<WslDistro>> {
    Ok(gateway
        .registry
        .list_wsl_distros()?
        .into_iter()
        .map(|entry| {
            let version = entry.wsl_version();
            let mut distro = WslDistro::new(entry.name, version);
            distro.base_path = Some(entry.base_path);
            distro
        })
        .collect())
}

pub(super) fn validate_destination(
    gateway: &NativeWslGateway,
    name: &str,
    path: &Path,
) -> DomainResult<()> {
    validate_host_path_or_abs(path)?;
    validate_clone_destination(name, path, &registered_distros(gateway)?)
}

pub(super) fn available_disk_space(path: &Path) -> DomainResult<u64> {
    validate_host_path_or_abs(path)?;
    #[cfg(windows)]
    {
        use windows::{Win32::Storage::FileSystem::GetDiskFreeSpaceExW, core::PCWSTR};
        let parent = path
            .ancestors()
            .find(|ancestor| ancestor.is_dir())
            .ok_or_else(|| invalid_path(path))?;
        let _pinned = pin_dir(parent)?;
        let name = crate::command::windows::wide_os(parent.as_os_str());
        let mut available = 0;
        unsafe { GetDiskFreeSpaceExW(PCWSTR(name.as_ptr()), Some(&mut available), None, None) }
            .map_err(|_| read_io(parent, std::io::Error::last_os_error()))?;
        Ok(available)
    }
    #[cfg(not(windows))]
    {
        unsupported()
    }
}

pub(super) fn execute(
    gateway: &NativeWslGateway,
    action: &WslAction,
    cancellation: &CancellationToken,
    sink: &dyn WslProgressSink,
) -> DomainResult<()> {
    match action {
        WslAction::RestoreMigrationMetadata {
            name,
            registry_id,
            base_path,
            default_uid,
            flags,
        } => {
            let expected =
                wsldesktop_core::ports::RegistryDistro::new(registry_id, name, base_path);
            gateway
                .registry
                .restore_migration_metadata(&expected, *default_uid, *flags)
        }
        WslAction::ImportMigration {
            name,
            location,
            archive,
            ..
        } => {
            validate_host_path_or_abs(location)?;
            let snapshot = gateway.discover()?;
            if snapshot
                .distros
                .iter()
                .any(|row| row.name.eq_ignore_ascii_case(name))
            {
                return Err(invalid_id(name));
            }
            validate_migration_destination(gateway, &snapshot.distros, location)?;
            let _archive = open_pinned_archive(archive, false)?;
            let _target = create_pinned_dir(location)?;
            run_action(gateway, action, cancellation, sink)
        }
        WslAction::ImportInPlace { name, archive } => {
            validate_host_path_or_abs(archive)?;
            gateway.validate_in_place_destination(name, archive)?;
            let _archive = open_pinned_archive(archive, true)?;
            run_action(gateway, action, cancellation, sink)
        }
        WslAction::Move {
            name,
            location,
            registry_id,
            base_path,
        } => {
            let snapshot = gateway.discover()?;
            if !wsldesktop_core::wsl::WslCapabilities::from_version(snapshot.version.as_deref())
                .has_native_move()
                || !snapshot.distros.iter().any(|distro| {
                    distro.name == *name
                        && distro.registry_id.as_ref() == Some(registry_id)
                        && distro.base_path.as_ref() == Some(base_path)
                        && distro.version == wsldesktop_core::migration::WslVersion::Wsl2
                        && distro.state == wsldesktop_core::ports::DistroState::Stopped
                })
            {
                return unsupported();
            }
            validate_migration_destination(gateway, &snapshot.distros, location)?;
            let _parent = create_pinned_dir(parent_path(location)?)?;
            run_action(gateway, action, cancellation, sink)
        }
        WslAction::InitializeLegacyPackage {
            source_name,
            family,
            archive,
        } => install_legacy(gateway, source_name, family, archive, cancellation, sink),
        WslAction::UnregisterMigrationSource {
            name,
            registry_id,
            base_path,
        } => {
            let registered = gateway.registry.list_wsl_distros()?;
            let source = registered
                .iter()
                .find(|distro| distro.name.eq_ignore_ascii_case(name));
            if !source
                .is_some_and(|source| source.id == *registry_id && source.base_path == *base_path)
                || registered.iter().any(|other| {
                    other.id != *registry_id && paths_overlap(&other.base_path, base_path)
                })
            {
                return Err(invalid_id(name));
            }
            let _source_directory = pin_dir(base_path)?;
            run_action(
                gateway,
                &WslAction::Unregister(name.clone()),
                cancellation,
                sink,
            )
        }
        WslAction::VerifyDefaultUid { expected_uid, .. } => {
            let command = command_spec(&gateway.executable, action)?;
            let output = gateway.runner.run(&command, cancellation)?;
            let context = crate::command::output_context(&command, &output, CommandEngine::Wsl);
            sink.diagnostic(context.clone())?;
            if output.exit_code() != Some(0)
                || crate::command::decode_output(output.stdout())
                    .trim()
                    .parse::<u32>()
                    .ok()
                    != Some(*expected_uid)
            {
                return Err(DomainError::new(ErrorKind::CommandFailed).with_diagnostic(context));
            }
            Ok(())
        }
        WslAction::RestoreCloneMetadata {
            name,
            default_uid,
            flags,
        } => gateway
            .registry
            .restore_clone_metadata(name, *default_uid, *flags),
        WslAction::Export { name, archive } => export(
            gateway,
            name,
            archive,
            ExportFormat::Tar,
            cancellation,
            sink,
        ),
        WslAction::ExportFormatted {
            name,
            archive,
            format,
        } => export(gateway, name, archive, *format, cancellation, sink),
        WslAction::Import {
            name,
            location,
            archive,
            ..
        }
        | WslAction::InstallPackage {
            name,
            location,
            archive,
            ..
        } => {
            validate_destination(gateway, name, location)?;
            let (_source_parent, source) = open_pinned_archive(archive, false)?;
            let bytes = source.metadata().map_err(|e| read_io(archive, e))?.len();
            let available_bytes = available_disk_space(location)?;
            wsldesktop_core::wsl_install::SpacePreflight::import(
                wsldesktop_core::wsl_install::ImportFormat::from_path(archive)?,
                bytes,
                false,
            )
            .check(available_bytes)?;
            let _target = create_pinned_dir(location)?;
            run_action(gateway, action, cancellation, sink)
        }
        _ => run_action(gateway, action, cancellation, sink),
    }
}

fn paths_overlap(left: &Path, right: &Path) -> bool {
    let left = normalize_windows_path(left);
    let right = normalize_windows_path(right);
    left == right
        || left.starts_with(&format!("{right}\\"))
        || right.starts_with(&format!("{left}\\"))
}

fn install_legacy(
    gateway: &NativeWslGateway,
    source_name: &str,
    family: &str,
    archive: &Path,
    cancellation: &CancellationToken,
    sink: &dyn WslProgressSink,
) -> DomainResult<()> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    wsldesktop_core::wsl_lifecycle::validate_distro_name(source_name)?;
    if family.is_empty()
        || family.len() > 255
        || matches!(family, "." | "..")
        || !family
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    {
        return Err(invalid_id(family));
    }
    let ensure_absent = || -> DomainResult<()> {
        if gateway
            .registry
            .list_wsl_distros()?
            .iter()
            .any(|distro| distro.name.eq_ignore_ascii_case(source_name))
        {
            Err(invalid_id(source_name))
        } else {
            Ok(())
        }
    };
    ensure_absent()?;
    let _archive = open_pinned_archive(archive, false)?;
    let archive = archive.to_str().ok_or_else(|| invalid_path(archive))?;
    let encoded = STANDARD.encode(
        archive
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    let script = format!(
        "$ErrorActionPreference = 'Stop'\ntry {{ Add-AppxPackage -Path ([Text.Encoding]::Unicode.GetString([Convert]::FromBase64String('{encoded}'))) -ErrorAction Stop; exit 0 }} catch {{ [Console]::Error.WriteLine($_.Exception.Message); exit 1 }}\n"
    );
    #[cfg(windows)]
    let powershell = crate::wsl::system_directory()?.join(r"WindowsPowerShell\v1.0\powershell.exe");
    #[cfg(not(windows))]
    let powershell = PathBuf::from("powershell.exe");
    run(
        gateway,
        &CommandSpec::new(powershell)
            .with_args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", "-"])
            .with_stdin(script.into_bytes())
            .with_timeout(None),
        cancellation,
        sink,
    )?;
    ensure_absent()?;
    let alias_root = gateway
        .legacy_alias_root
        .clone()
        .or_else(|| {
            std::env::var_os("LOCALAPPDATA")
                .map(|path| PathBuf::from(path).join(r"Microsoft\WindowsApps"))
        })
        .ok_or_else(|| DomainError::new(ErrorKind::UnsupportedCapability))?;
    let family_path = alias_root.join(family);
    let aliases = fs::read_dir(&family_path)
        .map_err(|e| read_io(&family_path, e))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| read_io(&family_path, e))?
        .into_iter()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
        })
        .collect::<Vec<_>>();
    if aliases.len() != 1 {
        return unsupported();
    }
    run(
        gateway,
        &CommandSpec::new(&aliases[0])
            .with_args(["install", "--root"])
            .with_timeout(None),
        cancellation,
        sink,
    )
}

pub(super) fn open_archive(path: &Path, in_place: bool) -> DomainResult<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
        };
        options
            .share_mode(FILE_SHARE_READ.0 | if in_place { FILE_SHARE_WRITE.0 } else { 0 })
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0);
    }
    #[cfg(not(windows))]
    let _ = in_place;
    let file = options.open(path).map_err(|e| read_io(path, e))?;
    let metadata = file.metadata().map_err(|e| read_io(path, e))?;
    if !metadata.is_file() || is_reparse(&metadata) {
        return Err(invalid_path(path));
    }
    Ok(file)
}

struct InstallDirectory {
    created: Vec<PathBuf>,
}

impl InstallDirectory {
    fn create(path: &Path) -> DomainResult<Self> {
        let mut directory = Self {
            created: Vec::new(),
        };
        for ancestor in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
            match fs::create_dir(ancestor) {
                Ok(()) => directory.created.push(ancestor.to_owned()),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    validate_host_path_or_abs(ancestor)?
                }
                Err(error) => {
                    return Err(io_failure(IoOperation::CreateDirectory, ancestor, error));
                }
            }
        }
        Ok(directory)
    }
}

impl Drop for InstallDirectory {
    fn drop(&mut self) {
        for path in self.created.iter().rev() {
            let _ = fs::remove_dir(path);
        }
    }
}

fn run_action(
    gateway: &NativeWslGateway,
    action: &WslAction,
    cancellation: &CancellationToken,
    sink: &dyn WslProgressSink,
) -> DomainResult<()> {
    run(
        gateway,
        &command_spec(&gateway.executable, action)?,
        cancellation,
        sink,
    )
}

fn run(
    gateway: &NativeWslGateway,
    command: &CommandSpec,
    cancellation: &CancellationToken,
    sink: &dyn WslProgressSink,
) -> DomainResult<()> {
    let output = match gateway.runner.run(command, cancellation) {
        Ok(output) => output,
        Err(error) => {
            if let Some(context) = error.diagnostic() {
                sink.diagnostic(context.clone())?;
            }
            return Err(error);
        }
    };
    let context = crate::command::output_context(command, &output, CommandEngine::Wsl);
    sink.diagnostic(context.clone())?;
    if output.exit_code() != Some(0) {
        return Err(DomainError::new(ErrorKind::CommandFailed).with_diagnostic(context));
    }
    Ok(())
}

fn export(
    gateway: &NativeWslGateway,
    name: &str,
    destination: &Path,
    format: ExportFormat,
    cancellation: &CancellationToken,
    sink: &dyn WslProgressSink,
) -> DomainResult<()> {
    validate_host_path_or_abs(destination)?;
    wsldesktop_core::wsl_lifecycle::validate_export_destination(
        destination,
        &registered_distros(gateway)?,
    )?;
    let mut raw = TemporaryPartFile::new(destination, "wsldesktop", true)?;
    let action = WslAction::ExportFormatted {
        name: name.into(),
        archive: raw.path.clone(),
        format,
    };
    let command = command_spec(&gateway.executable, &action)?;
    let sampling = AtomicBool::new(true);
    let path = &raw.path;
    std::thread::scope(|scope| {
        let _guard = SamplingGuard(&sampling);
        scope.spawn(|| {
            let mut previous = None;
            while sampling.load(Ordering::Acquire) {
                if let Ok(metadata) = fs::metadata(path)
                    && previous != Some(metadata.len())
                {
                    previous = Some(metadata.len());
                    if sink
                        .progress(TaskProgress::ByteStream {
                            transferred_bytes: metadata.len(),
                            total_bytes: None,
                        })
                        .is_err()
                    {
                        cancellation.cancel();
                        break;
                    }
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        run(gateway, &command, cancellation, sink)
    })?;
    check_cancelled(cancellation)?;
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(&raw.path)
        .map_err(|e| read_io(&raw.path, e))?
        .sync_all()
        .map_err(|e| io_failure(IoOperation::Flush, &raw.path, e))?;
    if format == ExportFormat::TarGz {
        let mut gzip = TemporaryPartFile::new(destination, "wsldesktop", true)?;
        gzip_file(&raw.path, &gzip.path, cancellation, sink)?;
        check_cancelled(cancellation)?;
        gzip.commit(destination, true)?;
    } else {
        raw.commit(destination, true)?;
    }
    let bytes = fs::metadata(destination)
        .map_err(|e| read_io(destination, e))?
        .len();
    sink.progress(TaskProgress::ByteStream {
        transferred_bytes: bytes,
        total_bytes: Some(bytes),
    })
}

fn gzip_file(
    source: &Path,
    destination: &Path,
    cancellation: &CancellationToken,
    sink: &dyn WslProgressSink,
) -> DomainResult<()> {
    let mut input = File::open(source).map_err(|e| read_io(source, e))?;
    let total = input.metadata().map_err(|e| read_io(source, e))?.len();
    let output = OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(destination)
        .map_err(|e| write_io(destination, e))?;
    let mut encoder = flate2::write::GzEncoder::new(output, flate2::Compression::default());
    let mut buffer = [0u8; 65_536];
    let mut completed = 0;
    loop {
        check_cancelled(cancellation)?;
        let count = input.read(&mut buffer).map_err(|e| read_io(source, e))?;
        if count == 0 {
            break;
        }
        encoder
            .write_all(&buffer[..count])
            .map_err(|e| write_io(destination, e))?;
        completed += count as u64;
        sink.progress(TaskProgress::ByteStream {
            transferred_bytes: completed,
            total_bytes: Some(total),
        })?;
    }
    encoder
        .finish()
        .map_err(|e| write_io(destination, e))?
        .sync_all()
        .map_err(|e| io_failure(IoOperation::Flush, destination, e))
}
