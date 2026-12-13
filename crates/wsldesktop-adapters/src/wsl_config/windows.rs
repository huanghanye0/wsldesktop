use crate::{
    command::windows::{io_error, wide},
    io_failure,
};
use std::{
    fs::{File, Metadata, OpenOptions},
    io,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};
use windows::{
    Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, MOVEFILE_REPLACE_EXISTING,
        MOVEFILE_WRITE_THROUGH, MoveFileExW, REPLACE_FILE_FLAGS, ReplaceFileW,
    },
    core::PCWSTR,
};
use wsldesktop_core::error::{DomainResult, IoOperation};

pub(crate) fn open_file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(path)
}

pub(crate) fn is_reparse(metadata: &Metadata) -> bool {
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
}

fn wide_path(path: &Path) -> DomainResult<Vec<u16>> {
    wide(path.as_os_str()).map_err(|error| io_failure(IoOperation::Read, path, error))
}

pub(crate) fn move_file(source: &Path, target: &Path, replace: bool) -> DomainResult<()> {
    let source = wide_path(source)?;
    let target_wide = wide_path(target)?;
    let flags = if replace {
        MOVEFILE_WRITE_THROUGH | MOVEFILE_REPLACE_EXISTING
    } else {
        MOVEFILE_WRITE_THROUGH
    };
    unsafe { MoveFileExW(PCWSTR(source.as_ptr()), PCWSTR(target_wide.as_ptr()), flags) }
        .map_err(|error| io_failure(IoOperation::Replace, target, io_error(error)))
}

pub(crate) fn replace_config(target: &Path, source: &Path, exists: bool) -> DomainResult<()> {
    if !exists {
        return move_file(source, target, false);
    }
    let source = wide_path(source)?;
    let target_wide = wide_path(target)?;
    unsafe {
        ReplaceFileW(
            PCWSTR(target_wide.as_ptr()),
            PCWSTR(source.as_ptr()),
            PCWSTR::null(),
            REPLACE_FILE_FLAGS(0),
            None,
            None,
        )
    }
    .map_err(|error| io_failure(IoOperation::Replace, target, io_error(error)))
}
