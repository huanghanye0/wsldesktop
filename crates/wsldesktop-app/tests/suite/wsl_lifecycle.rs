use crate::support::{ServiceSetup, TestDir, install_coordinator, wait_app, wait_until};
use gpui_kit::{Entity, TestAppContext};
use std::{
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};
use wsldesktop_app::{coordinator::AppCoordinator, services::AppServices};
use wsldesktop_core::{
    diagnostic::{CommandEngine, CommandId, DiagnosticContext},
    error::{DomainError, DomainResult, ErrorKind},
    migration::WslVersion,
    ports::{
        CancellationToken, DistroState, ElevatedAction, LegacyCompactionSupport, WslAction,
        WslDistro, WslEnvironment, WslGateway, WslSnapshot,
    },
    resource_lock::ResourceLock,
    task::{CancellationKind, TaskId, TaskKind, TaskOutcome, TaskRecord, TaskState},
    test_support::{FakeHostIntegration, FakeWslGateway},
    wsl_lifecycle::{DistroCommand, WslConfirmation},
};

fn setup(
    cx: &mut TestAppContext,
    dir: &TestDir,
    wsl: Arc<dyn WslGateway>,
    host: Arc<FakeHostIntegration>,
) -> Entity<AppCoordinator> {
    cx.executor().allow_parking();
    cx.update(gpui_kit::init);
    install_coordinator(
        cx,
        dir,
        ServiceSetup {
            wsl,
            host,
            ..Default::default()
        },
    )
}

fn setup_default(
    cx: &mut TestAppContext,
    dir: &TestDir,
    wsl: Arc<dyn WslGateway>,
) -> Entity<AppCoordinator> {
    setup(cx, dir, wsl, Arc::default())
}

fn wait_task(
    cx: &mut TestAppContext,
    coordinator: &Entity<AppCoordinator>,
    id: TaskId,
) -> TaskRecord {
    wait_app(cx, |cx| {
        coordinator
            .read(cx)
            .stores()
            .tasks()
            .read(cx)
            .records()
            .iter()
            .any(|r| r.id == id && !matches!(r.state, TaskState::Running | TaskState::Queued))
    });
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

fn run_sparse_compact(
    cx: &mut TestAppContext,
    coordinator: &Entity<AppCoordinator>,
    distro: WslDistro,
) -> TaskRecord {
    let id = coordinator
        .update(cx, |c, cx| {
            c.compact_wsl(
                distro,
                true,
                WslConfirmation::default().with_sparse_compaction(),
                cx,
            )
        })
        .unwrap();
    wait_task(cx, coordinator, id)
}

fn refresh_wsl(cx: &mut TestAppContext, coordinator: &Entity<AppCoordinator>) {
    let wsl = coordinator.read_with(cx, |c, _| c.stores().wsl().clone());
    wsl.update(cx, |s, cx| s.request_refresh(cx));
    wait_app(cx, |cx| wsl.read(cx).has_snapshot());
}

fn sparse_fixture(version: &str) -> (WslDistro, Arc<FakeWslGateway>) {
    let mut distro = WslDistro::new("Ubuntu", WslVersion::Wsl2);
    distro.is_sparse = true;
    let mut snap = WslSnapshot::default();
    snap.environment = WslEnvironment::Ready;
    snap.version = Some(version.into());
    snap.distros.push(distro.clone());
    let gateway = Arc::new(FakeWslGateway::default().with_snapshot(snap));
    gateway.disk_usage().push_response(Ok(Some(4096)));
    gateway.disk_usage().push_response(Ok(Some(1024)));
    (distro, gateway)
}

fn legacy_compaction_setup(
    dir: &TestDir,
) -> (
    WslDistro,
    WslSnapshot,
    Arc<FakeWslGateway>,
    Arc<FakeHostIntegration>,
) {
    let (mut distro, gateway) = sparse_fixture("2.8.0");
    distro.is_sparse = false;
    distro.disk_path = Some(dir.path().join("ext4.vhdx"));
    let mut snap = gateway.discover().unwrap();
    snap.distros = vec![distro.clone()];
    gateway.discovery().push_response(Ok(snap.clone()));
    let host = Arc::new(
        FakeHostIntegration::default().with_compaction_support(LegacyCompactionSupport::Available),
    );
    (distro, snap, gateway, host)
}

fn sharing_diag(id: u64, sparse: &str, out: &str) -> DiagnosticContext {
    DiagnosticContext::new(
        CommandId::new(id),
        CommandEngine::Wsl,
        "wsl.exe",
        ["--manage", "Ubuntu", "--set-sparse", sparse],
    )
    .with_exit_code(-1)
    .with_output(out, "")
}

#[gpui_kit::test]
fn clone_restores_only_source_uid_and_low_flags_and_reports_destination(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut source = WslDistro::new("Ubuntu", WslVersion::Wsl2);
    source.default_uid = 1000;
    source.flags = 15;
    source.is_default = true;
    let mut snap = WslSnapshot::default();
    snap.environment = WslEnvironment::Ready;
    snap.version = Some("3.0.5".into());
    snap.distros.push(source.clone());
    let gateway = Arc::new(FakeWslGateway::default().with_snapshot(snap));
    let coordinator = setup_default(cx, &dir, gateway.clone());
    let location = dir.path().join("copy");
    let id = coordinator
        .update(cx, |c, cx| {
            c.clone_wsl(
                source,
                "Ubuntu-copy".into(),
                location.clone(),
                WslConfirmation::default(),
                cx,
            )
        })
        .unwrap();
    let record = wait_task(cx, &coordinator, id);
    let actions = gateway.actions().calls();
    assert_eq!(actions.len(), 3);
    assert!(matches!(&actions[0], WslAction::ExportFormatted { name, .. } if name == "Ubuntu"));
    assert!(
        matches!(&actions[1], WslAction::Import { name, location: dst, .. } if name == "Ubuntu-copy" && dst == &location)
    );
    assert_eq!(
        actions[2],
        WslAction::RestoreCloneMetadata {
            name: "Ubuntu-copy".into(),
            default_uid: 1000,
            flags: 7
        }
    );
    assert_eq!(record.state, TaskState::Succeeded);
    assert_eq!(
        record.outcome,
        Some(TaskOutcome::Clone {
            name: "Ubuntu-copy".into(),
            location
        })
    );
    assert!(cx.read(|cx| {
        coordinator
            .read(cx)
            .stores()
            .settings()
            .read(cx)
            .preferences()
            .autostart_wsl_distros
            .is_empty()
    }));
    assert!(
        !dir.path()
            .join("clone-tmp")
            .read_dir()
            .unwrap()
            .any(|e| e.is_ok())
    );
}

#[gpui_kit::test]
fn compaction_restores_sparse_without_unsafe_after_3_0_1_and_reports_physical_bytes(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let (distro, gateway) = sparse_fixture("3.0.2");
    let coordinator = setup_default(cx, &dir, gateway.clone());
    let record = run_sparse_compact(cx, &coordinator, distro);
    assert_eq!(
        gateway.actions().calls(),
        vec![
            WslAction::SetSparse {
                name: "Ubuntu".into(),
                enabled: false,
                allow_unsafe: false
            },
            WslAction::Compact("Ubuntu".into()),
            WslAction::SetSparse {
                name: "Ubuntu".into(),
                enabled: true,
                allow_unsafe: false
            },
        ]
    );
    assert_eq!(record.state, TaskState::Succeeded);
    assert_eq!(
        record.outcome,
        Some(TaskOutcome::DiskCompaction {
            before_bytes: 4096,
            after_bytes: 1024
        })
    );
}

#[gpui_kit::test]
fn failed_compaction_still_restores_sparse_with_version_required_unsafe(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (distro, gateway) = sparse_fixture("2.9.8");
    gateway.actions().push_response(Ok(()));
    gateway
        .actions()
        .fail_next(DomainError::new(ErrorKind::CommandFailed));
    let coordinator = setup_default(cx, &dir, gateway.clone());
    let record = run_sparse_compact(cx, &coordinator, distro);
    assert_eq!(
        gateway.actions().calls().last(),
        Some(&WslAction::SetSparse {
            name: "Ubuntu".into(),
            enabled: true,
            allow_unsafe: true
        })
    );
    assert_eq!(record.state, TaskState::Failed);
    assert_eq!(
        record.error.as_ref().unwrap().kind(),
        &ErrorKind::CommandFailed
    );
    assert!(cx.read(|cx| {
        coordinator
            .read(cx)
            .stores()
            .wsl()
            .read(cx)
            .warnings()
            .next()
            .is_none()
    }));
}

#[gpui_kit::test]
fn sparse_restore_failure_remains_visible_after_task_completion(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (distro, gateway) = sparse_fixture("3.0.1");
    gateway.actions().push_response(Ok(()));
    gateway.actions().push_response(Ok(()));
    gateway
        .actions()
        .fail_next(DomainError::new(ErrorKind::CommandFailed));
    let coordinator = setup_default(cx, &dir, gateway.clone());
    run_sparse_compact(cx, &coordinator, distro);
    assert_eq!(
        gateway.actions().calls().last(),
        Some(&WslAction::SetSparse {
            name: "Ubuntu".into(),
            enabled: true,
            allow_unsafe: true
        })
    );
    cx.read(|cx| {
        assert_eq!(
            coordinator
                .read(cx)
                .stores()
                .wsl()
                .read(cx)
                .warnings()
                .next()
                .unwrap()
                .kind(),
            &ErrorKind::SparseRestoreFailed {
                distro: "Ubuntu".into()
            }
        )
    });
}

#[gpui_kit::test]
fn failed_sparse_disable_returns_original_error_without_false_sparse_restore_failure(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let (distro, gateway) = sparse_fixture("3.0.5");
    gateway
        .actions()
        .fail_next(
            DomainError::new(ErrorKind::CommandFailed).with_diagnostic(sharing_diag(
                126,
                "false",
                "Wsl/Service/ERROR_SHARING_VIOLATION",
            )),
        );
    let mut other = WslDistro::new("Alpine", WslVersion::Wsl2);
    other.state = DistroState::Running;
    let mut snap = WslSnapshot::default();
    snap.environment = WslEnvironment::Ready;
    snap.version = Some("3.0.5".into());
    snap.distros.extend([distro.clone(), other]);
    gateway.discovery().set_response(snap);
    let coordinator = setup_default(cx, &dir, gateway.clone());
    let record = run_sparse_compact(cx, &coordinator, distro);
    assert_eq!(
        gateway.actions().calls(),
        vec![WslAction::SetSparse {
            name: "Ubuntu".into(),
            enabled: false,
            allow_unsafe: false
        }]
    );
    assert_eq!(record.state, TaskState::Failed);
    let error = record.error.as_ref().unwrap();
    assert_eq!(error.kind(), &ErrorKind::CommandFailed);
    assert_eq!(
        error.diagnostic().map(|d| d.command_id()),
        Some(CommandId::new(126))
    );
    assert!(cx.read(|cx| {
        coordinator
            .read(cx)
            .stores()
            .wsl()
            .read(cx)
            .warnings()
            .next()
            .is_none()
    }));
}

#[gpui_kit::test]
fn sparse_restore_failure_preserves_command_diagnostic_context(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (distro, gateway) = sparse_fixture("3.0.5");
    gateway.actions().push_response(Ok(()));
    gateway.actions().push_response(Ok(()));
    gateway.actions().fail_next(
        DomainError::new(ErrorKind::CommandFailed).with_diagnostic(sharing_diag(
            128,
            "true",
            "restore failed",
        )),
    );
    let coordinator = setup_default(cx, &dir, gateway.clone());
    let record = run_sparse_compact(cx, &coordinator, distro);
    let error = record.error.as_ref().unwrap();
    assert_eq!(
        error.kind(),
        &ErrorKind::SparseRestoreFailed {
            distro: "Ubuntu".into()
        }
    );
    assert_eq!(
        error.diagnostic().map(|d| d.command_id()),
        Some(CommandId::new(128))
    );
}

#[gpui_kit::test]
fn compaction_shuts_down_idle_vm_on_sharing_violation_when_no_other_distro_is_running(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let (distro, gateway) = sparse_fixture("3.0.5");
    gateway
        .actions()
        .fail_next(
            DomainError::new(ErrorKind::CommandFailed).with_diagnostic(sharing_diag(
                201,
                "false",
                "Wsl/Service/ERROR_SHARING_VIOLATION",
            )),
        );
    let coordinator = setup_default(cx, &dir, gateway.clone());
    let record = run_sparse_compact(cx, &coordinator, distro);
    assert_eq!(
        gateway.actions().calls(),
        vec![
            WslAction::SetSparse {
                name: "Ubuntu".into(),
                enabled: false,
                allow_unsafe: false
            },
            WslAction::Shutdown,
            WslAction::SetSparse {
                name: "Ubuntu".into(),
                enabled: false,
                allow_unsafe: false
            },
            WslAction::Compact("Ubuntu".into()),
            WslAction::SetSparse {
                name: "Ubuntu".into(),
                enabled: true,
                allow_unsafe: false
            },
        ]
    );
    assert_eq!(record.state, TaskState::Succeeded);
}

#[gpui_kit::test]
fn locked_distro_rejects_lifecycle_and_clone_before_any_gateway_call(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (distro, gateway) = sparse_fixture("3.0.5");
    let coordinator = setup_default(cx, &dir, gateway.clone());
    let guard = cx.read(|cx| {
        cx.global::<AppServices>()
            .locks()
            .try_acquire(
                TaskId::new(99),
                TaskKind::DiskCompaction,
                [ResourceLock::WslDistroExclusive("ubuntu".into())],
            )
            .unwrap()
    });
    let err = coordinator
        .update(cx, |c, cx| {
            c.instant_wsl(
                distro.clone(),
                DistroCommand::Start,
                WslConfirmation::default(),
                cx,
            )
        })
        .unwrap_err();
    assert!(matches!(err.kind(), ErrorKind::ResourceLocked { .. }));
    let err = coordinator
        .update(cx, |c, cx| {
            c.clone_wsl(
                distro,
                "copy".into(),
                dir.path().join("copy"),
                WslConfirmation::default(),
                cx,
            )
        })
        .unwrap_err();
    assert!(matches!(err.kind(), ErrorKind::ResourceLocked { .. }));
    assert!(gateway.actions().calls().is_empty());
    assert!(gateway.discovery().calls().is_empty());
    drop(guard);
}

struct GatedGateway {
    fake: Arc<FakeWslGateway>,
    gate_import: bool,
    entered: mpsc::SyncSender<()>,
    release: Mutex<mpsc::Receiver<()>>,
}
impl WslGateway for GatedGateway {
    fn discover(&self) -> DomainResult<WslSnapshot> {
        self.fake.discover()
    }
    fn execute(&self, action: &WslAction, cancellation: &CancellationToken) -> DomainResult<()> {
        if matches!(action, WslAction::Import { .. }) && self.gate_import
            || matches!(action, WslAction::ExportFormatted { .. }) && !self.gate_import
        {
            self.entered.send(()).unwrap();
            let _ = self.release.lock().unwrap().recv();
        }
        self.fake.execute(action, cancellation)
    }
}

#[gpui_kit::test]
fn clone_switches_cancellation_before_entering_import_and_cleans_export_on_cancel(
    cx: &mut TestAppContext,
) {
    for gate_import in [false, true] {
        let dir = TestDir::new();
        let (distro, fake) = sparse_fixture("3.0.5");
        let ((entered, ready), (release, gate)) = (mpsc::sync_channel(1), mpsc::channel());
        let gateway = Arc::new(GatedGateway {
            fake: fake.clone(),
            gate_import,
            entered,
            release: Mutex::new(gate),
        });
        let coordinator = setup_default(cx, &dir, gateway);
        let id = coordinator
            .update(cx, |c, cx| {
                c.clone_wsl(
                    distro,
                    "copy".into(),
                    dir.path().join("copy"),
                    WslConfirmation::default(),
                    cx,
                )
            })
            .unwrap();
        wait_until(cx, "clone phase entered", |_| ready.try_recv().is_ok());
        let result = coordinator.update(cx, |c, cx| c.cancel(id, cx));
        if gate_import {
            assert_eq!(result.unwrap_err().kind(), &ErrorKind::NonInterruptible);
            cx.read(|cx| {
                let tasks = coordinator.read(cx).stores().tasks().read(cx);
                assert!(tasks.is_quit_blocked());
                assert_eq!(
                    tasks
                        .records()
                        .iter()
                        .find(|r| r.id == id)
                        .unwrap()
                        .cancellation,
                    CancellationKind::NonInterruptible
                );
            });
        } else {
            result.unwrap();
        }
        release.send(()).unwrap();
        wait_task(cx, &coordinator, id);
        assert_eq!(
            fake.actions()
                .calls()
                .iter()
                .any(|a| matches!(a, WslAction::Import { .. })),
            gate_import
        );
        assert!(
            dir.path()
                .join("clone-tmp")
                .read_dir()
                .unwrap()
                .next()
                .is_none()
        );
    }
}

#[gpui_kit::test]
fn legacy_compaction_uses_only_typed_elevation_and_uac_cancel_is_neutral(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (distro, snap, gateway, host) = legacy_compaction_setup(&dir);
    host.elevations()
        .fail_next(DomainError::new(ErrorKind::UacCancelled));
    let coordinator = setup(cx, &dir, gateway.clone(), host.clone());
    refresh_wsl(cx, &coordinator);
    gateway.discovery().push_response(Ok(snap));
    let id = coordinator
        .update(cx, |c, cx| {
            c.compact_wsl(distro.clone(), false, WslConfirmation::default(), cx)
        })
        .unwrap();
    let record = wait_task(cx, &coordinator, id);
    assert_eq!(
        host.elevations().calls(),
        vec![ElevatedAction::OptimizeVhdCompact {
            vhdx_path: distro.disk_path.unwrap()
        }]
    );
    assert_eq!(gateway.actions().calls(), vec![WslAction::Shutdown]);
    assert_eq!(record.state, TaskState::Cancelled);
}

#[gpui_kit::test]
fn shutdown_releases_keepalive_on_its_blocking_worker(cx: &mut TestAppContext) {
    struct ThreadRecordingHandle(mpsc::Sender<std::thread::ThreadId>);
    impl Drop for ThreadRecordingHandle {
        fn drop(&mut self) {
            let _ = self.0.send(std::thread::current().id());
        }
    }
    let dir = TestDir::new();
    let (_, gateway) = sparse_fixture("3.0.5");
    let coordinator = setup_default(cx, &dir, gateway.clone());
    refresh_wsl(cx, &coordinator);
    let (dropped, observed) = mpsc::channel();
    let ui_thread = std::thread::current().id();
    cx.update(|cx| {
        cx.global_mut::<AppServices>()
            .register_keepalive("Ubuntu", ThreadRecordingHandle(dropped))
    });
    coordinator
        .update(cx, |c, cx| c.shutdown_wsl(WslConfirmation::default(), cx))
        .unwrap();
    assert_ne!(
        observed.recv_timeout(Duration::from_secs(3)).unwrap(),
        ui_thread
    );
    wait_until(cx, "shutdown action", |_| {
        !gateway.actions().calls().is_empty()
    });
    assert_eq!(gateway.actions().calls(), vec![WslAction::Shutdown]);
}

#[gpui_kit::test]
fn legacy_shutdown_failure_prevents_elevated_compaction(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (distro, snap, gateway, host) = legacy_compaction_setup(&dir);
    gateway
        .actions()
        .fail_next(DomainError::new(ErrorKind::CommandFailed));
    let coordinator = setup(cx, &dir, gateway.clone(), host.clone());
    refresh_wsl(cx, &coordinator);
    gateway.discovery().push_response(Ok(snap));
    let id = coordinator
        .update(cx, |c, cx| {
            c.compact_wsl(distro, false, WslConfirmation::default(), cx)
        })
        .unwrap();
    let record = wait_task(cx, &coordinator, id);
    assert_eq!(gateway.actions().calls(), vec![WslAction::Shutdown]);
    assert!(host.elevations().calls().is_empty());
    assert_eq!(record.state, TaskState::Failed);
}
