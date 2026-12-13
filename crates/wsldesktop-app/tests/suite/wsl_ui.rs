use crate::support::{
    TestDir, UiFixture, UiFixtureOptions, contained, lock_ui, roundtrip_with_layout, wait_app,
    wait_until,
};
use gpui_kit::{
    MouseButton, ScrollDelta, TestAppContext, Window, point, px, size,
    test::{TestEventExt, TestQueryExt, TestWindowExt},
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::Duration,
};
use wsldesktop_app::{features::tasks::worker::TaskJob, services::AppServices};
use wsldesktop_core::{
    app_data_dir::AppDataSource,
    error::{DomainError, ErrorKind},
    migration::{
        DistroMetadata, MigrationEngine, MigrationId, MigrationStage, MigrationTransaction,
        WslVersion,
    },
    persistence::JsonStore,
    ports::{DistroState, FilePickerRequest, WslAction, WslDistro, WslEnvironment, WslSnapshot},
    resource_lock::ResourceLock,
    settings::{AppSettings, LocalePreference},
    task::{TaskId, TaskKind, TaskState, TaskTarget},
    task_engine::TaskRequest,
    test_support::FakeWslGateway,
    wsl_install::{GIB, OnlineDistro, OnlinePackage},
    wsl_lifecycle::ExportFormat,
};

const WIN_SIZES: [(f32, f32); 2] = [(960., 620.), (1280., 800.)];
const LOCALES: [LocalePreference; 2] = [LocalePreference::En, LocalePreference::ZhCn];

fn snapshot() -> WslSnapshot {
    let mut snap = WslSnapshot::default();
    snap.environment = WslEnvironment::Ready;
    snap.version = Some("3.0.5".into());
    let mut ubuntu = WslDistro::new("Ubuntu", WslVersion::Wsl2);
    ubuntu.is_default = true;
    ubuntu.registry_id = Some("ubuntu-id".into());
    ubuntu.base_path = Some(r"D:\WSL\Ubuntu\a-long-install-folder-with-spaces".into());
    ubuntu.flavor = Some("Ubuntu".into());
    ubuntu.os_version = Some("24.04".into());
    ubuntu.allocated_bytes = Some(1 << 30);
    ubuntu.capacity_bytes = Some(1 << 40);
    ubuntu.is_sparse = true;
    let mut managed = WslDistro::new("docker-desktop", WslVersion::Wsl2);
    managed.is_managed = true;
    managed.base_path = Some(r"D:\Docker".into());
    let mut orphan = WslDistro::new("Orphan", WslVersion::Wsl2);
    orphan.is_orphaned = true;
    snap.distros = vec![orphan, managed, ubuntu];
    snap
}

fn open_wsl(
    cx: &mut TestAppContext,
    snap: WslSnapshot,
    locale: LocalePreference,
    (w, h): (f32, f32),
    tx: Option<MigrationTransaction>,
) -> UiFixture {
    let dir = TestDir::new();
    if let Some(tx) = tx {
        JsonStore::new(dir.data_dir(AppDataSource::CommandLine))
            .save_migration(&tx)
            .unwrap();
    }
    let mut settings = AppSettings::new(dir.path(), None);
    settings.locale_preference = locale;
    let wsl = Arc::new(FakeWslGateway::default().with_snapshot(snap));
    let ui = UiFixture::open(
        cx,
        UiFixtureOptions {
            dir,
            dimensions: size(w, h),
            settings,
            wsl,
            ..Default::default()
        },
    );
    ui.click(cx, "nav-wsl");
    wait_app(cx, |cx| {
        ui.coordinator
            .read(cx)
            .stores()
            .wsl()
            .read(cx)
            .has_snapshot()
    });
    ui
}

fn open_menu_item(ui: &UiFixture, cx: &mut TestAppContext, menu: &'static str, label: &str) {
    ui.inspect(cx, |w, cx| {
        w.click(menu, cx);
        let p = w.find_by_label(label).bounds().center();
        w.pointer_down(p, MouseButton::Left, cx);
        w.pointer_up(p, MouseButton::Left, cx);
    });
    cx.run_until_parked();
}

fn wait_win(
    ui: &UiFixture,
    cx: &mut TestAppContext,
    desc: &str,
    mut pred: impl FnMut(&Window) -> bool,
) {
    wait_until(cx, desc, |cx| {
        let mut ready = false;
        ui.inspect(cx, |w, _| ready = pred(w));
        ready
    });
}

fn wait_enabled(ui: &UiFixture, cx: &mut TestAppContext, id: &'static str) {
    wait_win(ui, cx, id, |w| w.find(id).disabled() != Some(true));
}

fn wait_default_root(ui: &UiFixture, cx: &mut TestAppContext, expected: &Path) {
    wait_app(cx, |cx| {
        ui.coordinator
            .read(cx)
            .stores()
            .settings()
            .read(cx)
            .preferences()
            .default_install_location
            .as_deref()
            == Some(expected)
    });
}

fn wait_migrations(ui: &UiFixture, cx: &mut TestAppContext, empty: bool) {
    wait_app(cx, |cx| {
        ui.coordinator
            .read(cx)
            .stores()
            .wsl()
            .read(cx)
            .migrations()
            .is_empty()
            == empty
    });
}

fn ubuntu_online() -> OnlineDistro {
    OnlineDistro::new(
        "Ubuntu".into(),
        "Ubuntu".into(),
        OnlinePackage::Modern {
            url: "https://example.org/ubuntu.wsl".into(),
            sha256: [0; 32],
        },
    )
}

#[gpui_kit::test]
fn migration_dialog_fits_both_locales_and_engines_and_rejects_overlapping_paths(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    for dims in WIN_SIZES {
        for locale in LOCALES {
            for native in [true, false] {
                let mut snap = snapshot();
                snap.version = Some(if native { "2.7.12" } else { "2.7.11" }.into());
                let ui = open_wsl(cx, snap, locale, dims, None);
                wait_app(cx, |cx| {
                    ui.coordinator
                        .read(cx)
                        .stores()
                        .wsl()
                        .read(cx)
                        .is_migration_available("Ubuntu")
                });
                open_menu_item(
                    &ui,
                    cx,
                    "wsl-menu-Ubuntu",
                    &wsldesktop_ui::tr!("migration.action"),
                );
                ui.inspect(cx, |w, cx| {
                    contained(w, "main-window", &["migration-dialog"]);
                    contained(
                        w,
                        "migration-dialog",
                        &[
                            "migration-warning",
                            "migration-target",
                            "migration-cancel",
                            "migration-confirm",
                        ],
                    );
                    if !native {
                        contained(w, "migration-dialog", &["migration-staging"]);
                    }
                    assert!(
                        w.find("migration-cancel").bounds().right()
                            <= w.find("migration-confirm").bounds().left()
                    );
                    w.click("migration-target", cx);
                    w.press("ctrl-a", cx);
                    w.input(r"D:\WSL\Ubuntu", cx);
                });
                cx.run_until_parked();
                wait_win(&ui, cx, "migration path error", |w| {
                    w.find("migration-confirm").disabled() == Some(true)
                        && !w.find_all("migration-error").is_empty()
                });
                roundtrip_with_layout(
                    ui.handle,
                    &ui.coordinator,
                    cx,
                    &[
                        ("migration-cancel", "Cancel", "取消"),
                        ("migration-confirm", "Move", "迁移"),
                    ],
                    |w| {
                        contained(
                            w,
                            "migration-dialog",
                            &["migration-target", "migration-cancel", "migration-confirm"],
                        );
                        if !native {
                            contained(w, "migration-dialog", &["migration-staging"]);
                        }
                    },
                );
                ui.inspect(cx, |w, cx| {
                    w.press("enter", cx);
                    assert!(w.find("migration-dialog").visible());
                    w.press("escape", cx);
                });
                cx.run_until_parked();
                assert!(ui.wsl.actions().calls().is_empty());
                ui.close(cx);
            }
        }
    }
}

#[gpui_kit::test]
fn cold_start_migration_banner_is_present_on_overview_and_wsl_and_rollback_opens_a_confirmation(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    for dims in WIN_SIZES {
        for locale in LOCALES {
            let mut tx = MigrationTransaction::new(
                MigrationId::new("cold-start").unwrap(),
                "Ubuntu",
                r"D:\WSL\Ubuntu\a-long-install-folder-with-spaces",
                r"E:\WSL\Ubuntu",
                DistroMetadata::new(WslVersion::Wsl2),
            )
            .with_engine(MigrationEngine::ExportImport);
            tx.source_registry_id = Some("ubuntu-id".into());
            tx.target_name = Some("Ubuntu-copy".into());
            tx.staging_archive = Some(r"E:\migration-staging\backup.tar".into());
            let ui = open_wsl(cx, snapshot(), locale, dims, Some(tx));
            wait_migrations(&ui, cx, false);
            for nav in ["nav-overview", "nav-wsl"] {
                ui.click(cx, nav);
                ui.inspect(cx, |w, _| {
                    contained(w, "page-content", &["migration-recovery", "page-title"]);
                    let (recovery, title) = (
                        w.find("migration-recovery").bounds(),
                        w.find("page-title").bounds(),
                    );
                    if nav == "nav-overview" {
                        contained(w, "overview-banners", &["migration-recovery"]);
                        assert!(title.bottom() <= recovery.top());
                        assert!(w.find("overview-actions").bounds().bottom() <= recovery.top());
                    } else {
                        assert!(recovery.bottom() <= title.top());
                    }
                    assert!(w.find("migration-resume-cold-start").visible());
                    assert!(w.find("migration-rollback-cold-start").visible());
                });
            }
            let ((release, gate), (started, ready)) = (mpsc::channel(), mpsc::channel());
            let blocker = ui
                .coordinator
                .update(cx, |c, cx| {
                    c.submit(
                        TaskRequest::new(
                            TaskKind::WslExport,
                            TaskTarget::WslDistro("Other".into()),
                        ),
                        TaskJob::new(move |_| {
                            started.send(()).unwrap();
                            gate.recv_timeout(Duration::from_secs(5)).unwrap();
                            Ok(())
                        }),
                        cx,
                    )
                })
                .unwrap();
            wait_until(cx, "blocker started", |_| ready.try_recv().is_ok());
            let mid = MigrationId::new("cold-start").unwrap();
            let queued = ui
                .coordinator
                .update(cx, |c, cx| c.resume_wsl_migration(&mid, cx))
                .unwrap();
            ui.inspect(cx, |w, _| {
                assert_eq!(w.find("migration-resume-cold-start").disabled(), Some(true));
                assert_eq!(
                    w.find("migration-rollback-cold-start").disabled(),
                    Some(true)
                );
            });
            ui.coordinator
                .update(cx, |c, cx| c.cancel(queued, cx))
                .unwrap();
            release.send(()).unwrap();
            wait_app(cx, |cx| {
                !ui.coordinator
                    .read(cx)
                    .stores()
                    .tasks()
                    .read(cx)
                    .records()
                    .iter()
                    .any(|r| {
                        r.id == blocker && matches!(r.state, TaskState::Queued | TaskState::Running)
                    })
            });
            let lock = cx.read(|cx| {
                cx.global::<AppServices>()
                    .locks()
                    .try_acquire(
                        TaskId::new(999),
                        TaskKind::WslClone,
                        [ResourceLock::WslDistroExclusive("Ubuntu-copy".into())],
                    )
                    .unwrap()
            });
            cx.update(|cx| cx.refresh_windows());
            ui.inspect(cx, |w, _| {
                assert_eq!(w.find("migration-resume-cold-start").disabled(), Some(true));
                assert_eq!(
                    w.find("migration-rollback-cold-start").disabled(),
                    Some(true)
                );
            });
            drop(lock);
            cx.update(|cx| cx.refresh_windows());
            ui.host
                .paths()
                .fail_next(DomainError::new(ErrorKind::PermissionDenied));
            ui.click(cx, "migration-backup-cold-start");
            wait_win(&ui, cx, "notification shown", |w| {
                !w.find_all("notification").is_empty()
            });
            ui.inspect(cx, |w, cx| {
                w.click("migration-rollback-cold-start", cx);
                contained(w, "main-window", &["migration-rollback-dialog"]);
                contained(
                    w,
                    "migration-rollback-dialog",
                    &["migration-rollback-cancel", "migration-rollback-confirm"],
                );
                w.click("migration-rollback-cancel", cx);
            });
            cx.run_until_parked();
            assert!(ui.wsl.actions().calls().is_empty());
            ui.close(cx);
        }
    }
}

#[gpui_kit::test]
fn production_rows_group_protected_distros_and_keep_two_lines_inside_narrow_windows(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    for dims in WIN_SIZES {
        for locale in LOCALES {
            let ui = open_wsl(cx, snapshot(), locale, dims, None);
            ui.inspect(cx, |w, _| {
                contained(
                    w,
                    "wsl-view",
                    &[
                        "wsl-toolbar",
                        "wsl-row-Ubuntu",
                        "wsl-managed",
                        "wsl-row-docker-desktop",
                        "wsl-orphaned",
                        "wsl-row-Orphan",
                    ],
                );
                contained(
                    w,
                    "wsl-row-Ubuntu",
                    &["wsl-primary-Ubuntu", "wsl-secondary-Ubuntu"],
                );
                contained(
                    w,
                    "wsl-primary-Ubuntu",
                    &[
                        "wsl-name-Ubuntu",
                        "wsl-disk-Ubuntu",
                        "wsl-terminal-Ubuntu",
                        "wsl-toggle-Ubuntu",
                        "wsl-menu-Ubuntu",
                    ],
                );
                assert!(
                    w.find("wsl-secondary-Ubuntu").bounds().top()
                        >= w.find("wsl-primary-Ubuntu").bounds().bottom()
                );
                assert!(
                    w.find("wsl-name-Ubuntu").bounds().right()
                        <= w.find("wsl-disk-Ubuntu").bounds().left()
                );
                assert!(
                    w.find("wsl-row-Ubuntu").bounds().bottom()
                        <= w.find("wsl-managed").bounds().top()
                );
                assert!(
                    w.find("wsl-path-Ubuntu")
                        .label()
                        .unwrap()
                        .contains("a-long-install-folder")
                );
                assert_eq!(w.find("wsl-toggle-docker-desktop").disabled(), Some(true));
                assert_eq!(w.find("wsl-toggle-Orphan").disabled(), Some(true));
            });
            assert!(ui.wsl.actions().calls().is_empty());
            ui.close(cx);
        }
    }
}

#[gpui_kit::test]
fn completed_active_journal_offers_cleanup_and_disappears_after_archiving(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for locale in LOCALES {
        let mut tx = MigrationTransaction::new(
            MigrationId::new("cleanup-pending").unwrap(),
            "Ubuntu",
            r"D:\WSL\Ubuntu\a-long-install-folder-with-spaces",
            r"E:\WSL\Ubuntu",
            DistroMetadata::new(WslVersion::Wsl2),
        )
        .with_engine(MigrationEngine::Native);
        tx.source_registry_id = Some("ubuntu-id".into());
        tx.advance(MigrationStage::Importing).unwrap();
        tx.advance(MigrationStage::Verifying).unwrap();
        tx.confirm_verification(0, true).unwrap();
        tx.advance(MigrationStage::Completed).unwrap();
        let mut snap = snapshot();
        snap.distros
            .iter_mut()
            .find(|r| r.name == "Ubuntu")
            .unwrap()
            .base_path = Some(tx.target_path.clone());
        let ui = open_wsl(cx, snap, locale, (960., 620.), Some(tx));
        wait_migrations(&ui, cx, false);
        ui.inspect(cx, |w, cx| {
            assert_ne!(
                w.find("migration-resume-cleanup-pending").disabled(),
                Some(true)
            );
            assert_eq!(
                w.find("migration-rollback-cleanup-pending").disabled(),
                Some(true)
            );
            w.click("migration-resume-cleanup-pending", cx);
        });
        wait_migrations(&ui, cx, true);
        ui.inspect(cx, |w, _| {
            assert!(w.find_all("migration-recovery").is_empty())
        });
        assert!(matches!(
            ui.wsl.actions().calls().as_slice(),
            [WslAction::VerifyDefaultUid { .. }, WslAction::Stop(_)]
        ));
        ui.close(cx);
    }
}

#[gpui_kit::test]
fn unregister_requires_exact_typed_name_through_the_production_dialog(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for dims in WIN_SIZES {
        let ui = open_wsl(cx, snapshot(), LocalePreference::En, dims, None);
        open_menu_item(&ui, cx, "wsl-menu-Orphan", "Unregister and delete");
        ui.inspect(cx, |w, cx| {
            assert!(w.find("wsl-dialog").visible());
            assert_eq!(w.find("wsl-dialog-confirm").disabled(), Some(true));
            w.press("enter", cx);
            assert!(w.find("wsl-dialog").visible());
            w.click("wsl-typed-name", cx);
            w.input("orphan", cx);
            assert_eq!(w.find("wsl-dialog-confirm").disabled(), Some(true));
        });
        cx.run_until_parked();
        roundtrip_with_layout(
            ui.handle,
            &ui.coordinator,
            cx,
            &[
                ("wsl-dialog-cancel", "Cancel", "取消"),
                ("wsl-dialog-confirm", "Unregister", "永久注销"),
            ],
            |w| {
                contained(
                    w,
                    "wsl-dialog",
                    &["wsl-typed-name", "wsl-dialog-confirm", "wsl-dialog-cancel"],
                );
            },
        );
        ui.inspect(cx, |w, cx| {
            assert_eq!(w.find("wsl-typed-name").value(), Some("orphan"));
            assert_eq!(w.find("wsl-dialog-confirm").disabled(), Some(true));
            w.press("ctrl-a", cx);
            w.input("Orphan", cx);
            assert_ne!(w.find("wsl-dialog-confirm").disabled(), Some(true));
            w.press("enter", cx);
        });
        wait_app(cx, |_| !ui.wsl.actions().calls().is_empty());
        assert_eq!(
            ui.wsl.actions().calls(),
            vec![WslAction::Unregister("Orphan".into())]
        );
        ui.close(cx);
    }
}

#[gpui_kit::test]
fn missing_empty_and_service_guides_never_start_distros(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for (env, id) in [
        (WslEnvironment::NotInstalled, "wsl-missing"),
        (WslEnvironment::Ready, "wsl-empty"),
        (WslEnvironment::ServiceUnavailable, "wsl-service"),
    ] {
        for locale in LOCALES {
            let mut snap = WslSnapshot::default();
            snap.environment = env;
            let ui = open_wsl(cx, snap, locale, (960., 620.), None);
            ui.inspect(cx, |w, _| {
                assert!(w.find(id).visible());
                contained(w, "wsl-view", &[id, "wsl-toolbar"]);
                assert_eq!(
                    w.find("wsl-shutdown").disabled() == Some(true),
                    env != WslEnvironment::Ready
                );
            });
            assert!(ui.wsl.actions().calls().is_empty());
            ui.close(cx);
        }
    }
}

#[gpui_kit::test]
fn export_dialog_uses_the_native_picker_port_and_submits_the_selected_format(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    for dims in WIN_SIZES {
        let ui = open_wsl(cx, snapshot(), LocalePreference::En, dims, None);
        let archive = ui.dir.path().join("Ubuntu.vhdx");
        ui.host
            .file_picks()
            .push_response(Ok(Some(archive.clone())));
        open_menu_item(&ui, cx, "wsl-menu-Ubuntu", "Export");
        roundtrip_with_layout(
            ui.handle,
            &ui.coordinator,
            cx,
            &[
                ("wsl-dialog-cancel", "Cancel", "取消"),
                ("wsl-dialog-confirm", "Choose save location", "选择保存位置"),
            ],
            |w| {
                contained(
                    w,
                    "wsl-dialog",
                    &[
                        "wsl-format-vhdx",
                        "wsl-format-tar",
                        "wsl-format-tar.gz",
                        "wsl-dialog-confirm",
                        "wsl-dialog-cancel",
                    ],
                );
            },
        );
        ui.inspect(cx, |w, cx| {
            contained(
                w,
                "wsl-dialog",
                &[
                    "wsl-format-vhdx",
                    "wsl-format-tar",
                    "wsl-format-tar.gz",
                    "wsl-dialog-confirm",
                ],
            );
            w.click("wsl-dialog-confirm", cx);
        });
        wait_app(cx, |cx| {
            ui.coordinator
                .read(cx)
                .stores()
                .tasks()
                .read(cx)
                .records()
                .iter()
                .any(|r| r.state == TaskState::Succeeded)
        });
        assert!(matches!(
            &ui.host.file_picks().calls()[0],
            FilePickerRequest::Export { file_name, format: ExportFormat::Vhd, .. } if file_name == "Ubuntu.vhdx"
        ));
        assert_eq!(
            ui.wsl.actions().calls(),
            vec![WslAction::ExportFormatted {
                name: "Ubuntu".into(),
                archive,
                format: ExportFormat::Vhd
            }]
        );
        ui.close(cx);
    }
}

#[gpui_kit::test]
fn service_failure_keeps_registry_rows_and_host_folder_access_without_starting_wsl(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    let mut degraded = snapshot();
    degraded.environment = WslEnvironment::ServiceUnavailable;
    for distro in &mut degraded.distros {
        distro.state = DistroState::Unknown;
    }
    let ui = open_wsl(cx, degraded, LocalePreference::En, (960., 620.), None);
    ui.inspect(cx, |w, _| {
        assert!(w.find("wsl-service").visible());
        assert!(w.find("wsl-row-Ubuntu").visible());
        assert_eq!(w.find("wsl-terminal-Ubuntu").disabled(), Some(true));
        assert_eq!(w.find("wsl-toggle-Ubuntu").disabled(), Some(true));
        assert!(w.find("wsl-menu-Ubuntu").visible());
        contained(w, "wsl-view", &["wsl-row-Ubuntu"]);
        contained(
            w,
            "wsl-primary-Ubuntu",
            &[
                "wsl-terminal-Ubuntu",
                "wsl-toggle-Ubuntu",
                "wsl-menu-Ubuntu",
            ],
        );
        assert!(w.find("wsl-row-Ubuntu").bounds().top() >= w.find("wsl-service").bounds().bottom());
    });
    open_menu_item(&ui, cx, "wsl-menu-Ubuntu", "Open install folder");
    wait_app(cx, |_| !ui.host.paths().calls().is_empty());
    assert!(ui.wsl.actions().calls().is_empty());
    assert_eq!(
        ui.host.paths().calls(),
        vec![PathBuf::from(
            r"D:\WSL\Ubuntu\a-long-install-folder-with-spaces"
        )]
    );
    ui.close(cx);
}

#[gpui_kit::test]
fn default_install_location_save_uses_config_sync_and_retains_the_settings_draft(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    let ui = open_wsl(cx, snapshot(), LocalePreference::En, (960., 620.), None);
    let root = ui.dir.path().join("distros");
    ui.click(cx, "nav-settings");
    ui.type_into(
        cx,
        "settings-install-root-input",
        &root.display().to_string(),
    );
    wait_enabled(&ui, cx, "settings-install-root-save");
    ui.click(cx, "settings-install-root-save");
    wait_default_root(&ui, cx, &root);
    assert!(ui.wsl.actions().calls().is_empty());
    ui.close(cx);
}

#[gpui_kit::test]
fn local_import_wizard_blocks_overlapping_paths_and_submits_the_selected_archive(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    let ui = open_wsl(cx, snapshot(), LocalePreference::En, (960., 620.), None);
    let archive = ui.dir.path().join("Backup.tar.gz");
    let mut installed = snapshot();
    let mut imported = WslDistro::new("Imported", WslVersion::Wsl2);
    imported.base_path = Some(ui.dir.path().join("Imported"));
    installed.distros.push(imported);
    ui.wsl.set_snapshot_after_action(installed);
    std::fs::write(&archive, b"sanitized fixture").unwrap();
    ui.host
        .file_picks()
        .push_response(Ok(Some(archive.clone())));
    ui.click(cx, "wsl-import");
    ui.inspect(cx, |w, cx| {
        assert!(w.find("wsl-install-dialog").visible());
        contained(w, "main-window", &["wsl-install-dialog"]);
        contained(
            w,
            "wsl-install-fields",
            &["wsl-install-name", "wsl-install-location"],
        );
        w.click("wsl-install-pick-source", cx);
    });
    wait_app(cx, |_| !ui.host.file_picks().calls().is_empty());
    ui.type_into(cx, "wsl-install-name", "Imported");
    ui.type_into(cx, "wsl-install-location", r"D:\WSL\Ubuntu");
    ui.inspect(cx, |w, _| {
        assert_eq!(
            w.find("wsl-install-location").value(),
            Some(r"D:\WSL\Ubuntu")
        )
    });
    ui.wait_for(cx, "wsl-install-error");
    ui.inspect(cx, |w, cx| {
        assert_eq!(w.find("wsl-install-confirm").disabled(), Some(true));
        w.press("enter", cx);
        assert!(w.find("wsl-install-dialog").visible());
    });
    ui.type_into(
        cx,
        "wsl-install-location",
        &ui.dir.path().join("Imported").display().to_string(),
    );
    wait_enabled(&ui, cx, "wsl-install-confirm");
    ui.press(cx, "enter");
    wait_app(cx, |_| !ui.wsl.actions().calls().is_empty());
    assert!(matches!(
        &ui.wsl.actions().calls()[0],
        WslAction::Import { archive: selected, .. } if selected == &archive
    ));
    wait_app(cx, |cx| {
        ui.coordinator
            .read(cx)
            .stores()
            .wsl()
            .read(cx)
            .snapshot()
            .distros
            .iter()
            .any(|d| d.name == "Imported")
    });
    ui.inspect(cx, |w, _| assert!(w.find("wsl-row-Imported").visible()));
    ui.close(cx);
}

#[gpui_kit::test]
fn saving_the_wizard_default_location_updates_the_settings_editor(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let ui = open_wsl(cx, snapshot(), LocalePreference::En, (960., 620.), None);
    let location = ui.dir.path().join("NewRoot");
    ui.click(cx, "wsl-import");
    ui.type_into(
        cx,
        "wizard-install-root-input",
        &location.display().to_string(),
    );
    wait_enabled(&ui, cx, "wizard-install-root-save");
    ui.click(cx, "wizard-install-root-save");
    wait_default_root(&ui, cx, &location);
    ui.press(cx, "escape");
    ui.click(cx, "nav-settings");
    ui.inspect(cx, |w, _| {
        assert_eq!(
            w.find("settings-install-root-input").value(),
            Some(location.display().to_string().as_str())
        )
    });
    assert_eq!(ui.host.install_locations().calls(), vec![location]);
    assert!(ui.wsl.actions().calls().is_empty());
    ui.close(cx);
}

#[gpui_kit::test]
fn install_dialog_fits_both_window_sizes_and_locales(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for dims in WIN_SIZES {
        for locale in LOCALES {
            let ui = open_wsl(cx, snapshot(), locale, dims, None);
            ui.click(cx, "wsl-import");
            roundtrip_with_layout(
                ui.handle,
                &ui.coordinator,
                cx,
                &[
                    ("wsl-install-cancel", "Cancel", "取消"),
                    ("wsl-install-confirm", "Import", "导入"),
                ],
                |w| {
                    contained(
                        w,
                        "wsl-install-dialog",
                        &["wsl-install-fields", "wsl-install-actions"],
                    );
                    contained(
                        w,
                        "wsl-install-fields",
                        &["wsl-install-name", "wsl-install-location"],
                    );
                },
            );
            ui.inspect(cx, |w, _| {
                contained(w, "main-window", &["wsl-install-dialog"]);
                contained(
                    w,
                    "wsl-install-dialog",
                    &["wsl-install-actions", "wsl-install-fields"],
                );
                contained(
                    w,
                    "wsl-install-fields",
                    &["wsl-install-name", "wsl-install-location"],
                );
                contained(
                    w,
                    "wsl-install-actions",
                    &["wsl-install-confirm", "wsl-install-cancel"],
                );
                assert!(
                    w.find("wsl-install-confirm").bounds().left()
                        > w.find("wsl-install-cancel").bounds().right()
                );
            });
            ui.press(cx, "escape");
            ui.close(cx);
        }
    }
}

#[gpui_kit::test]
fn old_wsl_hides_config_sync_and_saves_only_the_app_default_location(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let mut legacy = snapshot();
    legacy.version = Some("2.3.26".into());
    let ui = open_wsl(cx, legacy, LocalePreference::En, (960., 620.), None);
    let location = ui.dir.path().join("legacy-root");
    ui.click(cx, "nav-settings");
    ui.inspect(cx, |w, _| {
        assert!(w.try_find("settings-install-root-sync").is_none())
    });
    ui.type_into(
        cx,
        "settings-install-root-input",
        &location.display().to_string(),
    );
    ui.click(cx, "settings-install-root-save");
    wait_default_root(&ui, cx, &location);
    assert!(ui.host.install_locations().calls().is_empty());
    ui.click(cx, "nav-wsl");
    ui.click(cx, "wsl-import");
    ui.inspect(cx, |w, _| {
        assert!(w.try_find("wizard-install-root-sync").is_none())
    });
    ui.close(cx);
}

#[gpui_kit::test]
fn online_install_wizard_suggests_a_unique_name_then_refreshes_after_enter_submission(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    let ui = open_wsl(cx, snapshot(), LocalePreference::En, (960., 620.), None);
    ui.wsl.online().set_response(vec![ubuntu_online()]);
    let mut after = snapshot();
    let mut installed = WslDistro::new("Ubuntu-2", WslVersion::Wsl2);
    installed.base_path = Some(ui.dir.path().join("wsl").join("Ubuntu-2"));
    after.distros.push(installed);
    ui.wsl.set_snapshot_after_action(after);
    ui.click(cx, "wsl-install");
    wait_enabled(&ui, cx, "wsl-install-confirm");
    ui.inspect(cx, |w, cx| {
        assert_eq!(w.find("wsl-install-name").value(), Some("Ubuntu-2"));
        let expected = ui
            .dir
            .path()
            .join("wsl")
            .join("Ubuntu-2")
            .display()
            .to_string();
        assert_eq!(
            w.find("wsl-install-location").value(),
            Some(expected.as_str())
        );
        w.click("wsl-install-name", cx);
        w.press("enter", cx);
    });
    ui.wait_for(cx, "wsl-row-Ubuntu-2");
    assert_eq!(ui.wsl.downloads().calls().len(), 1);
    assert!(matches!(
        &ui.wsl.actions().calls()[0],
        WslAction::InstallPackage { name, .. } if name == "Ubuntu-2"
    ));
    ui.close(cx);
}

#[gpui_kit::test]
fn failed_install_keeps_the_error_and_cleanup_guidance_in_the_production_wizard(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    let ui = open_wsl(cx, snapshot(), LocalePreference::En, (960., 620.), None);
    ui.wsl.online().set_response(vec![ubuntu_online()]);
    ui.wsl
        .actions()
        .fail_next(DomainError::new(ErrorKind::CommandFailed));
    ui.click(cx, "wsl-install");
    wait_enabled(&ui, cx, "wsl-install-confirm");
    ui.click(cx, "wsl-install-confirm");
    ui.wait_for(cx, "wsl-install-task-error");
    ui.inspect(cx, |w, cx| {
        assert!(w.find("wsl-install-cleanup-guidance").visible());
        assert!(w.find("wsl-install-error-log").visible());
        contained(w, "main-window", &["wsl-install-result"]);
        w.click("wsl-install-view-log", cx);
    });
    cx.run_until_parked();
    ui.inspect(cx, |w, cx| {
        assert!(w.find("task-log-view").visible());
        w.press("escape", cx);
    });
    cx.run_until_parked();
    assert_eq!(ui.wsl.actions().calls().len(), 1);
    assert!(
        !ui.wsl
            .actions()
            .calls()
            .iter()
            .any(|a| matches!(a, WslAction::Unregister(_)))
    );
    ui.click(cx, "wsl-install-result-close");
    ui.close(cx);
}

#[gpui_kit::test]
fn in_place_import_requires_explicit_disk_deletion_consent(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let ui = open_wsl(cx, snapshot(), LocalePreference::En, (1280., 800.), None);
    let source_dir = ui.dir.path().join("original-disk");
    std::fs::create_dir(&source_dir).unwrap();
    let archive = source_dir.join("ext4.vhdx");
    std::fs::write(&archive, b"synthetic disk fixture").unwrap();
    ui.host
        .file_picks()
        .push_response(Ok(Some(archive.clone())));
    ui.click(cx, "wsl-import");
    ui.click(cx, "wsl-install-pick-source");
    wait_win(&ui, cx, "source picked", |w| {
        w.find("wsl-install-source")
            .value()
            .is_some_and(|v| v.ends_with("ext4.vhdx"))
    });
    let scroll_fields = |ui: &UiFixture, cx: &mut TestAppContext| {
        ui.inspect(cx, |w, cx| {
            w.scroll(
                "wsl-install-fields",
                ScrollDelta::Pixels(point(px(0.), px(-350.))),
                cx,
            )
        });
        cx.run_until_parked();
    };
    scroll_fields(&ui, cx);
    ui.click(cx, "wsl-install-advanced");
    scroll_fields(&ui, cx);
    ui.click(cx, "wsl-install-in-place");
    wait_win(&ui, cx, "in-place confirm", |w| {
        w.try_find("wsl-install-in-place-confirm").is_some()
    });
    ui.inspect(cx, |w, _| {
        assert_eq!(w.find("wsl-install-confirm").disabled(), Some(true))
    });
    scroll_fields(&ui, cx);
    ui.click(cx, "wsl-install-in-place-confirm");
    wait_enabled(&ui, cx, "wsl-install-confirm");
    ui.click(cx, "wsl-install-confirm");
    wait_app(cx, |_| !ui.wsl.actions().calls().is_empty());
    assert!(matches!(
        &ui.wsl.actions().calls()[0],
        WslAction::ImportInPlace { archive: selected, .. } if selected == &archive
    ));
    assert!(archive.exists());
    ui.close(cx);
}

#[gpui_kit::test]
fn online_wizard_blocks_insufficient_space_and_allows_the_warning_range(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let ui = open_wsl(cx, snapshot(), LocalePreference::En, (960., 620.), None);
    ui.wsl.set_available_disk_space(GIB);
    ui.wsl.online().set_response(vec![ubuntu_online()]);
    ui.click(cx, "wsl-install");
    wait_win(&ui, cx, "space error", |w| {
        w.try_find("wsl-install-error").is_some()
    });
    ui.inspect(cx, |w, _| {
        assert_eq!(w.find("wsl-install-confirm").disabled(), Some(true))
    });
    assert!(ui.wsl.downloads().calls().is_empty());
    ui.wsl.set_available_disk_space(3 * GIB);
    ui.type_into(cx, "wsl-install-name", "SpaceChecked");
    wait_win(&ui, cx, "space warning allowed", |w| {
        w.find("wsl-install-confirm").disabled() != Some(true)
            && w.try_find("wsl-install-space-warning").is_some()
    });
    ui.click(cx, "wsl-install-confirm");
    wait_app(cx, |_| !ui.wsl.actions().calls().is_empty());
    assert_eq!(ui.wsl.downloads().calls().len(), 1);
    ui.close(cx);
}
