use crate::{
    check_cancelled, invalid_path, io_failure, read_bounded, read_io, write_io,
    wsl_config::{is_reparse, open_file},
};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
};
use wsldesktop_core::{
    diagnostic_bundle::{DiagnosticArchive, DiagnosticBundle},
    error::{DomainError, DomainResult, ErrorKind, IoOperation},
    ports::CancellationToken,
};
use zip::{ZipWriter, write::SimpleFileOptions};

pub fn append_logs(
    bundle: &mut DiagnosticBundle,
    directory: &Path,
    cancellation: &CancellationToken,
) -> DomainResult<Vec<String>> {
    check_cancelled(cancellation)?;
    if !directory.try_exists().map_err(|e| read_io(directory, e))? {
        return Ok(Vec::new());
    }
    let _pinned = crate::wsl_config::pin_parent(&directory.join("archive.log"))?;
    let (mut normal, mut crashes) = (Vec::new(), Vec::new());
    for item in fs::read_dir(directory).map_err(|e| read_io(directory, e))? {
        check_cancelled(cancellation)?;
        let item = item.map_err(|e| read_io(directory, e))?;
        let name = item.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".log") {
            continue;
        }
        let target = if name.starts_with("app-") {
            &mut normal
        } else if name.starts_with("crash-") {
            &mut crashes
        } else {
            continue;
        };
        let metadata = fs::symlink_metadata(item.path()).map_err(|e| read_io(&item.path(), e))?;
        if metadata.is_file() && !is_reparse(&metadata) {
            target.push((
                metadata.modified().unwrap_or(std::time::UNIX_EPOCH),
                name,
                item.path(),
            ));
        }
    }
    normal.sort_by(|a, b| b.cmp(a));
    crashes.sort_by(|a, b| b.cmp(a));
    let mut omitted = Vec::new();
    let mut selected: Vec<_> = crashes
        .into_iter()
        .take(3)
        .chain(normal.into_iter().take(2))
        .collect();
    selected.sort_by(|a, b| b.cmp(a));
    for (_, name, path) in selected {
        check_cancelled(cancellation)?;
        let limit = if name.starts_with("crash-") {
            1024 * 1024
        } else {
            10 * 1024 * 1024
        };
        let _pinned = crate::wsl_config::pin_parent(&path)?;
        let metadata = fs::symlink_metadata(&path).map_err(|e| read_io(&path, e))?;
        if !metadata.is_file() || is_reparse(&metadata) {
            omitted.push(name);
            continue;
        }
        let mut file = open_file(&path).map_err(|e| read_io(&path, e))?;
        let metadata = file.metadata().map_err(|e| read_io(&path, e))?;
        if !metadata.is_file() || is_reparse(&metadata) {
            omitted.push(name);
            continue;
        }
        let bytes = match read_bounded(&mut file, limit, &path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == &ErrorKind::SerializationFailed => {
                omitted.push(name);
                continue;
            }
            Err(error) => return Err(error),
        };
        bundle.add_text(&format!("logs/{name}"), &String::from_utf8_lossy(&bytes))?;
    }
    Ok(omitted)
}

pub fn write_archive(
    archive: &DiagnosticArchive,
    path: &Path,
    cancellation: &CancellationToken,
) -> DomainResult<()> {
    check_cancelled(cancellation)?;
    let _pinned = crate::wsl_config::pin_parent(path)?;
    if let Ok(metadata) = fs::symlink_metadata(path)
        && (!metadata.is_file() || is_reparse(&metadata))
    {
        return Err(invalid_path(path));
    }
    let staged = crate::wsl_config::StagedFile::write(path.parent().unwrap(), &[])?;
    let file = OpenOptions::new()
        .write(true)
        .open(&staged.path)
        .map_err(|e| write_io(path, e))?;
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for entry in archive.entries() {
        check_cancelled(cancellation)?;
        zip.start_file(entry.name(), options)
            .map_err(|_| DomainError::new(ErrorKind::SerializationFailed))?;
        for chunk in entry.bytes().chunks(64 * 1024) {
            check_cancelled(cancellation)?;
            zip.write_all(chunk).map_err(|e| write_io(path, e))?;
        }
    }
    let file = zip
        .finish()
        .map_err(|_| DomainError::new(ErrorKind::SerializationFailed))?;
    file.sync_all()
        .map_err(|e| io_failure(IoOperation::Flush, path, e))?;
    drop(file);
    check_cancelled(cancellation)?;
    crate::wsl_config::move_file(&staged.path, path, true)
}
