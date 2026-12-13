use crate::{
    invalid_path, io_failure, lock_unpoisoned, parent_path, read_bounded, read_io, write_io,
};
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind, IoOperation},
    wsl_config::WslConfigDocument,
};

#[cfg(not(windows))]
use std::fs::File;

#[cfg(windows)]
mod windows;

pub(crate) const MAX_BYTES: u64 = 1024 * 1024;
pub(crate) static WRITE_LOCK: Mutex<()> = Mutex::new(());

pub struct WslConfigFile {
    path: PathBuf,
    backups: PathBuf,
}

impl WslConfigFile {
    pub fn new(path: PathBuf, backups: PathBuf) -> Self {
        Self { path, backups }
    }

    pub fn load(&self) -> DomainResult<Option<WslConfigDocument>> {
        let _parent = pin_parent(&self.path)?;
        read_document(&self.path)
    }

    pub fn set_install_location(
        &self,
        root: &Path,
        expected: Option<[u8; 32]>,
    ) -> DomainResult<()> {
        let _lock = lock_unpoisoned(&WRITE_LOCK);
        let _parent = pin_parent(&self.path)?;
        let original = read_document(&self.path)?;
        let verify_fingerprint = || -> DomainResult<()> {
            if read_document(&self.path)?
                .as_ref()
                .map(WslConfigDocument::fingerprint)
                != expected
            {
                Err(DomainError::new(ErrorKind::ConfigConflict))
            } else {
                Ok(())
            }
        };
        if original.as_ref().map(WslConfigDocument::fingerprint) != expected {
            return Err(DomainError::new(ErrorKind::ConfigConflict));
        }
        let document = original
            .as_ref()
            .cloned()
            .unwrap_or(WslConfigDocument::from_bytes(Vec::new())?);
        let bytes = document.with_install_location(root)?;
        if bytes == document.bytes() {
            return Ok(());
        }
        let replacement = StagedFile::write(self.path.parent().unwrap(), &bytes)?;
        verify_fingerprint()?;
        if let Some(original) = original {
            let _backups = pin_backups(&self.backups)?;
            for index in 1..=5 {
                let _ = read_document(&self.backups.join(format!("{index}.bak")))?;
            }
            let backup = StagedFile::write(&self.backups, original.bytes())?;
            for index in (1..5).rev() {
                let source = self.backups.join(format!("{index}.bak"));
                if source
                    .try_exists()
                    .map_err(|error| read_io(&source, error))?
                {
                    move_file(
                        &source,
                        &self.backups.join(format!("{}.bak", index + 1)),
                        true,
                    )?;
                }
            }
            move_file(&backup.path, &self.backups.join("1.bak"), true)?;
        }
        verify_fingerprint()?;
        replace_config(&self.path, &replacement.path, expected.is_some())
    }
}

pub(crate) struct StagedFile {
    pub(crate) path: PathBuf,
}

impl StagedFile {
    pub(crate) fn write(parent: &Path, bytes: &[u8]) -> DomainResult<Self> {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| DomainError::new(ErrorKind::CommandFailed))?
            .as_nanos();
        let path = parent.join(format!(
            ".wsldesktop-{}-{nonce}-{}.tmp",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| write_io(&path, error))?;
        let staged = Self { path };
        file.write_all(bytes)
            .map_err(|error| write_io(&staged.path, error))?;
        file.sync_all()
            .map_err(|error| io_failure(IoOperation::Flush, &staged.path, error))?;
        Ok(staged)
    }
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub(crate) fn read_document(path: &Path) -> DomainResult<Option<WslConfigDocument>> {
    let mut file = match open_file(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(read_io(path, error)),
    };
    let metadata = file.metadata().map_err(|error| read_io(path, error))?;
    if !metadata.is_file() || is_reparse(&metadata) {
        return Err(invalid_path(path));
    }
    let bytes = read_bounded(&mut file, MAX_BYTES as usize, path)?;
    WslConfigDocument::from_bytes(bytes).map(Some)
}

#[cfg(windows)]
pub(crate) use windows::{is_reparse, move_file, open_file, replace_config};

#[cfg(windows)]
pub(crate) fn pin_parent(path: &Path) -> DomainResult<crate::elevated::PinnedDirectory> {
    crate::elevated::PinnedDirectory::open(parent_path(path)?, false)
}

#[cfg(windows)]
pub(crate) fn pin_backups(path: &Path) -> DomainResult<crate::elevated::PinnedDirectory> {
    let pinned = crate::elevated::PinnedDirectory::open(path, true)?;
    pinned.secure()?;
    Ok(pinned)
}

#[cfg(not(windows))]
pub(crate) fn pin_parent(path: &Path) -> DomainResult<()> {
    for ancestor in parent_path(path)?.ancestors() {
        let metadata = fs::symlink_metadata(ancestor).map_err(|error| read_io(ancestor, error))?;
        if !metadata.is_dir() || metadata.is_symlink() {
            return Err(invalid_path(ancestor));
        }
    }
    Ok(())
}

#[cfg(not(windows))]
pub(crate) fn pin_backups(path: &Path) -> DomainResult<()> {
    fs::create_dir_all(path)
        .map_err(|error| io_failure(IoOperation::CreateDirectory, path, error))?;
    pin_parent(&path.join("1.bak"))
}

#[cfg(not(windows))]
pub(crate) fn open_file(path: &Path) -> io::Result<File> {
    if fs::symlink_metadata(path)?.is_symlink() {
        return Err(io::Error::other("symlink"));
    }
    File::open(path)
}

#[cfg(not(windows))]
pub(crate) fn is_reparse(metadata: &fs::Metadata) -> bool {
    metadata.is_symlink()
}

#[cfg(not(windows))]
pub(crate) fn move_file(source: &Path, target: &Path, replace: bool) -> DomainResult<()> {
    if replace {
        fs::rename(source, target)
    } else {
        fs::hard_link(source, target).and_then(|()| fs::remove_file(source))
    }
    .map_err(|error| io_failure(IoOperation::Replace, target, error))
}

#[cfg(not(windows))]
pub(crate) fn replace_config(target: &Path, source: &Path, exists: bool) -> DomainResult<()> {
    if exists {
        let permissions = fs::metadata(target)
            .map_err(|error| read_io(target, error))?
            .permissions();
        fs::set_permissions(source, permissions).map_err(|error| write_io(source, error))?;
    }
    move_file(source, target, exists)
}
