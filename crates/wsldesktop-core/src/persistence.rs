use std::{
    ffi::OsString,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    app_data_dir::AppDataDir,
    error::{DomainError, DomainResult, ErrorKind, IoOperation},
    migration::{MigrationId, MigrationTransaction},
    settings::{AppSettings, WindowState},
    task::TaskHistory,
};

pub const SCHEMA_VERSION: u32 = 1;
static FILE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PersistenceWarning {
    CorruptDocument {
        path: PathBuf,
        quarantined_path: PathBuf,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadOutcome<T> {
    value: T,
    warning: Option<PersistenceWarning>,
}

impl<T> LoadOutcome<T> {
    pub fn value(&self) -> &T {
        &self.value
    }
    pub fn warning(&self) -> Option<&PersistenceWarning> {
        self.warning.as_ref()
    }
    pub fn into_parts(self) -> (T, Option<PersistenceWarning>) {
        (self.value, self.warning)
    }
}

#[derive(Clone, Debug)]
pub struct JsonStore {
    root: AppDataDir,
    io_lock: Arc<Mutex<()>>,
}

#[derive(Clone, Debug, Default)]
pub struct MigrationJournal {
    transactions: Vec<MigrationTransaction>,
    warnings: Vec<PersistenceWarning>,
}

impl MigrationJournal {
    pub fn transactions(&self) -> &[MigrationTransaction] {
        &self.transactions
    }
    pub fn warnings(&self) -> &[PersistenceWarning] {
        &self.warnings
    }
}

#[derive(Serialize, Deserialize)]
struct Versioned<T> {
    schema_version: u32,
    #[serde(flatten)]
    document: T,
}

impl JsonStore {
    pub fn new(root: AppDataDir) -> Self {
        Self {
            root,
            io_lock: Arc::new(Mutex::new(())),
        }
    }
    pub fn root(&self) -> &AppDataDir {
        &self.root
    }

    pub fn save_settings(&self, settings: &AppSettings) -> DomainResult<()> {
        self.save("settings.json", settings)
    }
    pub fn load_settings(&self, defaults: &AppSettings) -> DomainResult<LoadOutcome<AppSettings>> {
        let mut loaded = self.load("settings.json", defaults.clone(), |_| true)?;
        if loaded.value.default_install_location.is_none() {
            loaded.value.default_install_location = defaults.default_install_location.clone();
        }
        Ok(loaded)
    }
    pub fn save_window_state(&self, state: &WindowState) -> DomainResult<()> {
        self.save("window-state.json", state)
    }
    pub fn load_window_state(&self) -> DomainResult<LoadOutcome<WindowState>> {
        self.load("window-state.json", WindowState::default(), |_| true)
    }
    pub fn save_task_history(&self, history: &TaskHistory) -> DomainResult<()> {
        self.save("tasks-history.json", history)
    }
    pub fn load_task_history(&self) -> DomainResult<LoadOutcome<TaskHistory>> {
        self.load("tasks-history.json", TaskHistory::default(), |_| true)
    }
    pub fn save_migration(&self, transaction: &MigrationTransaction) -> DomainResult<()> {
        self.save(
            format!("migrations/{}.json", transaction.id.as_str()),
            transaction,
        )
    }
    pub fn archive_migration(&self, transaction: &MigrationTransaction) -> DomainResult<()> {
        if !transaction.is_backup_removable() {
            return Err(DomainError::new(ErrorKind::SerializationFailed));
        }
        self.save(
            format!("migrations/archive/{}.json", transaction.id.as_str()),
            transaction,
        )?;
        let path = self
            .root
            .path()
            .join(format!("migrations/{}.json", transaction.id.as_str()));
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(DomainError::io(IoOperation::Write, &path, &error)),
        }
    }
    pub fn load_migration(
        &self,
        id: &MigrationId,
    ) -> DomainResult<LoadOutcome<Option<MigrationTransaction>>> {
        let active = self.load(
            format!("migrations/{}.json", id.as_str()),
            None,
            |transaction: &Option<MigrationTransaction>| {
                transaction
                    .as_ref()
                    .is_some_and(|transaction| transaction.id == *id)
            },
        )?;
        if active.value().is_none() && active.warning().is_none() {
            self.load(
                format!("migrations/archive/{}.json", id.as_str()),
                None,
                |transaction: &Option<MigrationTransaction>| {
                    transaction.as_ref().is_some_and(|transaction| {
                        transaction.id == *id && transaction.is_backup_removable()
                    })
                },
            )
        } else {
            Ok(active)
        }
    }

    pub fn load_migrations(&self) -> DomainResult<MigrationJournal> {
        let directory = self.root.path().join("migrations");
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(MigrationJournal::default());
            }
            Err(error) => return Err(DomainError::io(IoOperation::Read, &directory, &error)),
        };
        let mut result = MigrationJournal::default();
        for entry in entries {
            let entry =
                entry.map_err(|error| DomainError::io(IoOperation::Read, &directory, &error))?;
            let path = entry.path();
            if !entry
                .file_type()
                .map_err(|error| DomainError::io(IoOperation::Read, &path, &error))?
                .is_file()
            {
                continue;
            }
            if let Some((id, _)) = path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.split_once(".json.corrupt."))
                && let Ok(id) = MigrationId::new(id)
            {
                result.warnings.push(PersistenceWarning::CorruptDocument {
                    path: directory.join(format!("{}.json", id.as_str())),
                    quarantined_path: path,
                });
                continue;
            }
            if !path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
            {
                continue;
            }
            let Some(id) = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .and_then(|stem| MigrationId::new(stem).ok())
            else {
                continue;
            };
            let (transaction, warning) = self.load_migration(&id)?.into_parts();
            if let Some(transaction) = transaction {
                result.transactions.push(transaction);
            }
            if let Some(warning) = warning {
                result.warnings.push(warning);
            }
        }
        result
            .transactions
            .sort_by(|left, right| left.id.as_str().cmp(right.id.as_str()));
        Ok(result)
    }

    fn save<T: Serialize>(
        &self,
        relative_path: impl AsRef<Path>,
        document: &T,
    ) -> DomainResult<()> {
        let _guard = self
            .io_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let path = self.root.path().join(relative_path);
        let parent = path
            .parent()
            .expect("stored documents have a parent directory");
        let bytes = serde_json::to_vec_pretty(&Versioned {
            schema_version: SCHEMA_VERSION,
            document,
        })
        .map_err(|_| DomainError::new(ErrorKind::SerializationFailed))?;
        fs::create_dir_all(parent)
            .map_err(|error| DomainError::io(IoOperation::CreateDirectory, parent, &error))?;
        let temporary_path = sibling_name(&path, "tmp");
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary_path)
            .map_err(|error| DomainError::io(IoOperation::Write, &temporary_path, &error))?;
        let mut temporary = TemporaryFile {
            path: temporary_path,
            armed: true,
        };
        file.write_all(&bytes)
            .map_err(|error| DomainError::io(IoOperation::Write, &temporary.path, &error))?;
        file.sync_all()
            .map_err(|error| DomainError::io(IoOperation::Flush, &temporary.path, &error))?;
        drop(file);
        fs::rename(&temporary.path, &path)
            .map_err(|error| DomainError::io(IoOperation::Replace, &path, &error))?;
        temporary.armed = false;
        sync_directory(parent)?;
        Ok(())
    }

    fn load<T: DeserializeOwned>(
        &self,
        relative_path: impl AsRef<Path>,
        defaults: T,
        validate: impl Fn(&T) -> bool,
    ) -> DomainResult<LoadOutcome<T>> {
        let _guard = self
            .io_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let path = self.root.path().join(relative_path);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(LoadOutcome {
                    value: defaults,
                    warning: None,
                });
            }
            Err(error) => return Err(DomainError::io(IoOperation::Read, &path, &error)),
        };
        if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes)
            && let Some(version) = value
                .get("schema_version")
                .and_then(serde_json::Value::as_u64)
        {
            if version != u64::from(SCHEMA_VERSION) {
                return Err(DomainError::new(ErrorKind::UnsupportedSchema {
                    found: version,
                    supported: SCHEMA_VERSION,
                }));
            }
            if let Ok(decoded) = serde_json::from_value::<Versioned<T>>(value)
                && validate(&decoded.document)
            {
                return Ok(LoadOutcome {
                    value: decoded.document,
                    warning: None,
                });
            }
        }
        let quarantined_path = sibling_name(&path, "corrupt");
        fs::rename(&path, &quarantined_path)
            .map_err(|error| DomainError::io(IoOperation::Quarantine, &path, &error))?;
        sync_directory(
            path.parent()
                .expect("stored documents have a parent directory"),
        )?;
        Ok(LoadOutcome {
            value: defaults,
            warning: Some(PersistenceWarning::CorruptDocument {
                path,
                quarantined_path,
            }),
        })
    }
}

fn sibling_name(path: &Path, kind: &str) -> PathBuf {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let sequence = FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let mut name = OsString::from(path.file_name().expect("stored documents have a file name"));
    name.push(format!(
        ".{kind}.{timestamp}-{}-{sequence}",
        std::process::id()
    ));
    path.with_file_name(name)
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> DomainResult<()> {
    fs::File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| DomainError::io(IoOperation::Flush, path, &error))
}

#[cfg(not(unix))]
fn sync_directory(_: &Path) -> DomainResult<()> {
    Ok(())
}

struct TemporaryFile {
    path: PathBuf,
    armed: bool,
}

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}
