use crate::support::{ServiceSetup, TestDir, install_coordinator, wait_until};
use gpui_kit::{Entity, TestAppContext};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use wsldesktop_app::coordinator::AppCoordinator;
use wsldesktop_core::{
    app_data_dir::AppDataSource,
    error::{DomainError, DomainResult, ErrorKind},
    migration::{
        MigrationBackup, MigrationId, MigrationStage, MigrationTransaction, MigrationUser,
        WslVersion,
    },
    persistence::JsonStore,
    ports::{
        CancellationToken, DistroState, WslAction, WslDistro, WslEnvironment, WslGateway,
        WslProgressSink, WslSnapshot,
    },
    task::{CancellationKind, TaskId, TaskRecord, TaskState},
    test_support::FakeWslGateway,
    wsl_install::{OnlineDistro, OnlinePackage},
};

fn setup(
    cx: &mut TestAppContext,
    dir: &TestDir,
    wsl: Arc<dyn WslGateway>,
) -> Entity<AppCoordinator> {
    cx.executor().allow_parking();
    cx.update(gpui_kit::init);
    install_coordinator(
        cx,
        dir,
        ServiceSetup {
            wsl,
            ..Default::default()
        },
    )
}

fn ready_snapshot(version: &str) -> WslSnapshot {
    let mut snap = WslSnapshot::default();
    snap.environment = WslEnvironment::Ready;
    snap.version = Some(version.into());
    snap
}

fn task_record(
    coordinator: &Entity<AppCoordinator>,
    cx: &TestAppContext,
    id: TaskId,
) -> TaskRecord {
    cx.read(|cx| {
        coordinator
            .read(cx)
            .stores()
            .tasks()
            .read(cx)
            .records()
            .iter()
            .find(|r| r.id == id)
            .unwrap()
            .clone()
    })
}

fn wait_task(
    coordinator: &Entity<AppCoordinator>,
    cx: &mut TestAppContext,
    id: TaskId,
    expected: TaskState,
) -> TaskRecord {
    wait_until(cx, "task terminal state", |cx| {
        let state = task_record(coordinator, cx, id).state;
        if expected == TaskState::Succeeded {
            assert_ne!(state, TaskState::Failed);
        }
        state == expected
    });
    task_record(coordinator, cx, id)
}

fn load_journal(dir: &TestDir, subdir: &str) -> MigrationTransaction {
    let journal = std::fs::read_dir(dir.path().join(subdir))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let id = MigrationId::new(journal.file_stem().unwrap().to_str().unwrap()).unwrap();
    JsonStore::new(dir.data_dir(AppDataSource::CommandLine))
        .load_migration(&id)
        .unwrap()
        .value()
        .clone()
        .unwrap()
}

fn modern_ubuntu(sha256: [u8; 32]) -> OnlineDistro {
    OnlineDistro::new(
        "Ubuntu".into(),
        "Ubuntu".into(),
        OnlinePackage::Modern {
            url: "https://example.org/ubuntu.wsl".into(),
            sha256,
        },
    )
}

fn legacy_ubuntu(family: &str) -> OnlineDistro {
    OnlineDistro::new(
        "Ubuntu".into(),
        "Ubuntu".into(),
        OnlinePackage::Legacy {
            url: "https://example.org/ubuntu.appx".into(),
            family: family.into(),
        },
    )
}

fn start_install(
    coordinator: &Entity<AppCoordinator>,
    cx: &mut TestAppContext,
    distro: OnlineDistro,
    name: &str,
    location: PathBuf,
) -> TaskId {
    coordinator
        .update(cx, |c, cx| {
            c.install_online_wsl(distro, name.into(), location, WslVersion::Wsl2, cx)
        })
        .unwrap()
}

struct DownloadGate {
    inner: FakeWslGateway,
    started: AtomicBool,
}
impl WslGateway for DownloadGate {
    fn available_disk_space(&self, path: &Path) -> DomainResult<u64> {
        self.inner.available_disk_space(path)
    }
    fn discover(&self) -> DomainResult<WslSnapshot> {
        self.inner.discover()
    }
    fn execute(&self, action: &WslAction, cancellation: &CancellationToken) -> DomainResult<()> {
        self.inner.execute(action, cancellation)
    }
    fn download_package(
        &self,
        package: &OnlinePackage,
        path: &Path,
        cancellation: &CancellationToken,
        sink: &dyn WslProgressSink,
    ) -> DomainResult<()> {
        self.inner
            .download_package(package, path, cancellation, sink)?;
        self.started.store(true, Ordering::Release);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !cancellation.is_cancelled() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        Err(DomainError::new(ErrorKind::Cancelled))
    }
}

struct LegacyGateway {
    inner: FakeWslGateway,
    snapshot: Mutex<WslSnapshot>,
    source_path: PathBuf,
    fail_import: bool,
}
impl LegacyGateway {
    fn new(dir: &TestDir, fail_import: bool) -> Self {
        let source_path = dir.path().join("appx-source");
        std::fs::create_dir(&source_path).unwrap();
        Self {
            inner: FakeWslGateway::default(),
            snapshot: Mutex::new(ready_snapshot("2.4.3")),
            source_path,
            fail_import,
        }
    }
}
impl WslGateway for LegacyGateway {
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
        Ok(MigrationUser::new(1000, false))
    }
    fn inspect_migration_backup(
        &self,
        path: &Path,
        _: &CancellationToken,
        _: &dyn WslProgressSink,
    ) -> DomainResult<MigrationBackup> {
        MigrationBackup::new(path.into(), [1; 32], std::fs::metadata(path).unwrap().len())
    }
    fn cleanup_migration_backup(
        &self,
        backup: &MigrationBackup,
        _: &CancellationToken,
        _: &dyn WslProgressSink,
    ) -> DomainResult<()> {
        std::fs::remove_file(backup.path()).unwrap();
        Ok(())
    }
    fn cleanup_migration_source(&self, path: &Path) -> DomainResult<bool> {
        Ok(std::fs::remove_dir(path).is_err())
    }
    fn available_disk_space(&self, _: &Path) -> DomainResult<u64> {
        Ok(u64::MAX)
    }
    fn discover(&self) -> DomainResult<WslSnapshot> {
        Ok(self.snapshot.lock().unwrap().clone())
    }
    fn download_package(
        &self,
        package: &OnlinePackage,
        path: &Path,
        cancellation: &CancellationToken,
        sink: &dyn WslProgressSink,
    ) -> DomainResult<()> {
        self.inner
            .download_package(package, path, cancellation, sink)
    }
    fn execute(&self, action: &WslAction, cancellation: &CancellationToken) -> DomainResult<()> {
        self.inner.execute(action, cancellation)?;
        let mut snap = self.snapshot.lock().unwrap();
        match action {
            WslAction::InitializeLegacyPackage { source_name, .. } => {
                let mut src = WslDistro::new(source_name, WslVersion::Wsl1);
                src.registry_id = Some("source-id".into());
                src.base_path = Some(self.source_path.clone());
                src.state = DistroState::Running;
                src.is_default = true;
                src.default_uid = 1000;
                src.flags = 7;
                snap.distros.push(src);
            }
            WslAction::Stop(name) => {
                snap.distros
                    .iter_mut()
                    .find(|d| d.name == *name)
                    .unwrap()
                    .state = DistroState::Stopped;
            }
            WslAction::ExportFormatted { archive, .. } => {
                std::fs::write(archive, b"recoverable export").unwrap()
            }
            WslAction::UnregisterMigrationSource { name, .. } => {
                snap.distros.retain(|d| d.name != *name)
            }
            WslAction::ImportMigration {
                name,
                location,
                version,
                ..
            } => {
                if self.fail_import {
                    return Err(DomainError::new(ErrorKind::CommandFailed));
                }
                let mut d = WslDistro::new(name, *version);
                d.registry_id = Some("target-id".into());
                d.base_path = Some(location.clone());
                d.state = DistroState::Stopped;
                snap.distros.push(d);
            }
            WslAction::RestoreMigrationMetadata {
                name,
                default_uid,
                flags,
                ..
            } => {
                let target = snap.distros.iter_mut().find(|d| d.name == *name).unwrap();
                if let Some(uid) = default_uid {
                    target.default_uid = *uid;
                }
                target.flags = *flags | 8;
            }
            WslAction::SetDefault(name) => {
                for d in &mut snap.distros {
                    d.is_default = d.name == *name;
                }
            }
            WslAction::VerifyDefaultUid { name, expected_uid } => {
                let target = snap.distros.iter_mut().find(|d| d.name == *name).unwrap();
                assert_eq!(target.default_uid, *expected_uid);
                target.state = DistroState::Running;
            }
            _ => panic!("unexpected legacy action: {action:?}"),
        }
        Ok(())
    }
}

#[gpui_kit::test]
fn cancelling_online_download_removes_the_partial_package_and_never_installs(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let gateway = Arc::new(DownloadGate {
        inner: FakeWslGateway::default().with_snapshot(ready_snapshot("3.0.5")),
        started: AtomicBool::new(false),
    });
    let coordinator = setup(cx, &dir, gateway.clone());
    let id = start_install(
        &coordinator,
        cx,
        modern_ubuntu([0; 32]),
        "Ubuntu",
        dir.path().join("Ubuntu"),
    );
    wait_until(cx, "download started", |_| {
        gateway.started.load(Ordering::Acquire)
    });
    cx.read(|cx| {
        assert!(
            !coordinator
                .read(cx)
                .stores()
                .tasks()
                .read(cx)
                .is_quit_blocked()
        )
    });
    assert_eq!(
        task_record(&coordinator, cx, id).cancellation,
        CancellationKind::Cancellable
    );
    coordinator.update(cx, |c, cx| c.cancel(id, cx)).unwrap();
    wait_task(&coordinator, cx, id, TaskState::Cancelled);
    assert!(gateway.inner.actions().calls().is_empty());
    assert!(!gateway.inner.downloads().calls()[0].1.exists());
}

#[gpui_kit::test]
fn legacy_install_migrates_to_the_requested_name_and_version_before_removing_backup(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let gateway = Arc::new(LegacyGateway::new(&dir, false));
    let coordinator = setup(cx, &dir, gateway.clone());
    let location = dir.path().join("Ubuntu-copy");
    let id = start_install(
        &coordinator,
        cx,
        legacy_ubuntu("Canonical.Ubuntu_family"),
        "Ubuntu-copy",
        location.clone(),
    );
    wait_task(&coordinator, cx, id, TaskState::Succeeded);
    let snap = gateway.discover().unwrap();
    assert_eq!(snap.distros.len(), 1);
    let target = &snap.distros[0];
    assert_eq!(target.name, "Ubuntu-copy");
    assert_eq!(target.version, WslVersion::Wsl2);
    assert_eq!(target.base_path.as_ref(), Some(&location));
    assert_eq!(target.default_uid, 1000);
    assert!(target.is_default);
    assert_eq!(target.state, DistroState::Stopped);
    let tx = load_journal(&dir, "migrations/archive");
    assert_eq!(tx.stage, MigrationStage::Completed);
    assert!(!tx.staging_archive.unwrap().exists());
    assert_eq!(tx.target_name.as_deref(), Some("Ubuntu-copy"));
}

#[gpui_kit::test]
fn legacy_install_keeps_the_export_and_journal_when_target_import_fails(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let gateway = Arc::new(LegacyGateway::new(&dir, true));
    let coordinator = setup(cx, &dir, gateway.clone());
    let id = start_install(
        &coordinator,
        cx,
        legacy_ubuntu("Canonical.Ubuntu_family"),
        "Ubuntu-copy",
        dir.path().join("Ubuntu-copy"),
    );
    let record = wait_task(&coordinator, cx, id, TaskState::Failed);
    let tx = load_journal(&dir, "migrations");
    assert_eq!(tx.stage, MigrationStage::NeedsManualIntervention);
    assert_eq!(record.migration_id.as_ref(), Some(&tx.id));
    assert_eq!(
        std::fs::read(tx.staging_archive.unwrap()).unwrap(),
        b"recoverable export"
    );
    assert_eq!(tx.source_registry_id.as_deref(), Some("source-id"));
    assert_eq!(tx.original_metadata.default_uid, 1000);
    assert!(
        !gateway
            .inner
            .actions()
            .calls()
            .iter()
            .any(|a| matches!(a, WslAction::VerifyDefaultUid { .. }))
    );
}

#[gpui_kit::test]
fn local_import_selects_the_version_branch_and_finishes_with_a_refresh(cx: &mut TestAppContext) {
    for (version, modern) in [("2.4.4", true), ("2.4.3", false)] {
        let dir = TestDir::new();
        let gateway = Arc::new(FakeWslGateway::default().with_snapshot(ready_snapshot(version)));
        let coordinator = setup(cx, &dir, gateway.clone());
        let archive = dir.path().join("ubuntu.wsl");
        std::fs::write(&archive, b"sanitized fixture").unwrap();
        let id = coordinator
            .update(cx, |c, cx| {
                c.import_wsl(
                    "Ubuntu".into(),
                    dir.path().join("Ubuntu"),
                    archive,
                    WslVersion::Wsl2,
                    cx,
                )
            })
            .unwrap();
        let record = wait_task(&coordinator, cx, id, TaskState::Succeeded);
        let actions = gateway.actions().calls();
        assert_eq!(actions.len(), 1);
        assert_eq!(
            matches!(actions[0], WslAction::InstallPackage { .. }),
            modern
        );
        assert_eq!(record.cancellation, CancellationKind::NonInterruptible);
        assert!(record.outcome.is_some());
        cx.read(|cx| {
            assert!(
                !coordinator
                    .read(cx)
                    .stores()
                    .tasks()
                    .read(cx)
                    .is_quit_blocked()
            )
        });
        assert!(gateway.discovery().calls().len() > 1);
    }
}

#[gpui_kit::test]
fn online_installation_downloads_before_entering_the_non_interruptible_package_install(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let gateway = Arc::new(FakeWslGateway::default().with_snapshot(ready_snapshot("2.4.4")));
    let coordinator = setup(cx, &dir, gateway.clone());
    let id = start_install(
        &coordinator,
        cx,
        modern_ubuntu([1; 32]),
        "Ubuntu-copy",
        dir.path().join("Ubuntu-copy"),
    );
    let record = wait_task(&coordinator, cx, id, TaskState::Succeeded);
    assert_eq!(gateway.downloads().calls().len(), 1);
    assert!(
        matches!(&gateway.actions().calls()[0], WslAction::InstallPackage { name, .. } if name == "Ubuntu-copy")
    );
    assert!(!gateway.downloads().calls()[0].1.exists());
    assert_eq!(record.cancellation, CancellationKind::NonInterruptible);
}

#[gpui_kit::test]
fn legacy_install_downloads_then_reports_initialization_failure_without_unregistering(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let gateway = Arc::new(FakeWslGateway::default().with_snapshot(ready_snapshot("2.4.3")));
    gateway
        .actions()
        .fail_next(DomainError::new(ErrorKind::CommandFailed));
    let coordinator = setup(cx, &dir, gateway.clone());
    let id = start_install(
        &coordinator,
        cx,
        legacy_ubuntu("CanonicalGroupLimited.Ubuntu_79rhkp1fndgsc"),
        "Ubuntu-copy",
        dir.path().join("Ubuntu-copy"),
    );
    wait_task(&coordinator, cx, id, TaskState::Failed);
    assert_eq!(gateway.downloads().calls().len(), 1);
    assert_eq!(gateway.actions().calls().len(), 1);
    assert!(!matches!(
        gateway.actions().calls()[0],
        WslAction::Unregister(_)
    ));
    assert!(!gateway.downloads().calls()[0].1.exists());
}
