use std::{fs, path::Path};

use wsldesktop_core::{
    error::{ErrorKind, IoOperation},
    migration::{MigrationEngine, MigrationId, MigrationStage},
    persistence::{JsonStore, PersistenceWarning},
    settings::{AppSettings, WindowState},
    task::{TaskHistory, TaskId, TaskKind, TaskRecord, TaskTarget},
};

use crate::support::TestDir;

use super::common::{json_store, migration_tx};

fn store_dir() -> (TestDir, JsonStore) {
    let dir = TestDir::new();
    let store = json_store(&dir);
    (dir, store)
}

fn schema_version(dir: &TestDir, rel: &str) -> serde_json::Value {
    serde_json::from_slice::<serde_json::Value>(&fs::read(dir.path().join(rel)).unwrap()).unwrap()
        ["schema_version"]
        .clone()
}

#[test]
fn settings_can_be_atomically_replaced_and_loaded() {
    let (dir, store) = store_dir();
    let mut settings = AppSettings::new("local", None);
    store.save_settings(&settings).unwrap();
    settings.hide_wslc_nav = true;
    store.save_settings(&settings).unwrap();
    let loaded = store.load_settings(&AppSettings::default()).unwrap();
    assert_eq!(loaded.value(), &settings);
    assert!(loaded.warning().is_none());
    assert_eq!(schema_version(&dir, "settings.json"), 1);
}

#[test]
fn only_verified_completed_migrations_can_leave_the_active_journal() {
    let (dir, store) = store_dir();
    let mut tx = migration_tx("archive-test", r"C:\WSL\Ubuntu", r"D:\WSL\Ubuntu")
        .with_engine(MigrationEngine::Native);
    store.save_migration(&tx).unwrap();
    assert!(store.archive_migration(&tx).is_err());
    assert_eq!(
        store.load_migrations().unwrap().transactions(),
        &[tx.clone()]
    );
    tx.advance(MigrationStage::Importing).unwrap();
    tx.advance(MigrationStage::Verifying).unwrap();
    tx.confirm_verification(0, true).unwrap();
    tx.advance(MigrationStage::Completed).unwrap();
    store.save_migration(&tx).unwrap();
    store.archive_migration(&tx).unwrap();
    assert!(!dir.path().join("migrations/archive-test.json").exists());
    assert!(
        dir.path()
            .join("migrations/archive/archive-test.json")
            .is_file()
    );
    assert!(store.load_migrations().unwrap().transactions().is_empty());
    assert_eq!(store.load_migration(&tx.id).unwrap().value(), &Some(tx));
}

#[test]
fn migration_scan_loads_valid_journals_and_reports_corruption_without_discarding_other_transactions()
 {
    let (dir, store) = store_dir();
    let tx = migration_tx("valid-migration", r"C:\WSL\Ubuntu", r"D:\WSL\Ubuntu");
    store.save_migration(&tx).unwrap();
    fs::write(
        dir.path().join("migrations/broken.json"),
        b"invalid journal",
    )
    .unwrap();
    let scanned = store.load_migrations().unwrap();
    assert_eq!(scanned.transactions(), &[tx]);
    assert_eq!(scanned.warnings().len(), 1);
    assert!(!dir.path().join("migrations/broken.json").exists());
    assert_eq!(store.load_migrations().unwrap().warnings().len(), 1);
}

#[test]
fn missing_documents_return_defaults_without_warning_or_creating_files() {
    let (dir, store) = store_dir();
    let defaults = AppSettings::new("local", Some(Path::new("distributions")));
    let loaded = store.load_settings(&defaults).unwrap();
    assert_eq!(loaded.value(), &defaults);
    assert!(loaded.warning().is_none() && fs::read_dir(dir.path()).unwrap().next().is_none());
}

#[test]
fn corrupt_settings_are_quarantined_losslessly_and_observable() {
    let (dir, store) = store_dir();
    let path = dir.path().join("settings.json");
    let corrupt = b"{broken settings";
    fs::write(&path, corrupt).unwrap();
    let defaults = AppSettings::new("local", None);
    let loaded = store.load_settings(&defaults).unwrap();
    assert_eq!(loaded.value(), &defaults);
    let PersistenceWarning::CorruptDocument {
        path: original,
        quarantined_path,
    } = loaded.warning().unwrap();
    assert_eq!(original, &path);
    assert!(
        quarantined_path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("settings.json.corrupt.")
    );
    assert_eq!(fs::read(quarantined_path).unwrap(), corrupt);
    assert!(!path.exists());
    store.save_settings(loaded.value()).unwrap();
    assert_eq!(store.load_settings(&defaults).unwrap().value(), &defaults);
    assert_eq!(fs::read(quarantined_path).unwrap(), corrupt);
}

#[test]
fn unsupported_schema_is_preserved_without_quarantine_or_fallback() {
    let (dir, store) = store_dir();
    let bytes = br#"{"schema_version":2,"hide_wslc_nav":true}"#;
    let path = dir.path().join("settings.json");
    fs::write(&path, bytes).unwrap();
    assert_eq!(
        store
            .load_settings(&AppSettings::default())
            .unwrap_err()
            .kind(),
        &ErrorKind::UnsupportedSchema {
            found: 2,
            supported: 1
        }
    );
    assert_eq!(fs::read(path).unwrap(), bytes);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn malformed_schema_or_known_fields_trigger_quarantine() {
    for bytes in [
        br#"{"hide_wslc_nav":true}"#.as_slice(),
        br#"{"schema_version":1,"hide_wslc_nav":"true"}"#.as_slice(),
    ] {
        let (dir, store) = store_dir();
        fs::write(dir.path().join("settings.json"), bytes).unwrap();
        assert!(
            store
                .load_settings(&AppSettings::default())
                .unwrap()
                .warning()
                .is_some()
        );
    }
}

#[test]
fn earlier_settings_fields_use_spec_defaults() {
    let (dir, store) = store_dir();
    fs::write(
        dir.path().join("settings.json"),
        br#"{"schema_version":1,"hide_wslc_nav":true}"#,
    )
    .unwrap();
    let s = store
        .load_settings(&AppSettings::default())
        .unwrap()
        .into_parts()
        .0;
    assert!(s.hide_wslc_nav && s.update_check_enabled && !s.include_prerelease);
    assert_eq!(s.autostart_delay_secs, 5);
    assert!(s.autostart_start_minimized);
}

#[test]
fn window_history_and_migration_are_independent_versioned_documents() {
    let (dir, store) = store_dir();
    let mut window = WindowState::default();
    window.maximized = true;
    let history = TaskHistory::new(
        (0..60)
            .rev()
            .map(|id| {
                TaskRecord::new(
                    TaskId::new(id),
                    TaskKind::WslExport,
                    TaskTarget::WslDistro("Ubuntu".into()),
                )
            })
            .collect(),
    );
    let tx = migration_tx("tx-1", "source", "target");
    store.save_window_state(&window).unwrap();
    store.save_task_history(&history).unwrap();
    store.save_migration(&tx).unwrap();
    assert_eq!(store.load_window_state().unwrap().value(), &window);
    let loaded = store.load_task_history().unwrap().into_parts().0;
    assert_eq!(loaded.records().len(), 50);
    assert_eq!(loaded.records().first().unwrap().id, TaskId::new(59));
    assert_eq!(loaded.records().last().unwrap().id, TaskId::new(10));
    assert_eq!(
        store.load_migration(&tx.id).unwrap().value().as_ref(),
        Some(&tx)
    );
    for rel in [
        "window-state.json",
        "tasks-history.json",
        "migrations/tx-1.json",
    ] {
        assert_eq!(schema_version(&dir, rel), 1);
    }
}

#[test]
fn corrupt_migration_never_fabricates_a_valid_transaction() {
    let (dir, store) = store_dir();
    fs::create_dir(dir.path().join("migrations")).unwrap();
    fs::write(
        dir.path().join("migrations/tx-1.json"),
        b"corrupt transaction",
    )
    .unwrap();
    let loaded = store
        .load_migration(&MigrationId::new("tx-1").unwrap())
        .unwrap();
    assert!(loaded.value().is_none() && loaded.warning().is_some());
}

#[test]
fn failed_replacement_cleans_temporary_file_and_preserves_previous_bytes() {
    let (dir, store) = store_dir();
    let settings = AppSettings::new("local", None);
    store.save_settings(&settings).unwrap();
    let path = dir.path().join("settings.json");
    let before = fs::read(&path).unwrap();
    let retained = dir.path().join("settings.retained");
    fs::rename(&path, &retained).unwrap();
    fs::create_dir(&path).unwrap();
    assert!(matches!(
        store.save_settings(&settings).unwrap_err().kind(),
        ErrorKind::IoFailure {
            operation: IoOperation::Replace,
            ..
        }
    ));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    assert_eq!(fs::read(&retained).unwrap(), before);
    fs::remove_dir(&path).unwrap();
    fs::rename(retained, path).unwrap();
    assert_eq!(store.load_settings(&settings).unwrap().value(), &settings);
}

#[test]
fn migration_ids_cannot_escape_the_store_or_use_windows_device_names() {
    for id in ["", "../outside", "a/b", "a\\b", "a:b", "CON", "aux", "LPT1"] {
        assert!(MigrationId::new(id).is_err());
    }
    assert!(MigrationId::new("b1462c9d-1234-5678-9999-123456789abc").is_ok());
    assert!(serde_json::from_str::<MigrationId>(r#""../outside""#).is_err());
}

#[test]
fn migration_document_must_match_its_transaction_filename() {
    let (dir, store) = store_dir();
    store
        .save_migration(&migration_tx("tx-2", "source", "target"))
        .unwrap();
    fs::rename(
        dir.path().join("migrations/tx-2.json"),
        dir.path().join("migrations/tx-1.json"),
    )
    .unwrap();
    let loaded = store
        .load_migration(&MigrationId::new("tx-1").unwrap())
        .unwrap();
    assert!(loaded.value().is_none() && loaded.warning().is_some());
}

#[test]
fn an_unset_install_location_in_existing_settings_uses_the_bootstrap_default_without_a_write() {
    let (_dir, store) = store_dir();
    store.save_settings(&AppSettings::default()).unwrap();
    let path = store.root().path().join("settings.json");
    let original = fs::read(&path).unwrap();
    let defaults = AppSettings::new(Path::new(r"C:\Local"), Some(Path::new(r"D:\WSL")));
    let loaded = store.load_settings(&defaults).unwrap();
    assert_eq!(
        loaded.value().default_install_location.as_deref(),
        Some(Path::new(r"D:\WSL"))
    );
    assert_eq!(fs::read(path).unwrap(), original);
}
