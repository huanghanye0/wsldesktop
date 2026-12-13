use crate::{
    invalid_path, lock_unpoisoned, parent_path, read_io, unsupported, write_io,
    wsl_config::{
        StagedFile, WRITE_LOCK, move_file, pin_backups, pin_parent, read_document, replace_config,
    },
};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
use wsldesktop_core::{
    configuration::{
        ConfigBackup, ConfigBackupId, ConfigFormat, ConfigSnapshot, expired_config_backups,
    },
    error::{DomainError, DomainResult, ErrorKind},
};

pub struct ConfigFile {
    path: PathBuf,
    backups: ConfigBackups,
    format: ConfigFormat,
}

impl ConfigFile {
    pub fn new(path: PathBuf, backups: PathBuf, format: ConfigFormat) -> Self {
        Self {
            path,
            backups: ConfigBackups::new(backups, format),
            format,
        }
    }
    pub fn load(&self) -> DomainResult<ConfigSnapshot> {
        let mut candidate = self.path.as_path();
        loop {
            let parent = parent_path(candidate).map_err(|_| invalid_path(&self.path))?;
            match fs::symlink_metadata(parent) {
                Ok(_) => {
                    let _parent = pin_parent(candidate)?;
                    return load(&self.path, self.format);
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => candidate = parent,
                Err(error) => return Err(read_io(parent, error)),
            }
        }
    }
    pub fn save(&self, expected: &ConfigSnapshot, bytes: &[u8]) -> DomainResult<ConfigSnapshot> {
        if bytes.len() as u64 > crate::wsl_config::MAX_BYTES {
            return Err(DomainError::new(ErrorKind::SerializationFailed));
        }
        let saved = ConfigSnapshot::from_bytes(self.format, Some(bytes.to_vec()))?;
        expected.document().validate_replacement(saved.document())?;
        self.replace_snapshot(expected, saved)
    }
    pub fn save_source(
        &self,
        expected: &ConfigSnapshot,
        bytes: &[u8],
        approval: &wsldesktop_core::configuration::ConfigSourceApproval,
    ) -> DomainResult<ConfigSnapshot> {
        if self.format != ConfigFormat::WslcSettings {
            return unsupported();
        }
        if bytes.len() as u64 > crate::wsl_config::MAX_BYTES {
            return Err(DomainError::new(ErrorKind::SerializationFailed));
        }
        if !approval.matches_source(bytes) {
            return Err(DomainError::new(ErrorKind::ConfirmationRequired));
        }
        let saved = ConfigSnapshot::from_bytes(self.format, Some(bytes.to_vec()))?;
        if let wsldesktop_core::configuration::ConfigDocument::WslcSettings(document) =
            saved.document()
        {
            document.validate_values()?;
        }
        self.replace_snapshot(expected, saved)
    }
    fn replace_snapshot(
        &self,
        expected: &ConfigSnapshot,
        saved: ConfigSnapshot,
    ) -> DomainResult<ConfigSnapshot> {
        let bytes = saved
            .bytes()
            .ok_or_else(|| DomainError::new(ErrorKind::ConfigConflict))?;
        let _lock = lock_unpoisoned(&WRITE_LOCK);
        if expected.document().format() != self.format {
            return unsupported();
        }
        let original = self.load()?;
        if original.fingerprint() != expected.fingerprint() {
            return Err(DomainError::new(ErrorKind::ConfigConflict));
        }
        if original.bytes() == saved.bytes() {
            return Ok(original);
        }
        let _parent = prepare_parent(&self.path)?;
        let replacement = StagedFile::write(self.path.parent().unwrap(), bytes)?;
        let verify_unchanged = || -> DomainResult<()> {
            if load(&self.path, self.format)?.fingerprint() != expected.fingerprint() {
                Err(DomainError::new(ErrorKind::ConfigConflict))
            } else {
                Ok(())
            }
        };
        verify_unchanged()?;
        if let Some(original) = original.bytes() {
            self.backups.record_unlocked(original)?;
        }
        verify_unchanged()?;
        replace_config(
            &self.path,
            &replacement.path,
            expected.fingerprint().is_some(),
        )?;
        Ok(saved)
    }
    pub fn backups(&self) -> DomainResult<Vec<ConfigBackup>> {
        self.backups.list()
    }
    pub fn preview_backup(&self, backup: &ConfigBackup) -> DomainResult<ConfigSnapshot> {
        self.backups.preview(backup)
    }
    pub fn restore(
        &self,
        expected: &ConfigSnapshot,
        backup: &ConfigBackup,
    ) -> DomainResult<ConfigSnapshot> {
        let snapshot = self.backups.preview(backup)?;
        self.replace_snapshot(expected, snapshot)
    }
}

pub struct ConfigBackups {
    path: PathBuf,
    format: ConfigFormat,
}

impl ConfigBackups {
    pub fn new(path: PathBuf, format: ConfigFormat) -> Self {
        Self { path, format }
    }
    pub fn record(&self, bytes: &[u8]) -> DomainResult<ConfigBackup> {
        let _lock = lock_unpoisoned(&WRITE_LOCK);
        self.record_unlocked(bytes)
    }
    fn record_unlocked(&self, bytes: &[u8]) -> DomainResult<ConfigBackup> {
        if bytes.len() as u64 > crate::wsl_config::MAX_BYTES {
            return Err(DomainError::new(ErrorKind::SerializationFailed));
        }
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let snapshot = ConfigSnapshot::from_source_bytes(self.format, Some(bytes.to_vec()))?;
        let _directory = pin_backups(&self.path)?;
        let existing = self.list_unlocked()?;
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| DomainError::new(ErrorKind::CommandFailed))?
            .as_nanos();
        let id = ConfigBackupId::new(timestamp, SEQUENCE.fetch_add(1, Ordering::Relaxed));
        let staged = StagedFile::write(&self.path, bytes)?;
        move_file(&staged.path, &self.path.join(id.file_name()), false)?;
        let backup = ConfigBackup::new(id, bytes.len() as u64, snapshot.fingerprint().unwrap());
        let mut backups = existing;
        backups.push(backup.clone());
        for id in expired_config_backups(&backups) {
            let path = self.path.join(id.file_name());
            let _ = read_document(&path)?.ok_or_else(|| invalid_path(&path))?;
            fs::remove_file(&path).map_err(|e| write_io(&path, e))?;
        }
        Ok(backup)
    }
    pub fn list(&self) -> DomainResult<Vec<ConfigBackup>> {
        let _lock = lock_unpoisoned(&WRITE_LOCK);
        if !self.path.try_exists().map_err(|e| read_io(&self.path, e))? {
            return Ok(Vec::new());
        }
        let _directory = pin_readonly_directory(&self.path)?;
        self.list_unlocked()
    }
    fn list_unlocked(&self) -> DomainResult<Vec<ConfigBackup>> {
        let mut backups = Vec::new();
        for entry in fs::read_dir(&self.path).map_err(|e| read_io(&self.path, e))? {
            let entry = entry.map_err(|e| read_io(&self.path, e))?;
            let Ok(id) = ConfigBackupId::parse(&entry.file_name().to_string_lossy()) else {
                continue;
            };
            if let Some(document) = read_document(&entry.path())? {
                backups.push(ConfigBackup::new(
                    id,
                    document.bytes().len() as u64,
                    document.fingerprint(),
                ));
            }
        }
        backups.sort_unstable_by_key(|backup| std::cmp::Reverse(backup.id()));
        Ok(backups)
    }
    pub fn preview(&self, backup: &ConfigBackup) -> DomainResult<ConfigSnapshot> {
        let _lock = lock_unpoisoned(&WRITE_LOCK);
        let _directory = pin_readonly_directory(&self.path)?;
        let snapshot = load(&self.path.join(backup.id().file_name()), self.format)?;
        if snapshot.fingerprint() != Some(backup.fingerprint()) {
            return Err(DomainError::new(ErrorKind::ConfigConflict));
        }
        Ok(snapshot)
    }
}

fn load(path: &Path, format: ConfigFormat) -> DomainResult<ConfigSnapshot> {
    ConfigSnapshot::from_source_bytes(
        format,
        read_document(path)?.map(|document| document.bytes().to_vec()),
    )
}

#[cfg(windows)]
fn pin_readonly_directory(path: &Path) -> DomainResult<crate::elevated::PinnedDirectory> {
    crate::elevated::PinnedDirectory::open(path, false)
}
#[cfg(not(windows))]
fn pin_readonly_directory(path: &Path) -> DomainResult<()> {
    pin_parent(&path.join("index"))
}

#[cfg(windows)]
fn prepare_parent(path: &Path) -> DomainResult<crate::elevated::PinnedDirectory> {
    crate::elevated::PinnedDirectory::open(parent_path(path)?, true)
}
#[cfg(not(windows))]
fn prepare_parent(path: &Path) -> DomainResult<()> {
    let parent = parent_path(path)?;
    fs::create_dir_all(parent).map_err(|error| {
        crate::io_failure(
            wsldesktop_core::error::IoOperation::CreateDirectory,
            parent,
            error,
        )
    })?;
    pin_parent(path)
}
