use super::workflow::{
    capabilities, io_error, nonce, ready_snapshot, run_action, same_install_path,
    staging_archive_path,
};
use crate::{
    coordinator::{AppCoordinator, AppStores},
    features::tasks::worker::{TaskJob, TaskReporter},
    services::AppServices,
};
use gpui_kit::{App, Context};
use std::path::{Path, PathBuf};
use wsldesktop_core::{
    app_data_dir::AppDataDir,
    error::{DomainError, DomainResult, ErrorKind, IoOperation},
    migration::{
        DistroMetadata, MigrationEngine, MigrationId, MigrationSpacePlan, MigrationStage,
        MigrationTransaction, validate_staging_location,
    },
    persistence::JsonStore,
    ports::{DistroState, WslAction, WslDistro, WslGateway, WslSnapshot},
    resource_lock::ResourceLock,
    task::{TaskId, TaskKind, TaskOutcome, TaskProgress, TaskState, TaskTarget},
    wsl_install::suggest_name,
    wsl_lifecycle::default_export_format,
};

#[derive(Clone, Debug)]
pub struct MigrationRequest {
    name: String,
    location: PathBuf,
    staging: Option<PathBuf>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ExecutionMode {
    Fresh,
    Resume,
    Rollback,
}

impl MigrationRequest {
    pub fn new(name: impl Into<String>, location: impl Into<PathBuf>) -> Self {
        Self {
            name: name.into(),
            location: location.into(),
            staging: None,
        }
    }
    pub fn with_staging(mut self, path: PathBuf) -> Self {
        self.staging = Some(path);
        self
    }
}

impl AppCoordinator {
    pub fn migrate_wsl(
        &mut self,
        request: MigrationRequest,
        cx: &mut Context<Self>,
    ) -> DomainResult<TaskId> {
        let wsl = self.stores().wsl().read(cx);
        if !wsl.is_migration_available(&request.name) {
            return Err(invalid());
        }
        let source = source_distro(wsl.snapshot(), &request.name)?;
        let caps = wsl.capabilities();
        let engine = MigrationEngine::select(source.version, caps);
        let mut tx = transaction(&source, &request.location, engine)?;
        if engine == MigrationEngine::ExportImport {
            let base = request
                .staging
                .as_deref()
                .unwrap_or(parent(&request.location)?);
            tx.staging_archive = Some(staging_archive_path(
                base,
                tx.id.as_str(),
                source.version,
                caps,
            ));
        }
        self.submit_migration(tx, ExecutionMode::Fresh, cx)
    }

    pub fn resume_wsl_migration(
        &mut self,
        id: &MigrationId,
        cx: &mut Context<Self>,
    ) -> DomainResult<TaskId> {
        let tx = self.find_migration(id, cx).ok_or_else(invalid)?;
        self.submit_migration(tx, ExecutionMode::Resume, cx)
    }

    pub fn rollback_wsl_migration(
        &mut self,
        id: &MigrationId,
        cx: &mut Context<Self>,
    ) -> DomainResult<TaskId> {
        let tx = self
            .find_migration(id, cx)
            .filter(|tx| tx.stage != MigrationStage::Completed)
            .ok_or_else(invalid)?;
        let mode = if tx.is_rollback() {
            ExecutionMode::Resume
        } else {
            ExecutionMode::Rollback
        };
        self.submit_migration(tx, mode, cx)
    }

    fn find_migration(&self, id: &MigrationId, cx: &App) -> Option<MigrationTransaction> {
        self.stores()
            .wsl()
            .read(cx)
            .migrations()
            .iter()
            .find(|tx| tx.id == *id)
            .cloned()
    }

    fn submit_migration(
        &mut self,
        tx: MigrationTransaction,
        mode: ExecutionMode,
        cx: &mut Context<Self>,
    ) -> DomainResult<TaskId> {
        migration_conflict(self.stores(), &tx, cx)?;
        let services = cx.global::<AppServices>();
        let (gateway, data_dir) = (services.wsl().clone(), services.data_dir().clone());
        let request = super::workflow::distro_task(TaskKind::DistroMigration, &tx.distro_name)
            .with_migration_transaction(tx.id.clone())
            .with_locks(migration_locks(&tx));
        let job =
            TaskJob::new(move |reporter| execute(gateway.as_ref(), &data_dir, tx, mode, &reporter));
        self.submit(request, job, cx)
    }
}

fn migration_locks(tx: &MigrationTransaction) -> Vec<ResourceLock> {
    vec![
        ResourceLock::WslGlobalShared,
        ResourceLock::WslDistroExclusive(tx.distro_name.clone()),
        ResourceLock::WslDistroExclusive(tx.destination_name().into()),
    ]
}

pub(super) fn migration_conflict(
    stores: &AppStores,
    tx: &MigrationTransaction,
    cx: &App,
) -> DomainResult<()> {
    if let Some(holder) = stores.tasks().read(cx).records().iter().find(|r| {
        matches!(r.state, TaskState::Queued | TaskState::Running)
            && (r.migration_id.as_ref() == Some(&tx.id)
                || matches!(
                    &r.target,
                    TaskTarget::WslDistro(name)
                        if name.eq_ignore_ascii_case(&tx.distro_name)
                            || name.eq_ignore_ascii_case(tx.destination_name())
                ))
    }) {
        return Err(DomainError::new(ErrorKind::ResourceLocked {
            holder_task_id: holder.id,
            holder_kind: holder.kind,
        }));
    }
    cx.global::<AppServices>()
        .locks()
        .check(migration_locks(tx))
}

pub(super) fn transaction(
    source: &WslDistro,
    location: &Path,
    engine: MigrationEngine,
) -> DomainResult<MigrationTransaction> {
    let mut metadata = DistroMetadata::new(source.version);
    metadata.default_uid = source.default_uid;
    metadata.flags = source.flags;
    metadata.is_default = source.is_default;
    metadata.was_running = source.state == DistroState::Running;
    let mut tx = MigrationTransaction::new(
        MigrationId::new(format!("migration-{}-{}", std::process::id(), nonce()))?,
        &source.name,
        source.base_path.clone().ok_or_else(invalid)?,
        location,
        metadata,
    )
    .with_engine(engine);
    tx.source_registry_id = Some(source.registry_id.clone().ok_or_else(invalid)?);
    Ok(tx)
}

pub(super) fn execute(
    gateway: &dyn WslGateway,
    data_dir: &AppDataDir,
    mut tx: MigrationTransaction,
    mode: ExecutionMode,
    reporter: &TaskReporter,
) -> DomainResult<()> {
    let store = JsonStore::new(data_dir.clone());
    let result = execute_steps(gateway, &store, &mut tx, mode, reporter);
    if result.is_err() && tx.stage != MigrationStage::Completed {
        tx.fail();
        save(&store, &tx, reporter)?;
    }
    result
}

fn execute_steps(
    gateway: &dyn WslGateway,
    store: &JsonStore,
    tx: &mut MigrationTransaction,
    mode: ExecutionMode,
    reporter: &TaskReporter,
) -> DomainResult<()> {
    let run = |action: WslAction| run_action(gateway, &action, reporter);
    let inspect =
        |path: &Path| gateway.inspect_migration_backup(path, reporter.cancellation(), reporter);
    let save_tx = |tx: &MigrationTransaction| save(store, tx, reporter);
    let snapshot = ready_snapshot(gateway)?;
    if mode == ExecutionMode::Resume && tx.stage == MigrationStage::Completed {
        tx.prepare_finalization()?;
        save_tx(tx)?;
    } else if mode != ExecutionMode::Fresh {
        let backup = tx
            .staging_archive
            .as_deref()
            .and_then(|path| inspect(path).ok());
        let backup_valid = backup.is_some_and(|b| tx.confirm_existing_backup(b).is_ok());
        let plan = tx.recovery_plan(&snapshot.distros, backup_valid);
        if mode == ExecutionMode::Rollback {
            tx.prepare_rollback(&snapshot.distros, backup_valid)?;
        } else {
            tx.prepare_resume(plan)?;
        }
        if tx.engine() == MigrationEngine::ExportImport && tx.stage == MigrationStage::Prepared {
            let base = staging_root(tx)?.unwrap_or(parent(&tx.target_path)?);
            let id = format!("{}-{}", tx.id.as_str(), nonce());
            tx.staging_archive = Some(staging_archive_path(
                base,
                &id,
                tx.original_metadata.version,
                capabilities(&snapshot),
            ));
        }
        save_tx(tx)?;
    }
    if tx.stage == MigrationStage::Prepared {
        prepare(gateway, tx, &snapshot, reporter)?;
    }
    save_tx(tx)?;
    loop {
        match tx.stage {
            MigrationStage::Prepared if tx.engine() == MigrationEngine::Native => {
                tx.advance(MigrationStage::Importing)?;
                save_tx(tx)?;
                run(WslAction::Move {
                    name: tx.distro_name.clone(),
                    location: tx.target_path.clone(),
                    registry_id: tx.source_registry_id.clone().ok_or_else(invalid)?,
                    base_path: tx.source_path.clone(),
                })?;
                tx.advance(MigrationStage::Verifying)?;
            }
            MigrationStage::Prepared => {
                let archive = tx.staging_archive.clone().ok_or_else(invalid)?;
                create_staging(&archive)?;
                tx.advance(MigrationStage::Exporting)?;
                save_tx(tx)?;
                let format = default_export_format(
                    tx.original_metadata.version,
                    capabilities(&ready_snapshot(gateway)?),
                );
                run(WslAction::ExportFormatted {
                    name: tx.distro_name.clone(),
                    archive: archive.clone(),
                    format,
                })?;
                tx.confirm_backup(inspect(&archive)?)?;
                tx.advance(MigrationStage::Unregistering)?;
            }
            MigrationStage::Unregistering => {
                validate_backup_and_destination(gateway, tx, reporter)?;
                let source = matching_source(gateway, tx)?;
                if source.state != DistroState::Stopped
                    || !tx.is_rollback()
                        && (source.flags != tx.original_metadata.flags
                            || source.default_uid != tx.original_metadata.default_uid)
                {
                    return Err(invalid());
                }
                let bytes = tx.backup().ok_or_else(invalid)?.bytes();
                let required_bytes = bytes.saturating_add(bytes.div_ceil(10));
                let available_bytes = gateway.available_disk_space(&tx.target_path)?;
                if available_bytes < required_bytes {
                    return Err(DomainError::new(ErrorKind::DiskSpaceInsufficient {
                        required_bytes,
                        available_bytes,
                    }));
                }
                run(WslAction::UnregisterMigrationSource {
                    name: tx.distro_name.clone(),
                    registry_id: tx.source_registry_id.clone().ok_or_else(invalid)?,
                    base_path: tx.source_path.clone(),
                })?;
                tx.advance(MigrationStage::Importing)?;
            }
            MigrationStage::Importing => {
                if tx.engine() != MigrationEngine::ExportImport {
                    return Err(invalid());
                }
                validate_backup_and_destination(gateway, tx, reporter)?;
                run(WslAction::ImportMigration {
                    name: tx.destination_name().into(),
                    location: tx.target_path.clone(),
                    archive: tx.staging_archive.clone().ok_or_else(invalid)?,
                    version: tx.destination_version(),
                })?;
                let target = matching_target(gateway, tx)?;
                tx.confirm_imported_target(target.registry_id.ok_or_else(invalid)?)?;
                tx.advance(MigrationStage::RestoringMetadata)?;
            }
            MigrationStage::RestoringMetadata => {
                validate_backup(gateway, tx, reporter)?;
                let target = matching_target(gateway, tx)?;
                run(WslAction::Stop(target.name))?;
                let target = matching_target(gateway, tx)?;
                if target.state != DistroState::Stopped {
                    return Err(invalid());
                }
                run(WslAction::RestoreMigrationMetadata {
                    name: target.name.clone(),
                    registry_id: target.registry_id.ok_or_else(invalid)?,
                    base_path: tx.target_path.clone(),
                    default_uid: (!tx.source_has_configured_default_user())
                        .then_some(tx.original_metadata.default_uid),
                    flags: tx.original_metadata.flags & 7,
                })?;
                if tx.original_metadata.is_default {
                    run(WslAction::SetDefault(target.name))?;
                }
                tx.advance(MigrationStage::Verifying)?;
            }
            MigrationStage::Verifying => {
                let target = matching_target(gateway, tx)?;
                if target.flags & 7 != tx.original_metadata.flags & 7
                    || tx.original_metadata.is_default && !target.is_default
                {
                    return Err(invalid());
                }
                let verified = run(WslAction::VerifyDefaultUid {
                    name: target.name.clone(),
                    expected_uid: tx.expected_uid(),
                });
                let stopped = run(WslAction::Stop(target.name));
                verified?;
                stopped?;
                let target = matching_target(gateway, tx)?;
                tx.confirm_verification(tx.expected_uid(), target.state == DistroState::Stopped)?;
                tx.advance(MigrationStage::Completed)?;
            }
            MigrationStage::Completed => break,
            _ => return Err(invalid()),
        }
        save_tx(tx)?;
    }
    finish(gateway, tx, reporter)?;
    store.archive_migration(tx)?;
    reporter.migration_archived(tx.id.clone())
}

fn prepare(
    gateway: &dyn WslGateway,
    tx: &mut MigrationTransaction,
    snapshot: &WslSnapshot,
    reporter: &TaskReporter,
) -> DomainResult<()> {
    validate_destination(gateway, tx)?;
    let source = matching_source(gateway, tx)?;
    let source_bytes = gateway.migration_size(&source.name)?;
    let staging = staging_root(tx)?;
    if let Some(staging) = staging {
        validate_staging_location(staging, &tx.target_path, &snapshot.distros)?;
    }
    let separate = staging
        .map(|p| gateway.same_volume(p, &tx.target_path).map(|same| !same))
        .transpose()?
        .unwrap_or(false);
    let same = gateway.same_volume(&tx.source_path, &tx.target_path)?;
    let staging_free = staging
        .map(|p| gateway.available_disk_space(p))
        .transpose()?
        .unwrap_or(0);
    MigrationSpacePlan::new(tx.engine(), source_bytes, same, separate)
        .check(gateway.available_disk_space(&tx.target_path)?, staging_free)?;
    if tx.engine() == MigrationEngine::Native && !capabilities(snapshot).has_native_move() {
        return Err(DomainError::new(ErrorKind::UnsupportedCapability));
    }
    let user = (!tx.is_rollback())
        .then(|| gateway.migration_user(&source.name, reporter.cancellation(), reporter));
    let stopped = run_action(gateway, &WslAction::Stop(source.name), reporter);
    let user = user.transpose()?;
    stopped?;
    if matching_source(gateway, tx)?.state != DistroState::Stopped {
        return Err(invalid());
    }
    if let Some(user) = user {
        tx.set_source_user(user)?;
    }
    Ok(())
}

fn validate_backup_and_destination(
    gateway: &dyn WslGateway,
    tx: &MigrationTransaction,
    reporter: &TaskReporter,
) -> DomainResult<()> {
    validate_backup(gateway, tx, reporter)?;
    validate_destination(gateway, tx)
}

fn validate_destination(gateway: &dyn WslGateway, tx: &MigrationTransaction) -> DomainResult<()> {
    let snapshot = ready_snapshot(gateway)?;
    let name = suggest_name("MigrationTarget", &snapshot.distros);
    gateway.validate_clone_destination(&name, &tx.target_path)?;
    if !tx.destination_name().eq_ignore_ascii_case(&tx.distro_name)
        && snapshot
            .distros
            .iter()
            .any(|row| row.name.eq_ignore_ascii_case(tx.destination_name()))
    {
        return Err(invalid());
    }
    Ok(())
}

fn validate_backup(
    gateway: &dyn WslGateway,
    tx: &MigrationTransaction,
    reporter: &TaskReporter,
) -> DomainResult<()> {
    let expected = tx.backup().ok_or_else(invalid)?;
    let actual =
        gateway.inspect_migration_backup(expected.path(), reporter.cancellation(), reporter)?;
    if actual != *expected {
        return Err(DomainError::new(ErrorKind::ConfigConflict));
    }
    Ok(())
}

fn matching_source(gateway: &dyn WslGateway, tx: &MigrationTransaction) -> DomainResult<WslDistro> {
    source_distro(&ready_snapshot(gateway)?, &tx.distro_name).and_then(|source| {
        if source.registry_id != tx.source_registry_id
            || source.version != tx.original_metadata.version
            || !same_path(source.base_path.as_deref(), &tx.source_path)
        {
            Err(invalid())
        } else {
            Ok(source)
        }
    })
}

fn matching_target(gateway: &dyn WslGateway, tx: &MigrationTransaction) -> DomainResult<WslDistro> {
    let target = source_distro(&ready_snapshot(gateway)?, tx.destination_name())?;
    let expected_id = if tx.engine() == MigrationEngine::Native {
        tx.source_registry_id.as_deref()
    } else {
        tx.target_registry_id()
    };
    if !same_path(target.base_path.as_deref(), &tx.target_path)
        || target.version != tx.destination_version()
        || expected_id.is_some_and(|id| target.registry_id.as_deref() != Some(id))
    {
        return Err(invalid());
    }
    Ok(target)
}

fn source_distro(snapshot: &WslSnapshot, name: &str) -> DomainResult<WslDistro> {
    snapshot
        .distros
        .iter()
        .find(|row| row.name.eq_ignore_ascii_case(name))
        .filter(|row| {
            !row.is_managed
                && !row.is_orphaned
                && row.registry_id.is_some()
                && matches!(row.state, DistroState::Running | DistroState::Stopped)
        })
        .cloned()
        .ok_or_else(invalid)
}

fn save(store: &JsonStore, tx: &MigrationTransaction, reporter: &TaskReporter) -> DomainResult<()> {
    store.save_migration(tx)?;
    reporter.install_migration(tx.clone())?;
    reporter.progress(TaskProgress::Indeterminate)
}

fn finish(
    gateway: &dyn WslGateway,
    tx: &MigrationTransaction,
    reporter: &TaskReporter,
) -> DomainResult<()> {
    if !tx.is_backup_removable() {
        return Err(invalid());
    }
    let mut retained_backups = Vec::new();
    for backup in tx.backup().into_iter().chain(tx.retained_backups()) {
        if gateway
            .cleanup_migration_backup(backup, reporter.cancellation(), reporter)
            .is_err()
        {
            retained_backups.push(backup.path().into());
        } else if let Some(path) = backup.path().parent() {
            let _ = gateway.cleanup_migration_source(path);
        }
    }
    let retained_source = !same_install_path(&tx.source_path, &tx.target_path)
        && gateway
            .cleanup_migration_source(&tx.source_path)
            .unwrap_or(true);
    reporter.outcome(TaskOutcome::DistroMigration {
        name: tx.destination_name().into(),
        location: tx.target_path.clone(),
        retained_source,
        retained_backups,
    })
}

fn staging_root(tx: &MigrationTransaction) -> DomainResult<Option<&Path>> {
    tx.staging_archive
        .as_deref()
        .map(parent)
        .transpose()?
        .map(parent)
        .transpose()
}

fn create_staging(archive: &Path) -> DomainResult<()> {
    let directory = parent(archive)?;
    let root = parent(directory)?;
    std::fs::create_dir_all(root).map_err(|e| io_error(root, IoOperation::CreateDirectory, &e))?;
    std::fs::create_dir(directory)
        .map_err(|e| io_error(directory, IoOperation::CreateDirectory, &e))
}

fn same_path(path: Option<&Path>, expected: &Path) -> bool {
    path.is_some_and(|p| same_install_path(p, expected))
}
fn parent(path: &Path) -> DomainResult<&Path> {
    path.parent().ok_or_else(invalid)
}
fn invalid() -> DomainError {
    DomainError::new(ErrorKind::CommandFailed)
}
