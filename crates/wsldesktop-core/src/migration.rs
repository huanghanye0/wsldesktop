use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::{DomainError, DomainResult, ErrorKind, ValidationCode};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct MigrationId(String);

impl MigrationId {
    pub fn new(value: impl Into<String>) -> DomainResult<Self> {
        let value = value.into();
        let upper = value.to_ascii_uppercase();
        let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (upper.len() == 4
                && (upper.starts_with("COM") || upper.starts_with("LPT"))
                && matches!(upper.as_bytes()[3], b'1'..=b'9'));
        if value.is_empty()
            || value.len() > 128
            || reserved
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err(DomainError::new(ErrorKind::InvalidIdentifier { value }));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for MigrationId {
    type Error = DomainError;
    fn try_from(value: String) -> DomainResult<Self> {
        Self::new(value)
    }
}

impl From<MigrationId> for String {
    fn from(id: MigrationId) -> Self {
        id.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MigrationStage {
    Prepared,
    Exporting,
    Unregistering,
    Importing,
    RestoringMetadata,
    Verifying,
    Completed,
    NeedsManualIntervention,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WslVersion {
    Wsl1,
    Wsl2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MigrationEngine {
    Native,
    ExportImport,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MigrationRecoveryPlan {
    ExportBackup,
    ImportTarget,
    RestoreMetadata,
    VerifyTarget,
    MoveSource,
    Completed,
    NeedsManualIntervention,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MigrationSpacePlan {
    target_bytes: u64,
    staging_bytes: u64,
}

impl MigrationSpacePlan {
    pub fn new(
        engine: MigrationEngine,
        source_bytes: u64,
        same_volume: bool,
        separate_staging: bool,
    ) -> Self {
        let single_copy = source_bytes.saturating_add(source_bytes.div_ceil(10));
        let (target_bytes, staging_bytes) = match engine {
            MigrationEngine::Native if same_volume => (0, 0),
            MigrationEngine::Native => (single_copy, 0),
            MigrationEngine::ExportImport if separate_staging => (single_copy, single_copy),
            MigrationEngine::ExportImport => (
                source_bytes
                    .saturating_mul(2)
                    .saturating_add(source_bytes.div_ceil(5)),
                0,
            ),
        };
        Self {
            target_bytes,
            staging_bytes,
        }
    }
    pub fn target_bytes(self) -> u64 {
        self.target_bytes
    }
    pub fn staging_bytes(self) -> u64 {
        self.staging_bytes
    }
    pub fn check(self, target_available: u64, staging_available: u64) -> DomainResult<()> {
        for (required_bytes, available_bytes) in [
            (self.target_bytes, target_available),
            (self.staging_bytes, staging_available),
        ] {
            if available_bytes < required_bytes {
                return Err(DomainError::new(ErrorKind::DiskSpaceInsufficient {
                    required_bytes,
                    available_bytes,
                }));
            }
        }
        Ok(())
    }
}

impl MigrationEngine {
    pub fn select(version: WslVersion, capabilities: crate::wsl::WslCapabilities) -> Self {
        if version == WslVersion::Wsl2 && capabilities.has_native_move() {
            Self::Native
        } else {
            Self::ExportImport
        }
    }
}

pub fn validate_staging_location(
    staging: &std::path::Path,
    target: &std::path::Path,
    registered: &[crate::ports::WslDistro],
) -> DomainResult<()> {
    crate::wsl_config::validate_location(staging)?;
    let staging = crate::wsl_lifecycle::normalized_path(staging);
    if std::iter::once(target)
        .chain(registered.iter().filter_map(|row| row.base_path.as_deref()))
        .any(|path| {
            let protected = crate::wsl_lifecycle::normalized_path(path);
            staging == protected || staging.starts_with(&format!("{protected}\\"))
        })
    {
        return Err(DomainError::new(ErrorKind::ValidationFailed {
            field: "migration_staging".into(),
            code: ValidationCode::PathOverlap,
        }));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationBackup {
    path: PathBuf,
    sha256: [u8; 32],
    bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MigrationUser {
    uid: u32,
    configured_default_user: bool,
}

impl MigrationUser {
    pub fn new(uid: u32, configured_default_user: bool) -> Self {
        Self {
            uid,
            configured_default_user,
        }
    }
    pub fn uid(self) -> u32 {
        self.uid
    }
    pub fn has_configured_default_user(self) -> bool {
        self.configured_default_user
    }
    pub fn from_config(uid: u32, config: &str) -> Self {
        let mut user_section = false;
        let mut configured = false;
        for line in config.lines() {
            let line = line
                .trim_start_matches('\u{feff}')
                .split('#')
                .next()
                .unwrap_or_default()
                .trim();
            if let Some(section) = line
                .strip_prefix('[')
                .and_then(|line| line.strip_suffix(']'))
            {
                user_section = section.trim().eq_ignore_ascii_case("user");
            } else if user_section
                && let Some((key, value)) = line.split_once('=')
                && key.trim().eq_ignore_ascii_case("default")
            {
                configured = !value.trim().trim_matches('"').is_empty();
                break;
            }
        }
        Self::new(uid, configured)
    }
}

impl MigrationBackup {
    pub fn new(path: PathBuf, sha256: [u8; 32], bytes: u64) -> DomainResult<Self> {
        crate::wsl_config::validate_location(&path)?;
        if bytes == 0 {
            return Err(invalid_migration());
        }
        Ok(Self {
            path,
            sha256,
            bytes,
        })
    }
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }
    pub fn sha256(&self) -> [u8; 32] {
        self.sha256
    }
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct DistroMetadata {
    pub version: WslVersion,
    pub default_uid: u32,
    pub flags: u32,
    pub is_default: bool,
    pub was_running: bool,
}

impl DistroMetadata {
    pub fn new(version: WslVersion) -> Self {
        Self {
            version,
            default_uid: 0,
            flags: 0,
            is_default: false,
            was_running: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct MigrationTransaction {
    pub id: MigrationId,
    pub distro_name: String,
    pub stage: MigrationStage,
    pub source_path: PathBuf,
    pub target_path: PathBuf,
    pub staging_archive: Option<PathBuf>,
    pub original_metadata: DistroMetadata,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_version: Option<WslVersion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_registry_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    engine: Option<MigrationEngine>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    backup: Option<MigrationBackup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expected_uid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    verified_uid: Option<u32>,
    #[serde(default)]
    target_stopped: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failed_stage: Option<MigrationStage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target_registry_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    retained_backups: Vec<MigrationBackup>,
    #[serde(default)]
    configured_default_user: bool,
    #[serde(default)]
    rollback: bool,
    #[serde(default)]
    finalization_pending: bool,
}

impl MigrationTransaction {
    pub fn new(
        id: MigrationId,
        distro_name: impl Into<String>,
        source_path: impl Into<PathBuf>,
        target_path: impl Into<PathBuf>,
        original_metadata: DistroMetadata,
    ) -> Self {
        Self {
            id,
            distro_name: distro_name.into(),
            stage: MigrationStage::Prepared,
            source_path: source_path.into(),
            target_path: target_path.into(),
            staging_archive: None,
            original_metadata,
            target_name: None,
            target_version: None,
            source_registry_id: None,
            engine: None,
            backup: None,
            expected_uid: None,
            verified_uid: None,
            target_stopped: false,
            failed_stage: None,
            target_registry_id: None,
            retained_backups: Vec::new(),
            configured_default_user: false,
            rollback: false,
            finalization_pending: false,
        }
    }
    pub fn with_engine(mut self, engine: MigrationEngine) -> Self {
        self.engine = Some(engine);
        self
    }
    pub fn engine(&self) -> MigrationEngine {
        self.engine.unwrap_or(MigrationEngine::ExportImport)
    }
    pub fn recorded_engine(&self) -> Option<MigrationEngine> {
        self.engine
    }
    pub fn retained_backups(&self) -> &[MigrationBackup] {
        &self.retained_backups
    }
    pub fn is_rollback(&self) -> bool {
        self.rollback
    }
    pub fn is_finalization_pending(&self) -> bool {
        self.finalization_pending
    }
    pub fn prepare_finalization(&mut self) -> DomainResult<()> {
        if !self.is_backup_removable() {
            return Err(invalid_migration());
        }
        self.stage = MigrationStage::Verifying;
        self.finalization_pending = true;
        self.verified_uid = None;
        self.target_stopped = false;
        Ok(())
    }
    pub fn prepare_rollback(
        &mut self,
        registered: &[crate::ports::WslDistro],
        backup_valid: bool,
    ) -> DomainResult<()> {
        use crate::wsl_lifecycle::normalized_path;
        if self.stage == MigrationStage::Completed || self.rollback || self.finalization_pending {
            return Err(invalid_migration());
        }
        let original_name = self.distro_name.clone();
        let original_path = self.source_path.clone();
        let original_version = self.original_metadata.version;
        let source = registered
            .iter()
            .find(|row| row.name.eq_ignore_ascii_case(&original_name));
        if source.is_some_and(|row| {
            row.registry_id == self.source_registry_id
                && row.version == original_version
                && !row.is_managed
                && !row.is_orphaned
                && row
                    .base_path
                    .as_ref()
                    .is_some_and(|path| normalized_path(path) == normalized_path(&original_path))
        }) {
            self.target_path = original_path;
            self.target_name = Some(original_name);
            self.target_version = Some(original_version);
            self.engine = Some(MigrationEngine::Native);
            self.stage = MigrationStage::Verifying;
        } else if let Some(target) = registered
            .iter()
            .find(|row| row.name.eq_ignore_ascii_case(self.destination_name()))
        {
            let expected_id = if self.engine() == MigrationEngine::Native {
                self.source_registry_id.as_deref()
            } else {
                self.target_registry_id()
            };
            if target.is_managed
                || target.is_orphaned
                || target.version != self.destination_version()
                || !target
                    .base_path
                    .as_ref()
                    .is_some_and(|path| normalized_path(path) == normalized_path(&self.target_path))
                || expected_id.is_some_and(|id| target.registry_id.as_deref() != Some(id))
                || expected_id.is_none()
                || target.registry_id.is_none()
                || self.engine() == MigrationEngine::ExportImport
                    && (!backup_valid || !self.has_confirmed_backup())
                || !target.name.eq_ignore_ascii_case(&original_name) && source.is_some()
            {
                return Err(invalid_migration());
            }
            self.source_path = self.target_path.clone();
            self.source_registry_id = target.registry_id.clone();
            self.distro_name = target.name.clone();
            self.original_metadata.version = target.version;
            self.target_path = original_path;
            self.target_name = Some(original_name);
            self.target_version = Some(original_version);
            self.stage = MigrationStage::Prepared;
        } else {
            if source.is_some() || !backup_valid || !self.has_confirmed_backup() {
                return Err(invalid_migration());
            }
            self.target_path = original_path;
            self.target_name = Some(original_name);
            self.target_version = Some(original_version);
            self.stage = MigrationStage::Importing;
        }
        self.rollback = true;
        self.target_registry_id = None;
        self.verified_uid = None;
        self.target_stopped = false;
        self.failed_stage = None;
        Ok(())
    }
    pub fn prepare_resume(&mut self, plan: MigrationRecoveryPlan) -> DomainResult<()> {
        use MigrationRecoveryPlan::*;
        if self.stage == MigrationStage::Completed
            || self.finalization_pending && plan != VerifyTarget
        {
            return Err(invalid_migration());
        }
        let stage = match plan {
            ExportBackup if self.engine() == MigrationEngine::ExportImport => {
                MigrationStage::Prepared
            }
            MoveSource if self.engine() == MigrationEngine::Native => MigrationStage::Prepared,
            ImportTarget
                if self.engine() == MigrationEngine::ExportImport
                    && self.has_confirmed_backup() =>
            {
                self.target_registry_id = None;
                MigrationStage::Importing
            }
            RestoreMetadata
                if self.engine() == MigrationEngine::ExportImport
                    && self.has_confirmed_backup() =>
            {
                MigrationStage::RestoringMetadata
            }
            VerifyTarget
                if self.engine() == MigrationEngine::Native
                    || self.has_confirmed_backup()
                    || self.finalization_pending =>
            {
                MigrationStage::Verifying
            }
            _ => return Err(invalid_migration()),
        };
        self.stage = stage;
        self.verified_uid = None;
        self.target_stopped = false;
        self.failed_stage = None;
        Ok(())
    }
    pub fn confirm_existing_backup(&mut self, backup: MigrationBackup) -> DomainResult<()> {
        if self.stage == MigrationStage::Completed
            || self.staging_archive.as_deref() != Some(backup.path())
            || self
                .backup
                .as_ref()
                .is_some_and(|current| current != &backup)
        {
            return Err(invalid_migration());
        }
        self.backup = Some(backup);
        Ok(())
    }
    pub fn target_registry_id(&self) -> Option<&str> {
        self.target_registry_id.as_deref()
    }
    pub fn destination_name(&self) -> &str {
        self.target_name.as_deref().unwrap_or(&self.distro_name)
    }
    pub fn destination_version(&self) -> WslVersion {
        self.target_version
            .unwrap_or(self.original_metadata.version)
    }
    pub fn confirm_imported_target(&mut self, id: String) -> DomainResult<()> {
        if !matches!(
            self.stage,
            MigrationStage::Importing | MigrationStage::RestoringMetadata
        ) || id.is_empty()
            || self
                .target_registry_id
                .as_ref()
                .is_some_and(|current| current != &id)
        {
            return Err(invalid_migration());
        }
        self.target_registry_id = Some(id);
        Ok(())
    }
    pub fn recovery_plan(
        &self,
        registered: &[crate::ports::WslDistro],
        backup_valid: bool,
    ) -> MigrationRecoveryPlan {
        use crate::{ports::DistroState, wsl_lifecycle::normalized_path};
        use MigrationRecoveryPlan::*;
        if self.stage == MigrationStage::Completed {
            return Completed;
        }
        if self.finalization_pending {
            let expected_id = if self.engine() == MigrationEngine::Native {
                self.source_registry_id.as_deref()
            } else {
                self.target_registry_id()
            };
            let target_matches = expected_id.is_some()
                && registered.iter().any(|target| {
                    target.name.eq_ignore_ascii_case(self.destination_name())
                        && target.registry_id.as_deref() == expected_id
                        && target.version == self.destination_version()
                        && !target.is_managed
                        && !target.is_orphaned
                        && matches!(target.state, DistroState::Running | DistroState::Stopped)
                        && target.base_path.as_ref().is_some_and(|path| {
                            normalized_path(path) == normalized_path(&self.target_path)
                        })
                });
            return if target_matches {
                VerifyTarget
            } else {
                NeedsManualIntervention
            };
        }
        let source = registered
            .iter()
            .find(|distro| distro.name.eq_ignore_ascii_case(&self.distro_name));
        let target = registered
            .iter()
            .find(|distro| distro.name.eq_ignore_ascii_case(self.destination_name()));
        let source_identity = |source: &&crate::ports::WslDistro| {
            self.source_registry_id.is_some()
                && source.registry_id == self.source_registry_id
                && source.version == self.original_metadata.version
                && !source.is_managed
                && !source.is_orphaned
        };
        if source.filter(source_identity).is_some_and(|source| {
            source
                .base_path
                .as_ref()
                .is_some_and(|path| normalized_path(path) == normalized_path(&self.target_path))
        }) {
            return VerifyTarget;
        }
        if source.filter(source_identity).is_some_and(|source| {
            source
                .base_path
                .as_ref()
                .is_some_and(|path| normalized_path(path) == normalized_path(&self.source_path))
        }) {
            if !self
                .destination_name()
                .eq_ignore_ascii_case(&self.distro_name)
                && target.is_some()
            {
                return NeedsManualIntervention;
            }
            return if self.engine() == MigrationEngine::Native {
                MoveSource
            } else {
                ExportBackup
            };
        }
        let target = target.filter(|target| {
            !target.is_managed
                && !target.is_orphaned
                && target.version == self.destination_version()
                && matches!(target.state, DistroState::Running | DistroState::Stopped)
                && target
                    .base_path
                    .as_ref()
                    .is_some_and(|path| normalized_path(path) == normalized_path(&self.target_path))
                && self
                    .target_registry_id
                    .as_ref()
                    .is_none_or(|id| target.registry_id.as_ref() == Some(id))
        });
        if target.is_some() {
            if !backup_valid || !self.has_confirmed_backup() || self.target_registry_id.is_none() {
                return NeedsManualIntervention;
            }
            let stage = self.failed_stage.unwrap_or(self.stage);
            if stage == MigrationStage::Verifying {
                return VerifyTarget;
            }
            return RestoreMetadata;
        }
        if source.is_some()
            || registered
                .iter()
                .any(|distro| distro.name.eq_ignore_ascii_case(self.destination_name()))
        {
            return NeedsManualIntervention;
        }
        if backup_valid && self.has_confirmed_backup() {
            ImportTarget
        } else {
            NeedsManualIntervention
        }
    }
    fn has_confirmed_backup(&self) -> bool {
        self.backup.as_ref().is_some_and(|backup| {
            backup.bytes() > 0 && self.staging_archive.as_deref() == Some(backup.path())
        })
    }
    pub fn backup(&self) -> Option<&MigrationBackup> {
        self.backup.as_ref()
    }
    pub fn expected_uid(&self) -> u32 {
        self.expected_uid
            .unwrap_or(self.original_metadata.default_uid)
    }
    pub fn source_has_configured_default_user(&self) -> bool {
        self.configured_default_user
    }
    pub fn set_source_user(&mut self, user: MigrationUser) -> DomainResult<()> {
        self.set_expected_uid(user.uid())?;
        self.configured_default_user = user.has_configured_default_user();
        Ok(())
    }
    pub fn failed_stage(&self) -> Option<MigrationStage> {
        self.failed_stage
    }
    pub fn set_expected_uid(&mut self, uid: u32) -> DomainResult<()> {
        if self.stage != MigrationStage::Prepared {
            return Err(invalid_migration());
        }
        self.expected_uid = Some(uid);
        Ok(())
    }
    pub fn confirm_backup(&mut self, backup: MigrationBackup) -> DomainResult<()> {
        if self.stage != MigrationStage::Exporting
            || self.staging_archive.as_deref() != Some(backup.path())
            || backup.bytes() == 0
        {
            return Err(invalid_migration());
        }
        if let Some(previous) = &self.backup {
            if previous.path() == backup.path() && previous != &backup {
                return Err(invalid_migration());
            }
            if previous.path() != backup.path() {
                self.retained_backups.push(previous.clone());
            }
        }
        self.backup = Some(backup);
        Ok(())
    }
    pub fn confirm_verification(&mut self, uid: u32, stopped: bool) -> DomainResult<()> {
        if self.stage != MigrationStage::Verifying || uid != self.expected_uid() || !stopped {
            return Err(invalid_migration());
        }
        self.verified_uid = Some(uid);
        self.target_stopped = true;
        Ok(())
    }
    pub fn is_backup_removable(&self) -> bool {
        self.stage == MigrationStage::Completed
            && self.verified_uid == Some(self.expected_uid())
            && self.target_stopped
    }
    pub fn advance(&mut self, next: MigrationStage) -> DomainResult<()> {
        if next == self.stage {
            return Ok(());
        }
        let allowed = match (self.stage, next) {
            (MigrationStage::Prepared, MigrationStage::Exporting) => {
                self.engine() == MigrationEngine::ExportImport
            }
            (MigrationStage::Prepared, MigrationStage::Importing) => {
                self.engine() == MigrationEngine::Native
            }
            (MigrationStage::Exporting, MigrationStage::Unregistering)
            | (MigrationStage::Unregistering, MigrationStage::Importing) => {
                self.has_confirmed_backup()
            }
            (MigrationStage::Importing, MigrationStage::RestoringMetadata)
            | (MigrationStage::RestoringMetadata, MigrationStage::Verifying) => true,
            (MigrationStage::Importing, MigrationStage::Verifying) => {
                self.engine() == MigrationEngine::Native
            }
            (MigrationStage::Verifying, MigrationStage::Completed) => {
                self.verified_uid == Some(self.expected_uid()) && self.target_stopped
            }
            _ => false,
        };
        if !allowed {
            return Err(invalid_migration());
        }
        self.stage = next;
        Ok(())
    }
    pub fn fail(&mut self) {
        if self.stage != MigrationStage::NeedsManualIntervention {
            self.failed_stage = Some(self.stage);
            self.stage = MigrationStage::NeedsManualIntervention;
        }
    }
}

fn invalid_migration() -> DomainError {
    DomainError::new(ErrorKind::ValidationFailed {
        field: "migration".into(),
        code: ValidationCode::InvalidValue,
    })
}
