use crate::support::{ServiceSetup, TestDir, install_coordinator, wait_app, wait_until};
use gpui_kit::{Entity, TestAppContext};
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};
use wsldesktop_adapters::wsl::NativeWslGateway;
use wsldesktop_app::{coordinator::AppCoordinator, features::wsl::MigrationRequest};
use wsldesktop_core::{
    app_data_dir::{AppDataDir, AppDataSource},
    error::{DomainError, DomainResult, ErrorKind},
    migration::{
        MigrationBackup, MigrationId, MigrationStage, MigrationTransaction, MigrationUser,
        WslVersion,
    },
    persistence::JsonStore,
    ports::{
        CancellationToken, CommandOutput, DistroState, WslAction, WslDistro, WslEnvironment,
        WslGateway, WslProgressSink, WslSnapshot,
    },
    task::{TaskId, TaskOutcome, TaskState},
    test_support::{FakeCommandRunner, FakeDiskMetadataPort, FakeRegistryPort},
    wsl_lifecycle::{ExportFormat, WslConfirmation},
};

struct MigrationHost {
    snapshot: Mutex<WslSnapshot>,
    actions: Mutex<Vec<WslAction>>,
    fail_import: AtomicBool,
    fail_verify: AtomicBool,
    partial_import: AtomicBool,
    fail_target_user: AtomicBool,
    export_started: AtomicBool,
    export_gate: Mutex<Option<mpsc::Receiver<()>>>,
    configured_user: bool,
    inspector: NativeWslGateway,
    journal: JsonStore,
}

impl MigrationHost {
    fn completed(&self) -> MigrationTransaction {
        let path = std::fs::read_dir(self.journal.root().path().join("migrations/archive"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let id = MigrationId::new(path.file_stem().unwrap().to_str().unwrap()).unwrap();
        self.journal
            .load_migration(&id)
            .unwrap()
            .value()
            .clone()
            .unwrap()
    }

    fn first_active(&self) -> MigrationTransaction {
        self.journal.load_migrations().unwrap().transactions()[0].clone()
    }

    fn new(root: AppDataDir, version: WslVersion, host_version: &str) -> Self {
        let source_path = root.path().join("source");
        std::fs::create_dir(&source_path).unwrap();
        let mut source = WslDistro::new("Ubuntu", version);
        source.base_path = Some(source_path);
        source.registry_id = Some("source-id".into());
        source.flags = if version == WslVersion::Wsl2 { 15 } else { 7 };
        source.default_uid = 1000;
        source.is_default = true;
        source.state = DistroState::Running;
        let mut snapshot = WslSnapshot::default();
        snapshot.environment = WslEnvironment::Ready;
        snapshot.version = Some(host_version.into());
        snapshot.distros.push(source);
        Self {
            snapshot: Mutex::new(snapshot),
            actions: Mutex::default(),
            fail_import: AtomicBool::new(false),
            fail_verify: AtomicBool::new(false),
            partial_import: AtomicBool::new(false),
            fail_target_user: AtomicBool::new(false),
            export_started: AtomicBool::new(false),
            export_gate: Mutex::new(None),
            configured_user: false,
            inspector: NativeWslGateway::new(
                Arc::new(FakeCommandRunner::new(CommandOutput::new(
                    Some(0),
                    vec![],
                    vec![],
                ))),
                Arc::new(FakeRegistryPort::default()),
                Arc::new(FakeDiskMetadataPort::default()),
                "wsl.exe",
            ),
            journal: JsonStore::new(root),
        }
    }
}

impl WslGateway for MigrationHost {
    fn discover(&self) -> DomainResult<WslSnapshot> {
        Ok(self.snapshot.lock().unwrap().clone())
    }
    fn available_disk_space(&self, _: &Path) -> DomainResult<u64> {
        Ok(u64::MAX)
    }
    fn migration_size(&self, _: &str) -> DomainResult<u64> {
        Ok(2048)
    }
    fn same_volume(&self, _: &Path, _: &Path) -> DomainResult<bool> {
        Ok(true)
    }
    fn migration_user(
        &self,
        _: &str,
        _: &CancellationToken,
        _: &dyn WslProgressSink,
    ) -> DomainResult<MigrationUser> {
        if self.fail_target_user.load(Ordering::SeqCst)
            && self
                .snapshot
                .lock()
                .unwrap()
                .distros
                .iter()
                .any(|r| r.registry_id.as_deref() == Some("target-id"))
        {
            return Err(DomainError::new(ErrorKind::PermissionDenied));
        }
        Ok(MigrationUser::new(1000, self.configured_user))
    }
    fn validate_clone_destination(&self, _: &str, path: &Path) -> DomainResult<()> {
        wsldesktop_core::wsl_lifecycle::validate_clone_destination(
            "MigrationTarget",
            path,
            &self.snapshot.lock().unwrap().distros,
        )
    }
    fn inspect_migration_backup(
        &self,
        path: &Path,
        token: &CancellationToken,
        sink: &dyn WslProgressSink,
    ) -> DomainResult<MigrationBackup> {
        self.inspector.inspect_migration_backup(path, token, sink)
    }
    fn cleanup_migration_backup(
        &self,
        backup: &MigrationBackup,
        token: &CancellationToken,
        sink: &dyn WslProgressSink,
    ) -> DomainResult<()> {
        assert!(
            self.journal
                .load_migrations()
                .unwrap()
                .transactions()
                .iter()
                .any(|tx| tx.is_backup_removable())
        );
        self.inspector.cleanup_migration_backup(backup, token, sink)
    }
    fn cleanup_migration_source(&self, path: &Path) -> DomainResult<bool> {
        self.inspector.cleanup_migration_source(path)
    }
    fn execute(&self, action: &WslAction, _: &CancellationToken) -> DomainResult<()> {
        self.actions.lock().unwrap().push(action.clone());
        let journals = self.journal.load_migrations().unwrap();
        let expected_stage = match action {
            WslAction::ExportFormatted { .. } => Some(MigrationStage::Exporting),
            WslAction::UnregisterMigrationSource { .. } => Some(MigrationStage::Unregistering),
            WslAction::ImportMigration { .. } | WslAction::Move { .. } => {
                Some(MigrationStage::Importing)
            }
            WslAction::RestoreMigrationMetadata { .. } | WslAction::SetDefault(_) => {
                Some(MigrationStage::RestoringMetadata)
            }
            WslAction::VerifyDefaultUid { .. } => Some(MigrationStage::Verifying),
            _ => None,
        };
        if let Some(stage) = expected_stage {
            assert!(journals.transactions().iter().any(|tx| tx.stage == stage));
        }
        let mut snapshot = self.snapshot.lock().unwrap();
        match action {
            WslAction::Stop(name) => {
                snapshot
                    .distros
                    .iter_mut()
                    .find(|r| r.name == *name)
                    .unwrap()
                    .state = DistroState::Stopped;
            }
            WslAction::ExportFormatted {
                archive, format, ..
            } => {
                self.export_started.store(true, Ordering::SeqCst);
                if let Some(gate) = self.export_gate.lock().unwrap().take() {
                    gate.recv_timeout(Duration::from_secs(8)).unwrap();
                }
                let bytes = if *format == ExportFormat::Vhd {
                    vhdx()
                } else {
                    tar()
                };
                std::fs::write(archive, bytes).unwrap();
            }
            WslAction::UnregisterMigrationSource { name, .. } => {
                let tx = journals
                    .transactions()
                    .iter()
                    .find(|tx| tx.stage == MigrationStage::Unregistering)
                    .unwrap();
                assert!(tx.backup().unwrap().path().is_file());
                snapshot.distros.retain(|r| r.name != *name);
            }
            WslAction::ImportMigration {
                name,
                location,
                version,
                ..
            } => {
                if self.fail_import.swap(false, Ordering::SeqCst) {
                    return Err(DomainError::new(ErrorKind::CommandFailed));
                }
                std::fs::create_dir_all(location).unwrap();
                let mut target = WslDistro::new(name, *version);
                target.base_path = Some(location.clone());
                target.registry_id = Some("target-id".into());
                target.flags = if *version == WslVersion::Wsl2 { 8 } else { 0 };
                snapshot.distros.push(target);
                if self.partial_import.swap(false, Ordering::SeqCst) {
                    return Err(DomainError::new(ErrorKind::CommandFailed));
                }
            }
            WslAction::RestoreMigrationMetadata {
                name,
                default_uid,
                flags,
                ..
            } => {
                let target = snapshot
                    .distros
                    .iter_mut()
                    .find(|r| r.name == *name)
                    .unwrap();
                if let Some(uid) = default_uid {
                    target.default_uid = *uid;
                }
                target.flags = target.flags & !7 | flags;
            }
            WslAction::SetDefault(name) => {
                for row in &mut snapshot.distros {
                    row.is_default = row.name == *name;
                }
            }
            WslAction::VerifyDefaultUid { expected_uid, .. } => {
                assert_eq!(*expected_uid, 1000);
                if self.fail_verify.swap(false, Ordering::SeqCst) {
                    return Err(DomainError::new(ErrorKind::CommandFailed));
                }
            }
            WslAction::Move { name, location, .. } => {
                snapshot
                    .distros
                    .iter_mut()
                    .find(|r| r.name == *name)
                    .unwrap()
                    .base_path = Some(location.clone());
            }
            _ => panic!("unexpected action {action:?}"),
        }
        Ok(())
    }
}

fn tar() -> Vec<u8> {
    let mut header = [0u8; 512];
    header[..9].copy_from_slice(b"etc/issue");
    header[124..136].copy_from_slice(b"00000000003\0");
    header[148..156].fill(b' ');
    header[156] = b'0';
    let checksum: u64 = header.iter().map(|b| u64::from(*b)).sum();
    header[148..156].copy_from_slice(format!("{checksum:06o}\0 ").as_bytes());
    let mut bytes = header.to_vec();
    bytes.extend_from_slice(b"abc");
    bytes.resize(2048, 0);
    bytes
}

fn vhdx() -> Vec<u8> {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../wsldesktop-core/fixtures/vhdx/dynamic.json"
    ))
    .unwrap();
    let mut bytes = vec![0; fixture["length"].as_u64().unwrap() as usize];
    for segment in fixture["segments"].as_array().unwrap() {
        let offset = segment["offset"].as_u64().unwrap() as usize;
        let hex = segment["hex"].as_str().unwrap();
        for ix in 0..hex.len() / 2 {
            bytes[offset + ix] = u8::from_str_radix(&hex[ix * 2..ix * 2 + 2], 16).unwrap();
        }
    }
    bytes
}

fn setup(
    cx: &mut TestAppContext,
    dir: &TestDir,
    host: Arc<MigrationHost>,
) -> Entity<AppCoordinator> {
    cx.executor().allow_parking();
    cx.update(gpui_kit::init);
    let coordinator = install_coordinator(
        cx,
        dir,
        ServiceSetup {
            wsl: host,
            ..Default::default()
        },
    );
    coordinator.update(cx, |c, cx| {
        c.stores().wsl().update(cx, |s, cx| s.request_refresh(cx))
    });
    wait_app(cx, |cx| {
        let wsl = coordinator.read(cx).stores().wsl().read(cx);
        wsl.has_snapshot() && (wsl.is_migration_available("Ubuntu") || !wsl.migrations().is_empty())
    });
    coordinator
}

fn new_host(dir: &TestDir, version: WslVersion, host_version: &str) -> MigrationHost {
    MigrationHost::new(
        dir.data_dir(AppDataSource::CommandLine),
        version,
        host_version,
    )
}

fn finish_task(cx: &mut TestAppContext, coordinator: &Entity<AppCoordinator>, id: TaskId) {
    wait_app(cx, |cx| {
        coordinator
            .read(cx)
            .stores()
            .tasks()
            .read(cx)
            .records()
            .iter()
            .any(|r| r.id == id && !matches!(r.state, TaskState::Queued | TaskState::Running))
    });
}

fn run_migrate(
    cx: &mut TestAppContext,
    coordinator: &Entity<AppCoordinator>,
    req: MigrationRequest,
) -> TaskId {
    let id = coordinator
        .update(cx, |c, cx| c.migrate_wsl(req, cx))
        .unwrap();
    finish_task(cx, coordinator, id);
    id
}

fn run_default_migrate(
    cx: &mut TestAppContext,
    coordinator: &Entity<AppCoordinator>,
    dir: &TestDir,
) -> TaskId {
    run_migrate(
        cx,
        coordinator,
        MigrationRequest::new("Ubuntu", dir.path().join("destination")),
    )
}

fn run_resume(
    cx: &mut TestAppContext,
    coordinator: &Entity<AppCoordinator>,
    id: &MigrationId,
) -> TaskId {
    let task = coordinator
        .update(cx, |c, cx| c.resume_wsl_migration(id, cx))
        .unwrap();
    finish_task(cx, coordinator, task);
    task
}

fn run_rollback(
    cx: &mut TestAppContext,
    coordinator: &Entity<AppCoordinator>,
    id: &MigrationId,
) -> TaskId {
    let task = coordinator
        .update(cx, |c, cx| c.rollback_wsl_migration(id, cx))
        .unwrap();
    finish_task(cx, coordinator, task);
    task
}

#[gpui_kit::test]
fn failed_import_keeps_verified_backup_and_resume_completes_before_cleanup(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let host = Arc::new(new_host(&dir, WslVersion::Wsl1, "2.7.11"));
    host.fail_import.store(true, Ordering::SeqCst);
    let coordinator = setup(cx, &dir, host.clone());
    let location = dir.path().join("destination");
    run_migrate(cx, &coordinator, MigrationRequest::new("Ubuntu", &location));
    let tx = host.first_active();
    assert_eq!(tx.stage, MigrationStage::NeedsManualIntervention);
    assert_eq!(tx.failed_stage(), Some(MigrationStage::Importing));
    let backup = tx.backup().unwrap().path().to_owned();
    assert!(backup.is_file());
    let retry = run_resume(cx, &coordinator, &tx.id);
    assert!(!backup.exists());
    assert!(host.completed().is_backup_removable());
    assert!(
        host.journal
            .load_migrations()
            .unwrap()
            .transactions()
            .is_empty()
    );
    cx.read(|cx| {
        let records = coordinator.read(cx).stores().tasks().read(cx).records();
        let record = records.iter().find(|r| r.id == retry).unwrap();
        assert_eq!(record.state, TaskState::Succeeded);
        assert!(matches!(&record.outcome, Some(TaskOutcome::DistroMigration { location: p, .. }) if p == &location));
    });
}

#[gpui_kit::test]
fn native_move_uses_no_export_and_still_verifies_and_stops(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let host = Arc::new(new_host(&dir, WslVersion::Wsl2, "2.7.12"));
    let coordinator = setup(cx, &dir, host.clone());
    run_default_migrate(cx, &coordinator, &dir);
    let actions = host.actions.lock().unwrap();
    assert!(actions.iter().any(|a| matches!(a, WslAction::Move { .. })));
    assert!(!actions.iter().any(|a| matches!(
        a,
        WslAction::ExportFormatted { .. } | WslAction::UnregisterMigrationSource { .. }
    )));
    assert!(matches!(actions.last(), Some(WslAction::Stop(_))));
    assert!(host.completed().is_backup_removable());
}

#[gpui_kit::test]
fn failed_verification_stops_the_target_and_rollback_preserves_data_until_reverified(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let host = Arc::new(new_host(&dir, WslVersion::Wsl1, "2.7.11"));
    host.fail_verify.store(true, Ordering::SeqCst);
    host.fail_target_user.store(true, Ordering::SeqCst);
    let coordinator = setup(cx, &dir, host.clone());
    let original_path = dir.path().join("source");
    run_default_migrate(cx, &coordinator, &dir);
    let tx = host.first_active();
    assert_eq!(tx.failed_stage(), Some(MigrationStage::Verifying));
    assert!(tx.backup().unwrap().path().is_file());
    assert_eq!(
        host.discover().unwrap().distros[0].state,
        DistroState::Stopped
    );
    run_rollback(cx, &coordinator, &tx.id);
    let tx = host.completed();
    assert!(tx.is_rollback() && tx.is_backup_removable());
    assert_eq!(tx.target_path, original_path);
    assert_eq!(
        host.discover().unwrap().distros[0].base_path.as_ref(),
        Some(&original_path)
    );
    assert!(!tx.backup().unwrap().path().exists());
    assert!(!tx.retained_backups().is_empty());
    assert!(tx.retained_backups().iter().all(|b| !b.path().exists()));
}

#[gpui_kit::test]
fn configured_default_user_is_verified_without_overwriting_default_uid(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut host = new_host(&dir, WslVersion::Wsl1, "2.7.11");
    host.configured_user = true;
    let host = Arc::new(host);
    let coordinator = setup(cx, &dir, host.clone());
    run_default_migrate(cx, &coordinator, &dir);
    assert!(host.actions.lock().unwrap().iter().any(|a| matches!(
        a,
        WslAction::RestoreMigrationMetadata {
            default_uid: None,
            flags: 7,
            ..
        }
    )));
    assert!(host.completed().is_backup_removable());
}

#[gpui_kit::test]
fn wsl2_fallback_exports_vhd_and_blocks_shutdown_and_cancellation_throughout(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let host = Arc::new(new_host(&dir, WslVersion::Wsl2, "2.7.11"));
    let (release, gate) = mpsc::channel();
    *host.export_gate.lock().unwrap() = Some(gate);
    let coordinator = setup(cx, &dir, host.clone());
    let id = coordinator
        .update(cx, |c, cx| {
            c.migrate_wsl(
                MigrationRequest::new("Ubuntu", dir.path().join("destination")),
                cx,
            )
        })
        .unwrap();
    wait_until(cx, "export started", |_| {
        host.export_started.load(Ordering::SeqCst)
    });
    cx.read(|cx| {
        assert!(
            coordinator
                .read(cx)
                .stores()
                .tasks()
                .read(cx)
                .is_quit_blocked()
        )
    });
    assert_eq!(
        coordinator
            .update(cx, |c, cx| c.cancel(id, cx))
            .unwrap_err()
            .kind(),
        &ErrorKind::NonInterruptible
    );
    let shutdown = coordinator
        .update(cx, |c, cx| {
            c.shutdown_wsl(WslConfirmation::default().with_interruption(), cx)
        })
        .unwrap_err();
    assert!(matches!(shutdown.kind(), ErrorKind::ResourceLocked { .. }));
    release.send(()).unwrap();
    finish_task(cx, &coordinator, id);
    assert!(host.actions.lock().unwrap().iter().any(|a| matches!(
        a,
        WslAction::ExportFormatted {
            format: ExportFormat::Vhd,
            ..
        }
    )));
    assert!(host.completed().is_backup_removable());
}

#[gpui_kit::test]
fn a_partial_import_registration_never_allows_deleting_the_complete_backup(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let host = Arc::new(new_host(&dir, WslVersion::Wsl1, "2.7.11"));
    host.partial_import.store(true, Ordering::SeqCst);
    let coordinator = setup(cx, &dir, host.clone());
    run_default_migrate(cx, &coordinator, &dir);
    let tx = host.first_active();
    let backup = tx.backup().unwrap().path().to_owned();
    let contents = std::fs::read(&backup).unwrap();
    assert_eq!(tx.target_registry_id(), None);
    let actions = host.actions.lock().unwrap().len();
    run_resume(cx, &coordinator, &tx.id);
    run_rollback(cx, &coordinator, &tx.id);
    assert_eq!(host.actions.lock().unwrap().len(), actions);
    assert_eq!(std::fs::read(backup).unwrap(), contents);
    assert_eq!(
        host.first_active().stage,
        MigrationStage::NeedsManualIntervention
    );
}

#[gpui_kit::test]
fn completed_journal_resumes_verification_and_cleanup_without_repeating_the_move(
    cx: &mut TestAppContext,
) {
    for retain_backup in [true, false] {
        let dir = TestDir::new();
        let host = Arc::new(new_host(&dir, WslVersion::Wsl1, "2.7.11"));
        let coordinator = setup(cx, &dir, host.clone());
        run_default_migrate(cx, &coordinator, &dir);
        let tx = host.completed();
        if retain_backup {
            let backup = tx.backup().unwrap().path();
            std::fs::create_dir_all(backup.parent().unwrap()).unwrap();
            std::fs::write(backup, tar()).unwrap();
        }
        host.journal.save_migration(&tx).unwrap();
        let previous = host.actions.lock().unwrap().len();
        drop(coordinator);
        let mut restored = setup(cx, &dir, host.clone());
        assert!(!cx.read(|cx| {
            restored
                .read(cx)
                .stores()
                .wsl()
                .read(cx)
                .is_migration_available("Ubuntu")
        }));
        if !retain_backup {
            host.fail_verify.store(true, Ordering::SeqCst);
            run_resume(cx, &restored, &tx.id);
            assert_eq!(
                host.first_active().stage,
                MigrationStage::NeedsManualIntervention
            );
            drop(restored);
            restored = setup(cx, &dir, host.clone());
        }
        run_resume(cx, &restored, &tx.id);
        let actions = host.actions.lock().unwrap();
        assert_eq!(actions[previous..].len(), if retain_backup { 2 } else { 4 });
        assert!(actions[previous..].as_chunks::<2>().0.iter().all(|pair| {
            matches!(
                pair,
                [WslAction::VerifyDefaultUid { .. }, WslAction::Stop(_)]
            )
        }));
        assert!(!tx.backup().unwrap().path().exists());
        assert!(
            host.journal
                .load_migrations()
                .unwrap()
                .transactions()
                .is_empty()
        );
        assert!(cx.read(|cx| {
            restored
                .read(cx)
                .stores()
                .wsl()
                .read(cx)
                .migrations()
                .is_empty()
        }));
    }
}

#[gpui_kit::test]
fn staging_inside_the_destination_fails_before_any_distro_command(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let host = Arc::new(new_host(&dir, WslVersion::Wsl1, "2.7.11"));
    let coordinator = setup(cx, &dir, host.clone());
    let target = dir.path().join("destination");
    run_migrate(
        cx,
        &coordinator,
        MigrationRequest::new("Ubuntu", &target).with_staging(target.clone()),
    );
    assert!(host.actions.lock().unwrap().is_empty());
    assert!(!target.exists());
}

#[gpui_kit::test]
fn cleanup_of_a_deleted_target_never_resurrects_the_distro(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let host = Arc::new(new_host(&dir, WslVersion::Wsl1, "2.7.11"));
    let coordinator = setup(cx, &dir, host.clone());
    run_default_migrate(cx, &coordinator, &dir);
    let tx = host.completed();
    let backup = tx.backup().unwrap().path();
    std::fs::create_dir_all(backup.parent().unwrap()).unwrap();
    std::fs::write(backup, tar()).unwrap();
    host.journal.save_migration(&tx).unwrap();
    host.snapshot.lock().unwrap().distros.clear();
    let previous = host.actions.lock().unwrap().len();
    drop(coordinator);
    let restored = setup(cx, &dir, host.clone());
    for _ in 0..2 {
        run_resume(cx, &restored, &tx.id);
    }
    assert_eq!(host.actions.lock().unwrap().len(), previous);
    assert_eq!(std::fs::read(backup).unwrap(), tar());
    assert!(host.discover().unwrap().distros.is_empty());
}

#[gpui_kit::test]
fn source_version_is_rechecked_before_a_native_move(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let host = Arc::new(new_host(&dir, WslVersion::Wsl2, "2.7.12"));
    let coordinator = setup(cx, &dir, host.clone());
    {
        let mut snap = host.snapshot.lock().unwrap();
        snap.distros[0].version = WslVersion::Wsl1;
        snap.distros[0].flags = 7;
        snap.distros[0].state = DistroState::Stopped;
    }
    run_default_migrate(cx, &coordinator, &dir);
    assert!(host.actions.lock().unwrap().is_empty());
    assert!(dir.path().join("source").is_dir());
}
