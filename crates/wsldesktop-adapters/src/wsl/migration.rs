use super::{NativeWslGateway, operation};
use crate::{
    check_cancelled, invalid_id, normalize_windows_path, read_io, unsupported,
    validate_host_path_or_abs, wsl_config::is_reparse,
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};
use wsldesktop_core::{
    diagnostic::CommandEngine,
    error::{DomainError, DomainResult, ErrorKind, ValidationCode},
    migration::{MigrationBackup, MigrationUser, WslVersion},
    ports::{CancellationToken, CommandSpec, WslProgressSink},
    task::TaskProgress,
    wsl_install::ImportFormat,
};

pub(super) fn inspect_backup(
    path: &Path,
    cancellation: &CancellationToken,
    sink: &dyn WslProgressSink,
) -> DomainResult<MigrationBackup> {
    let (_parent, mut file) = operation::open_pinned_archive(path, false)?;
    match ImportFormat::from_path(path)? {
        ImportFormat::Vhdx => {
            wsldesktop_core::virtual_disk::validate_vhdx_backup(&mut file)
                .map_err(|_| invalid_backup())?;
        }
        ImportFormat::Tar => validate_tar(&mut file)?,
        ImportFormat::TarGz | ImportFormat::Wsl => return unsupported(),
    }
    let (bytes, hash) = hash_file(&mut file, path, cancellation, sink)?;
    MigrationBackup::new(path.into(), hash, bytes)
}

fn validate_tar(file: &mut File) -> DomainResult<()> {
    let length = file.metadata().map_err(|_| invalid_backup())?.len();
    let mut offset = 0u64;
    let mut header = [0u8; 512];
    loop {
        file.seek(SeekFrom::Start(offset))
            .map_err(|_| invalid_backup())?;
        file.read_exact(&mut header).map_err(|_| invalid_backup())?;
        if header.iter().all(|byte| *byte == 0) {
            if offset == 0 {
                return Err(invalid_backup());
            }
            file.read_exact(&mut header).map_err(|_| invalid_backup())?;
            if header.iter().any(|byte| *byte != 0) {
                return Err(invalid_backup());
            }
            let mut padding = [0u8; 8192];
            loop {
                let count = file.read(&mut padding).map_err(|_| invalid_backup())?;
                if count == 0 {
                    return Ok(());
                }
                if padding[..count].iter().any(|byte| *byte != 0) {
                    return Err(invalid_backup());
                }
            }
        }
        let checksum = octal(&header[148..156])?;
        let actual = header
            .iter()
            .enumerate()
            .map(|(ix, byte)| {
                if (148..156).contains(&ix) {
                    32
                } else {
                    u64::from(*byte)
                }
            })
            .sum::<u64>();
        if actual != checksum {
            return Err(invalid_backup());
        }
        let size = if header[124] & 0x80 == 0 {
            octal(&header[124..136])?
        } else {
            if header[124] & 0x40 != 0 {
                return Err(invalid_backup());
            }
            header[124..136]
                .iter()
                .enumerate()
                .try_fold(0u64, |value, (ix, byte)| {
                    value.checked_mul(256).and_then(|value| {
                        value.checked_add(u64::from(if ix == 0 { byte & 0x7f } else { *byte }))
                    })
                })
                .ok_or_else(invalid_backup)?
        };
        let padded = size
            .checked_add(511)
            .map(|size| size / 512 * 512)
            .ok_or_else(invalid_backup)?;
        offset = offset
            .checked_add(512)
            .and_then(|offset| offset.checked_add(padded))
            .filter(|offset| *offset <= length)
            .ok_or_else(invalid_backup)?;
    }
}

fn octal(bytes: &[u8]) -> DomainResult<u64> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| invalid_backup())?
        .trim_matches(['\0', ' ']);
    if text.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(text, 8).map_err(|_| invalid_backup())
}

fn hash_file(
    file: &mut File,
    path: &Path,
    cancellation: &CancellationToken,
    sink: &dyn WslProgressSink,
) -> DomainResult<(u64, [u8; 32])> {
    file.seek(SeekFrom::Start(0))
        .map_err(|e| read_io(path, e))?;
    let bytes = file.metadata().map_err(|e| read_io(path, e))?.len();
    if bytes == 0 {
        return Err(invalid_backup());
    }
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 1024 * 1024];
    let mut transferred = 0;
    loop {
        check_cancelled(cancellation)?;
        let count = file.read(&mut buffer).map_err(|e| read_io(path, e))?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
        transferred += count as u64;
        sink.progress(TaskProgress::ByteStream {
            transferred_bytes: transferred,
            total_bytes: Some(bytes),
        })?;
    }
    if transferred != bytes {
        return Err(invalid_backup());
    }
    Ok((bytes, hash.finalize().into()))
}

pub(super) fn cleanup_backup(
    gateway: &NativeWslGateway,
    backup: &MigrationBackup,
    cancellation: &CancellationToken,
    sink: &dyn WslProgressSink,
) -> DomainResult<()> {
    let path = backup.path();
    validate_host_path_or_abs(path)?;
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(read_io(path, error)),
        Ok(_) => {}
    }
    wsldesktop_core::wsl_lifecycle::validate_export_destination(
        path,
        &operation::registered_distros(gateway)?,
    )?;
    let _parent = operation::pin_parent_dir(path)?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::{
            Foundation::GENERIC_READ,
            Storage::FileSystem::{DELETE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ},
        };
        options
            .access_mode(GENERIC_READ.0 | DELETE.0)
            .share_mode(FILE_SHARE_READ.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0);
    }
    let mut file = options.open(path).map_err(|e| read_io(path, e))?;
    let metadata = file.metadata().map_err(|e| read_io(path, e))?;
    if !metadata.is_file() || is_reparse(&metadata) {
        return Err(invalid_backup());
    }
    let (bytes, hash) = hash_file(&mut file, path, cancellation, sink)?;
    if bytes != backup.bytes() || hash != backup.sha256() {
        return Err(DomainError::new(ErrorKind::ConfigConflict));
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::{
            Foundation::HANDLE,
            Storage::FileSystem::{
                FILE_DISPOSITION_INFO, FileDispositionInfo, SetFileInformationByHandle,
            },
        };
        let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
        unsafe {
            SetFileInformationByHandle(
                HANDLE(file.as_raw_handle()),
                FileDispositionInfo,
                (&disposition as *const FILE_DISPOSITION_INFO).cast(),
                std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        }
        .map_err(|_| read_io(path, std::io::Error::last_os_error()))?;
    }
    #[cfg(not(windows))]
    {
        drop(file);
        fs::remove_file(path).map_err(|e| read_io(path, e))?;
    }
    Ok(())
}

pub(super) fn user(
    gateway: &NativeWslGateway,
    name: &str,
    cancellation: &CancellationToken,
    sink: &dyn WslProgressSink,
) -> DomainResult<MigrationUser> {
    let uid = query(
        gateway,
        &["--distribution", name, "--exec", "id", "-u"],
        cancellation,
        sink,
    )?
    .trim()
    .parse::<u32>()
    .map_err(|_| DomainError::new(ErrorKind::CommandFailed))?;
    let config = query(
        gateway,
        &[
            "--distribution",
            name,
            "--user",
            "root",
            "--exec",
            "/bin/sh",
            "-c",
            "if [ -f /etc/wsl.conf ]; then cat /etc/wsl.conf; fi",
        ],
        cancellation,
        sink,
    )?;
    Ok(MigrationUser::from_config(uid, &config))
}

fn query(
    gateway: &NativeWslGateway,
    args: &[&str],
    cancellation: &CancellationToken,
    sink: &dyn WslProgressSink,
) -> DomainResult<String> {
    let command = CommandSpec::new(&gateway.executable).with_args(args.iter().copied());
    let output = gateway.runner.run(&command, cancellation)?;
    let context = crate::command::output_context(&command, &output, CommandEngine::Wsl);
    sink.diagnostic(context.clone())?;
    if output.exit_code() != Some(0) {
        return Err(DomainError::new(ErrorKind::CommandFailed).with_diagnostic(context));
    }
    Ok(crate::command::decode_output(output.stdout()))
}

pub(super) fn size(gateway: &NativeWslGateway, name: &str) -> DomainResult<u64> {
    let source = gateway
        .registry
        .list_wsl_distros()?
        .into_iter()
        .find(|row| row.name.eq_ignore_ascii_case(name))
        .ok_or_else(|| invalid_id(name))?;
    if source.wsl_version() == WslVersion::Wsl2 {
        return gateway
            .disks
            .inspect(&source.disk_path()?)
            .allocated_bytes
            .ok_or_else(|| DomainError::new(ErrorKind::UnsupportedCapability));
    }
    validate_host_path_or_abs(&source.base_path)?;
    let mut pending = vec![source.base_path];
    let mut bytes = 0u64;
    while let Some(path) = pending.pop() {
        let metadata = fs::symlink_metadata(&path).map_err(|e| read_io(&path, e))?;
        if is_reparse(&metadata) {
            continue;
        }
        if metadata.is_dir() {
            let _directory = operation::pin_dir(&path)?;
            for entry in fs::read_dir(&path).map_err(|e| read_io(&path, e))? {
                pending.push(entry.map_err(|e| read_io(&path, e))?.path());
            }
        } else if metadata.is_file() {
            bytes = bytes.saturating_add(metadata.len());
        }
    }
    Ok(bytes)
}

pub(super) fn same_volume(left: &Path, right: &Path) -> DomainResult<bool> {
    #[cfg(windows)]
    {
        Ok(volume(left)? == volume(right)?)
    }
    #[cfg(not(windows))]
    {
        let _ = (left, right);
        unsupported()
    }
}

#[cfg(windows)]
fn volume(path: &Path) -> DomainResult<Vec<u16>> {
    use windows::{
        Win32::Storage::FileSystem::{GetVolumeNameForVolumeMountPointW, GetVolumePathNameW},
        core::PCWSTR,
    };
    validate_host_path_or_abs(path)?;
    let directory = path
        .ancestors()
        .find(|parent| parent.is_dir())
        .ok_or_else(|| crate::invalid_path(path))?;
    let _directory = operation::pin_dir(directory)?;
    let name = crate::command::windows::wide_os(directory.as_os_str());
    let mut root = vec![0u16; 32768];
    let mut volume = vec![0u16; 128];
    unsafe { GetVolumePathNameW(PCWSTR(name.as_ptr()), &mut root) }
        .map_err(|_| read_io(path, std::io::Error::last_os_error()))?;
    unsafe { GetVolumeNameForVolumeMountPointW(PCWSTR(root.as_ptr()), &mut volume) }
        .map_err(|_| read_io(path, std::io::Error::last_os_error()))?;
    let end = volume
        .iter()
        .position(|&unit| unit == 0)
        .ok_or_else(invalid_backup)?;
    volume.truncate(end);
    Ok(volume)
}

pub(super) fn cleanup_source(gateway: &NativeWslGateway, path: &Path) -> DomainResult<bool> {
    validate_host_path_or_abs(path)?;
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(read_io(path, error)),
        Ok(metadata) if !metadata.is_dir() || metadata.is_symlink() => return Ok(true),
        _ => {}
    }
    let packages = gateway.packages_root.clone().or_else(|| {
        std::env::var_os("LOCALAPPDATA").map(|root| PathBuf::from(root).join("Packages"))
    });
    if packages.as_ref().is_some_and(|root| contains(root, path))
        || gateway
            .registry
            .list_wsl_distros()?
            .iter()
            .any(|row| contains(&row.base_path, path) || contains(path, &row.base_path))
        || fs::read_dir(path)
            .map_err(|e| read_io(path, e))?
            .next()
            .is_some()
    {
        return Ok(true);
    }
    let _parent = operation::pin_parent_dir(path)?;
    Ok(fs::remove_dir(path).is_err())
}

fn contains(root: &Path, path: &Path) -> bool {
    let root = normalize_windows_path(root);
    let path = normalize_windows_path(path);
    path == root || path.starts_with(&format!("{root}\\"))
}

fn invalid_backup() -> DomainError {
    DomainError::new(ErrorKind::ValidationFailed {
        field: "migration_backup".into(),
        code: ValidationCode::InvalidValue,
    })
}
