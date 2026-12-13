#[cfg(windows)]
use crate::support::create_dir_junction;
use crate::support::{TestDir, cmd_out, ok_out, push_ok, wsl_gateway};
use std::{
    fmt::Debug,
    fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use wsldesktop_adapters::{
    configuration::ConfigFile, host::NativeHostIntegration, wsl::NativeWslGateway,
    wsl_config::WslConfigFile,
};
use wsldesktop_core::{
    configuration::{
        ConfigDocument, ConfigFormat, ConfigSnapshot, ConfigSourceApproval, DefaultUserApproval,
        GuestConfigRequest, HostConfigKind, HostConfigRequest, IniChange, WslcSetting,
    },
    error::{DomainResult, ErrorKind},
    migration::WslVersion,
    ports::{DistroState, HostIntegration, RegistryDistro, RegistryPort, WslDistro, WslGateway},
    test_support::{FakeCommandRunner, FakeDiskMetadataPort},
    wsl_config::WslConfigDocument,
};

fn cfg_file(
    name: &str,
    format: ConfigFormat,
    initial: Option<&[u8]>,
) -> (TestDir, PathBuf, PathBuf, ConfigFile) {
    let dir = TestDir::new("cfg");
    let path = dir.join(name);
    let backups = dir.join("backups");
    if let Some(bytes) = initial {
        fs::write(&path, bytes).unwrap();
    }
    let file = ConfigFile::new(path.clone(), backups.clone(), format);
    (dir, path, backups, file)
}

fn wsl_conf(bytes: &[u8]) -> ConfigSnapshot {
    ConfigSnapshot::from_bytes(ConfigFormat::WslConf, Some(bytes.to_vec())).unwrap()
}

fn assert_conflict<T: Debug>(result: DomainResult<T>) {
    assert_eq!(result.unwrap_err().kind(), &ErrorKind::ConfigConflict);
}

fn assert_terminated(runner: &FakeCommandRunner) {
    assert_eq!(
        runner.calls().last().unwrap().args(),
        ["--terminate", "Ubuntu"]
    );
}

fn queue_guest_probe(runner: &FakeCommandRunner, stopped: bool) {
    let state = if stopped { "Stopped" } else { "Running" };
    runner.push_response(Ok(ok_out(format!(
        "NAME STATE VERSION\n* Ubuntu {state} 2\n"
    ))));
    push_ok(runner, &[b"WSL version: 3.0.5\n", b"Default Version: 2\n"]);
}

fn guest_gateway(
    dir: &TestDir,
    stopped: bool,
) -> (NativeWslGateway, Arc<FakeCommandRunner>, GuestConfigRequest) {
    let runner = Arc::new(FakeCommandRunner::default());
    queue_guest_probe(&runner, stopped);
    let mut registry = RegistryDistro::new("config-test-id", "Ubuntu", dir.path());
    registry.flags = 8;
    let mut distro = WslDistro::new("Ubuntu", WslVersion::Wsl2);
    if !stopped {
        distro.state = DistroState::Running;
    }
    distro.registry_id = Some("config-test-id".into());
    distro.base_path = Some(dir.path().to_owned());
    distro.flags = 8;
    (
        wsl_gateway(runner.clone(), vec![registry]),
        runner,
        GuestConfigRequest::new(distro, dir.join("config-backups")),
    )
}

#[test]
fn host_config_save_preserves_source_and_records_a_previewable_backup() {
    let original = b"# keep\n[wsl2]\nmemory=8GB # note\nunknown=untouched\n";
    let (dir, path, _, file) = cfg_file(".wslconfig", ConfigFormat::WslConfig, Some(original));
    let snapshot = file.load().unwrap();
    let doc = WslConfigDocument::from_bytes(snapshot.bytes().unwrap().to_vec()).unwrap();
    let bytes = doc
        .with_changes(&[IniChange::set("wsl2", "memory", "4GB")])
        .unwrap();
    let saved = file.save(&snapshot, &bytes).unwrap();
    assert_eq!(
        saved.bytes().unwrap(),
        b"# keep\n[wsl2]\nmemory=4GB # note\nunknown=untouched\n"
    );
    assert_eq!(fs::read(&path).unwrap(), saved.bytes().unwrap());
    let backups = file.backups().unwrap();
    assert_eq!(backups.len(), 1);
    assert!(backups[0].id().timestamp_ms() > 0);
    assert_eq!(
        file.preview_backup(&backups[0]).unwrap().bytes().unwrap(),
        original
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn guest_edit_copies_preserve_source_and_reject_missing_or_oversized_files_without_commands() {
    let dir = TestDir::new("cfg");
    let runner = Arc::new(FakeCommandRunner::default());
    let host = NativeHostIntegration::new(runner.clone());
    let copies = dir.join("config-edit-copies");
    let source = "# keep\r\n[network]\r\nhostname=copy\r\n";
    let first = host.create_guest_config_copy(&copies, source).unwrap();
    let second = host.create_guest_config_copy(&copies, source).unwrap();
    assert_ne!(first, second);
    assert_eq!(first.parent(), Some(copies.as_path()));
    assert_eq!(fs::read(&first).unwrap(), source.as_bytes());
    assert_eq!(fs::read(&second).unwrap(), source.as_bytes());
    assert_eq!(
        host.load_guest_config_copy(&first)
            .unwrap()
            .document()
            .source_text(),
        source
    );
    assert!(
        host.load_guest_config_copy(&copies.join("missing.conf"))
            .is_err()
    );
    assert!(
        host.create_guest_config_copy(&copies, &"#".repeat(1_048_577))
            .is_err()
    );
    assert_eq!(fs::read_dir(&copies).unwrap().count(), 2);
    fs::write(&first, vec![b'#'; 1_048_577]).unwrap();
    assert!(host.load_guest_config_copy(&first).is_err());
    assert!(runner.calls().is_empty());
}

#[test]
fn missing_host_config_stays_absent_until_save_and_rotation_can_restore_the_oldest_retained_backup()
{
    let dir = TestDir::new("cfg");
    let path = dir.join("wslc/settings.yaml");
    let backup_path = dir.join("config-backups/wslc-settings");
    let file = ConfigFile::new(
        path.clone(),
        backup_path.clone(),
        ConfigFormat::WslcSettings,
    );
    let absent = file.load().unwrap();
    assert_eq!(absent.fingerprint(), None);
    assert!(!path.parent().unwrap().exists());
    assert!(file.backups().unwrap().is_empty() && !backup_path.exists());
    let mut current = file
        .save(&absent, b"session:\n  idleTimeout: 30\n")
        .unwrap();
    assert!(!backup_path.exists());
    let mut versions = Vec::new();
    for timeout in 40..47 {
        versions.push(current.bytes().unwrap().to_vec());
        current = file
            .save(
                &current,
                format!("session:\n  idleTimeout: {timeout}\n").as_bytes(),
            )
            .unwrap();
    }
    let backups = file.backups().unwrap();
    assert_eq!(backups.len(), 5);
    assert_eq!(fs::read_dir(&backup_path).unwrap().count(), 5);
    for (ix, backup) in backups.iter().enumerate() {
        assert_eq!(
            file.preview_backup(backup).unwrap().bytes().unwrap(),
            versions[6 - ix]
        );
    }
    let restored = file.restore(&current, &backups[4]).unwrap();
    assert_eq!(restored.bytes().unwrap(), versions[2]);
    assert_eq!(fs::read(&path).unwrap(), versions[2]);
    assert_eq!(fs::read_dir(&backup_path).unwrap().count(), 5);
}

#[test]
fn host_config_external_changes_are_rejected_before_backup_or_staging() {
    let (dir, path, backups, file) = cfg_file(
        ".wslconfig",
        ConfigFormat::WslConfig,
        Some(b"[wsl2]\nmemory=4GB\n"),
    );
    let snapshot = file.load().unwrap();
    let external = b"[wsl2]\nmemory=6GB\n# external\n";
    fs::write(&path, external).unwrap();
    assert_conflict(file.save(&snapshot, b"[wsl2]\nmemory=8GB\n"));
    assert_eq!(fs::read(&path).unwrap(), external);
    assert!(!backups.exists());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn changed_backup_is_rejected_and_a_noop_save_does_not_rotate_backups() {
    let (dir, path, backup_path, file) = cfg_file(
        ".wslconfig",
        ConfigFormat::WslConfig,
        Some(b"[wsl2]\nmemory=8GB\n"),
    );
    let current = file.load().unwrap();
    let saved = file.save(&current, b"[wsl2]\nmemory=4GB\n").unwrap();
    let backups = file.backups().unwrap();
    let unchanged = file.save(&saved, saved.bytes().unwrap()).unwrap();
    assert_eq!(unchanged.fingerprint(), saved.fingerprint());
    assert_eq!(file.backups().unwrap(), backups);
    fs::write(
        backup_path.join(backups[0].id().file_name()),
        b"[wsl2]\nmemory=12GB\n",
    )
    .unwrap();
    assert_conflict(file.preview_backup(&backups[0]));
    assert_conflict(file.restore(&saved, &backups[0]));
    assert_eq!(fs::read(&path).unwrap(), saved.bytes().unwrap());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn yaml_save_preserves_existing_unknown_keys_but_rejects_new_application_metadata() {
    let original = b"session:\n  idleTimeout: 30\nfuture: {keep: untouched}\n";
    let (_dir, path, backups, file) =
        cfg_file("settings.yaml", ConfigFormat::WslcSettings, Some(original));
    let snapshot = file.load().unwrap();
    let metadata =
        b"session:\n  idleTimeout: 60\nfuture: {keep: untouched}\nwsldesktop: {schema_version: 1}\n";
    assert!(file.save(&snapshot, metadata).is_err());
    assert_eq!(fs::read(&path).unwrap(), original);
    assert!(!backups.exists());
    let saved = file
        .save(
            &snapshot,
            b"session:\n  idleTimeout: 60\nfuture: {keep: untouched}\n",
        )
        .unwrap();
    assert_eq!(fs::read(&path).unwrap(), saved.bytes().unwrap());
}

#[test]
fn malformed_yaml_is_backed_up_before_a_valid_repair_and_still_uses_cas() {
    let original = b"\xef\xbb\xbf# keep\r\nsession: [\r\n";
    let (_dir, path, _, file) =
        cfg_file("settings.yaml", ConfigFormat::WslcSettings, Some(original));
    let snapshot = file.load().unwrap();
    assert_eq!(snapshot.bytes(), Some(original.as_slice()));
    let repaired = b"\xef\xbb\xbf# keep\r\nsession:\r\n  cpuCount: 2\r\n";
    let saved = file.save(&snapshot, repaired).unwrap();
    assert_eq!(saved.bytes(), Some(repaired.as_slice()));
    let backups = file.backups().unwrap();
    assert_eq!(backups.len(), 1);
    assert_eq!(
        file.preview_backup(&backups[0]).unwrap().bytes(),
        Some(original.as_slice())
    );
    assert!(file.save(&snapshot, b"session:\n  cpuCount: 4\n").is_err());
    assert_eq!(fs::read(&path).unwrap(), repaired);
}

#[test]
fn unknown_yaml_source_requires_exact_approval_and_preserves_validation_and_cas() {
    let original = b"credentialStore: wincred\n";
    let (_dir, path, _, file) =
        cfg_file("settings.yaml", ConfigFormat::WslcSettings, Some(original));
    let snapshot = file.load().unwrap();
    let source = b"credentialStore: file\nfuture: {enabled: true}\n";
    let approval = ConfigSourceApproval::new(
        &ConfigSnapshot::from_bytes(ConfigFormat::WslcSettings, Some(source.to_vec())).unwrap(),
    )
    .unwrap();
    assert!(file.save(&snapshot, source).is_err());
    assert!(
        file.save_source(
            &snapshot,
            b"credentialStore: file\nother: true\n",
            &approval
        )
        .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), original);
    let invalid = ConfigSnapshot::from_bytes(
        ConfigFormat::WslcSettings,
        Some(b"session: {cpuCount: 0}\nfuture: true\n".to_vec()),
    )
    .unwrap();
    assert!(ConfigSourceApproval::new(&invalid).is_err());
    file.save_source(&snapshot, source, &approval).unwrap();
    assert_eq!(fs::read(&path).unwrap(), source);
    assert_eq!(file.backups().unwrap().len(), 1);
    let external = b"credentialStore: wincred\nexternal: true\n";
    fs::write(&path, external).unwrap();
    assert!(file.save_source(&snapshot, source, &approval).is_err());
    assert_eq!(fs::read(&path).unwrap(), external);
}

#[test]
fn yaml_backup_restore_can_recover_unknown_keys_missing_from_the_current_file() {
    let original = b"session:\n  idleTimeout: 30\nfuture: keep # original\n";
    let (_dir, path, _, file) =
        cfg_file("settings.yaml", ConfigFormat::WslcSettings, Some(original));
    let snapshot = file.load().unwrap();
    file.save(
        &snapshot,
        b"session:\n  idleTimeout: 60\nfuture: keep # original\n",
    )
    .unwrap();
    let backup = file.backups().unwrap().remove(0);
    fs::write(&path, b"session:\n  idleTimeout: 90\n").unwrap();
    let restored = file.restore(&file.load().unwrap(), &backup).unwrap();
    assert_eq!(restored.bytes().unwrap(), original);
    assert_eq!(fs::read(&path).unwrap(), original);
}

#[test]
fn host_configuration_ports_use_separate_backup_scopes_without_starting_processes() {
    let dir = TestDir::new("cfg");
    let runner = Arc::new(FakeCommandRunner::default());
    let host = NativeHostIntegration::new(runner.clone())
        .with_wsl_config(dir.join(".wslconfig"))
        .with_wslc_settings(dir.join("wslc/settings.yaml"));
    for (kind, original, updated) in [
        (
            HostConfigKind::WslConfig,
            b"[wsl2]\nmemory=8GB\n".as_slice(),
            b"[wsl2]\nmemory=4GB\n".as_slice(),
        ),
        (
            HostConfigKind::WslcSettings,
            b"session:\n  idleTimeout: 30\n".as_slice(),
            b"session:\n  idleTimeout: 60\n".as_slice(),
        ),
    ] {
        let req = HostConfigRequest::new(kind, dir.join("config-backups"));
        let absent = host.load_host_config(&req).unwrap();
        let first = host.save_host_config(&req, &absent, original).unwrap();
        let saved = host.save_host_config(&req, &first, updated).unwrap();
        let backups = host.host_config_backups(&req).unwrap();
        assert_eq!(backups.len(), 1);
        assert_eq!(
            host.preview_host_config_backup(&req, &backups[0])
                .unwrap()
                .bytes()
                .unwrap(),
            original
        );
        assert_eq!(
            host.restore_host_config(&req, &saved, &backups[0])
                .unwrap()
                .bytes()
                .unwrap(),
            original
        );
    }
    assert!(dir.join("config-backups/wslconfig").is_dir());
    assert!(dir.join("config-backups/wslc-settings").is_dir());
    assert!(runner.calls().is_empty());
}

#[test]
fn a_configuration_larger_than_the_read_limit_is_rejected_before_any_write() {
    let original = b"[wsl2]\nmemory=8GB\n";
    let (_dir, path, backups, file) =
        cfg_file(".wslconfig", ConfigFormat::WslConfig, Some(original));
    let current = file.load().unwrap();
    assert!(file.save(&current, &vec![b'#'; 1_048_577]).is_err());
    assert_eq!(fs::read(&path).unwrap(), original);
    assert!(!backups.exists());
}

#[test]
fn guest_config_read_requires_wakeup_consent_and_restores_a_stopped_distro() {
    let dir = TestDir::new("cfg");
    let (gateway, runner, request) = guest_gateway(&dir, true);
    assert_eq!(
        gateway.load_distro_config(&request).unwrap_err().kind(),
        &ErrorKind::ConfirmationRequired
    );
    assert!(
        runner
            .calls()
            .iter()
            .all(|c| !c.args().iter().any(|a| a == "-d" || a == "--distribution"))
    );
    queue_guest_probe(&runner, true);
    let original = b"\xef\xbb\xbf# keep\r\n[boot]\r\nsystemd=false\r\n";
    push_ok(&runner, &[original, b""]);
    let loaded = gateway.load_distro_config(&request.with_wakeup()).unwrap();
    assert_eq!(loaded.bytes().unwrap(), original);
    assert_terminated(&runner);
}

#[test]
fn guest_config_save_checks_the_user_pipes_normalized_bytes_and_restores_stopped_state() {
    let dir = TestDir::new("cfg");
    let (gateway, runner, request) = guest_gateway(&dir, true);
    let original = b"\xef\xbb\xbf# keep\r\n[user]\r\ndefault=old\r\nunknown=untouched\r\n";
    push_ok(&runner, &[original, b"1000\n", b"", b""]);
    let saved = gateway
        .save_distro_config(
            &request.clone().with_wakeup(),
            &wsl_conf(original),
            b"\xef\xbb\xbf# keep\r\n[user]\r\ndefault=alice\r\nunknown=untouched\r\n",
        )
        .unwrap();
    assert_eq!(
        saved.bytes().unwrap(),
        b"# keep\n[user]\ndefault=alice\nunknown=untouched\n"
    );
    let calls = runner.calls();
    assert!(calls.iter().any(|c| {
        c.args()
            .ends_with(&["id".into(), "-u".into(), "alice".into()])
    }));
    assert_eq!(
        calls.iter().find(|c| c.stdin().is_some()).unwrap().stdin(),
        saved.bytes()
    );
    assert_terminated(&runner);
    let backups = gateway.distro_config_backups(&request).unwrap();
    assert_eq!(backups.len(), 1);
    assert_eq!(
        gateway
            .preview_distro_config_backup(&request, &backups[0])
            .unwrap()
            .bytes()
            .unwrap(),
        original
    );
    assert_eq!(runner.calls().len(), calls.len());
}

#[test]
fn guest_config_reports_both_the_operation_error_and_failed_stop_restoration() {
    let dir = TestDir::new("cfg");
    let (gateway, runner, request) = guest_gateway(&dir, true);
    runner.push_response(Ok(cmd_out(1, b"", b"read denied")));
    runner.push_response(Ok(cmd_out(1, b"", b"terminate failed")));
    let error = gateway
        .load_distro_config(&request.with_wakeup())
        .unwrap_err();
    let ErrorKind::StoppedStateRestoreFailed {
        distro,
        operation_error,
        restore_error,
    } = error.kind()
    else {
        panic!("{error:?}");
    };
    assert_eq!(distro, "Ubuntu");
    let op = operation_error.as_ref().unwrap();
    assert_eq!(op.kind(), &ErrorKind::CommandFailed);
    assert!(op.diagnostic().is_some());
    assert_eq!(restore_error.kind(), &ErrorKind::CommandFailed);
    assert!(restore_error.diagnostic().is_some());
}

#[test]
fn guest_config_conflicts_and_invalid_users_do_not_replace_the_source() {
    let original = b"[user]\ndefault=alice\n";
    let expected = wsl_conf(original);
    let dir = TestDir::new("cfg");
    let (gateway, runner, request) = guest_gateway(&dir, true);
    push_ok(&runner, &[b"[user]\ndefault=external\n", b""]);
    assert_conflict(gateway.save_distro_config(
        &request.clone().with_wakeup(),
        &expected,
        b"[user]\ndefault=bob\n",
    ));
    assert!(gateway.distro_config_backups(&request).unwrap().is_empty());
    queue_guest_probe(&runner, true);
    runner.push_response(Ok(ok_out(original)));
    runner.push_response(Ok(cmd_out(1, b"", b"id: bob: no such user")));
    runner.push_response(Ok(ok_out(b"")));
    assert_eq!(
        gateway
            .save_distro_config(
                &request.clone().with_wakeup(),
                &expected,
                b"[user]\ndefault=bob\n"
            )
            .unwrap_err()
            .kind(),
        &ErrorKind::DefaultUserUnverified { user: "bob".into() }
    );
    assert!(gateway.distro_config_backups(&request).unwrap().is_empty());
    assert!(runner.calls().iter().all(|cmd| cmd.stdin().is_none()));
    assert_terminated(&runner);
}

#[test]
fn unverified_default_user_requires_source_bound_approval_and_still_restores_stopped_state() {
    let dir = TestDir::new("cfg");
    let (gateway, runner, request) = guest_gateway(&dir, true);
    let original = b"[user]\ndefault=alice\n";
    let source = b"\xef\xbb\xbf# keep\r\n[user]\r\ndefault=bob\r\n";
    let approval = DefaultUserApproval::new(request.distro(), &wsl_conf(source)).unwrap();
    let approved = request.with_wakeup().with_default_user_approval(approval);
    runner.push_response(Ok(ok_out(original)));
    runner.push_response(Ok(cmd_out(1, b"", b"id: bob: no such user")));
    push_ok(&runner, &[b"", b""]);
    let saved = gateway
        .save_distro_config(&approved, &wsl_conf(original), source)
        .unwrap();
    assert_eq!(
        saved.bytes(),
        Some(b"# keep\n[user]\ndefault=bob\n".as_slice())
    );
    assert_eq!(gateway.distro_config_backups(&approved).unwrap().len(), 1);
    for (candidate, status, error) in [
        (
            b"# keep\n[user]\ndefault=carol\n".as_slice(),
            1,
            ErrorKind::DefaultUserUnverified {
                user: "carol".into(),
            },
        ),
        (
            b"# keep\n[user]\ndefault=bob\n[boot]\nsystemd=true\n".as_slice(),
            1,
            ErrorKind::DefaultUserUnverified { user: "bob".into() },
        ),
        (
            b"# keep\n[user]\ndefault=bob\n[boot]\nsystemd=true\n".as_slice(),
            127,
            ErrorKind::CommandFailed,
        ),
    ] {
        queue_guest_probe(&runner, true);
        runner.push_response(Ok(ok_out(saved.bytes().unwrap())));
        runner.push_response(Ok(cmd_out(status, b"", b"id failed")));
        runner.push_response(Ok(ok_out(b"")));
        assert_eq!(
            gateway
                .save_distro_config(&approved, &saved, candidate)
                .unwrap_err()
                .kind(),
            &error
        );
        assert_terminated(&runner);
    }
    let calls = runner.calls();
    assert_eq!(calls.iter().filter(|c| c.stdin().is_some()).count(), 1);
    assert_eq!(
        calls
            .iter()
            .filter(|c| c.args().iter().any(|a| a == "id"))
            .count(),
        4
    );
    assert_eq!(gateway.distro_config_backups(&approved).unwrap().len(), 1);
}

#[test]
fn guest_config_late_conflicts_are_structured_and_backup_restore_uses_the_same_safe_channel() {
    let original = b"# keep\n[boot]\nsystemd=false\n";
    let dir = TestDir::new("cfg");
    let (gateway, runner, request) = guest_gateway(&dir, false);
    runner.push_response(Ok(ok_out(original)));
    runner.push_response(Ok(cmd_out(44, b"", b"")));
    assert_conflict(gateway.save_distro_config(
        &request,
        &wsl_conf(original),
        b"# keep\n[boot]\nsystemd=true\n",
    ));
    let backup = gateway.distro_config_backups(&request).unwrap().remove(0);
    let newer = b"# keep\n[boot]\nsystemd=true\n";
    queue_guest_probe(&runner, false);
    push_ok(&runner, &[newer, b""]);
    let restored = gateway
        .restore_distro_config(&request, &wsl_conf(newer), &backup)
        .unwrap();
    assert_eq!(restored.bytes().unwrap(), original);
    assert_eq!(runner.calls().last().unwrap().stdin().unwrap(), original);
    assert_eq!(gateway.distro_config_backups(&request).unwrap().len(), 2);
}

#[test]
fn guest_config_does_not_stop_a_same_named_distro_registered_during_the_operation() {
    struct ReplacedRegistry {
        directory: PathBuf,
        reads: AtomicU64,
    }
    impl RegistryPort for ReplacedRegistry {
        fn list_wsl_distros(&self) -> DomainResult<Vec<RegistryDistro>> {
            let id = if self.reads.fetch_add(1, Ordering::Relaxed) == 0 {
                "original"
            } else {
                "replacement"
            };
            let mut distro = RegistryDistro::new(id, "Ubuntu", &self.directory);
            distro.flags = 8;
            Ok(vec![distro])
        }
    }
    let dir = TestDir::new("cfg");
    let runner = Arc::new(FakeCommandRunner::default());
    queue_guest_probe(&runner, true);
    runner.push_response(Ok(ok_out(b"[boot]\nsystemd=true\n")));
    let gateway = NativeWslGateway::new(
        runner.clone(),
        Arc::new(ReplacedRegistry {
            directory: dir.path().to_owned(),
            reads: AtomicU64::new(0),
        }),
        Arc::new(FakeDiskMetadataPort::default()),
        "wsl.exe",
    );
    let mut distro = WslDistro::new("Ubuntu", WslVersion::Wsl2);
    distro.registry_id = Some("original".into());
    distro.base_path = Some(dir.path().to_owned());
    distro.flags = 8;
    let request = GuestConfigRequest::new(distro, dir.join("backups")).with_wakeup();
    let error = gateway.load_distro_config(&request).unwrap_err();
    let ErrorKind::StoppedStateRestoreFailed { restore_error, .. } = error.kind() else {
        panic!("{error:?}");
    };
    assert_eq!(restore_error.kind(), &ErrorKind::ConfigConflict);
    assert!(
        !runner
            .calls()
            .iter()
            .any(|c| c.args().iter().any(|a| a == "--terminate"))
    );
}

#[cfg(windows)]
#[test]
fn windows_build_detection_reads_the_native_version_without_subprocesses() {
    let runner = Arc::new(FakeCommandRunner::default());
    let host = NativeHostIntegration::new(runner.clone());
    assert!(host.windows_build_number().unwrap() >= 10240);
    assert!(runner.calls().is_empty());
}

#[test]
fn restoring_native_defaults_backs_up_the_original_and_rejects_external_changes() {
    let original = b"session:\n  storagePath: 'D:\\Existing'\ncredentialStore: file\n";
    let (_dir, path, _, file) =
        cfg_file("settings.yaml", ConfigFormat::WslcSettings, Some(original));
    let expected = file.load().unwrap();
    let defaults = ConfigFormat::WslcSettings.default_source();
    let saved = file.save(&expected, defaults.as_bytes()).unwrap();
    let ConfigDocument::WslcSettings(document) = saved.document() else {
        panic!("Expected YAML");
    };
    for setting in WslcSetting::ALL {
        assert_eq!(document.value(setting).unwrap(), None);
    }
    let backups = file.backups().unwrap();
    assert_eq!(backups.len(), 1);
    assert_eq!(
        file.preview_backup(&backups[0]).unwrap().bytes(),
        Some(original.as_slice())
    );
    let external = b"session: {cpuCount: 2}\n# external\n";
    fs::write(&path, external).unwrap();
    assert_conflict(file.save(&saved, defaults.as_bytes()));
    assert_eq!(fs::read(&path).unwrap(), external);
    assert_eq!(file.backups().unwrap().len(), 1);
}

#[test]
fn install_root_write_preserves_source_backup_and_other_settings() {
    let dir = TestDir::new("wslconfig");
    let original = b"# keep\r\n[general]\r\ncustom=42\r\n[wsl2]\r\nmemory=8GB\r\n";
    let path = dir.write(".wslconfig", original);
    let backups = dir.join("config-backups");
    let file = WslConfigFile::new(path.clone(), backups.clone());
    let snapshot = file.load().unwrap().unwrap();
    let location = dir.join("distros");
    file.set_install_location(&location, Some(snapshot.fingerprint()))
        .unwrap();
    assert_eq!(
        file.load().unwrap().unwrap().install_location().unwrap(),
        Some(location)
    );
    assert_eq!(fs::read(backups.join("1.bak")).unwrap(), original);
    let updated = fs::read_to_string(&path).unwrap();
    assert!(updated.starts_with("# keep\r\n[general]\r\n"));
    assert!(updated.contains("custom=42\r\n[wsl2]\r\nmemory=8GB\r\n"));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn external_edit_blocks_save_without_creating_backups_or_staging() {
    let dir = TestDir::new("wslconfig");
    let path = dir.write(".wslconfig", b"[wsl2]\nmemory=4GB\n");
    let file = WslConfigFile::new(path.clone(), dir.join("backups"));
    let snapshot = file.load().unwrap().unwrap();
    let changed = b"[wsl2]\nmemory=8GB\n";
    fs::write(&path, changed).unwrap();
    assert_conflict(file.set_install_location(&dir.join("distros"), Some(snapshot.fingerprint())));
    assert_eq!(fs::read(&path).unwrap(), changed);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn new_config_requires_absent_snapshot_and_keeps_only_five_previous_versions() {
    let dir = TestDir::new("wslconfig");
    let path = dir.join(".wslconfig");
    let backups = dir.join("backups");
    let file = WslConfigFile::new(path.clone(), backups.clone());
    assert!(file.load().unwrap().is_none());
    file.set_install_location(&dir.join("root0"), None).unwrap();
    assert!(!backups.exists());
    assert_conflict(file.set_install_location(&dir.join("other"), None));
    let mut versions = Vec::new();
    for ix in 1..=7 {
        versions.push(fs::read(&path).unwrap());
        let snapshot = file.load().unwrap().unwrap();
        file.set_install_location(&dir.join(format!("root{ix}")), Some(snapshot.fingerprint()))
            .unwrap();
    }
    for ix in 1..=5 {
        assert_eq!(
            fs::read(backups.join(format!("{ix}.bak"))).unwrap(),
            versions[7 - ix]
        );
    }
    assert_eq!(fs::read_dir(&backups).unwrap().count(), 5);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn source_and_backup_directory_links_are_rejected_without_changing_the_target() {
    let dir = TestDir::new("wslconfig");
    let real = dir.join("real");
    fs::create_dir(&real).unwrap();
    let linked = dir.join("linked");
    #[cfg(windows)]
    create_dir_junction(&linked, &real);
    #[cfg(unix)]
    std::os::unix::fs::symlink(&real, &linked).unwrap();
    let original = b"[wsl2]\nmemory=4GB\n";
    let path = real.join(".wslconfig");
    fs::write(&path, original).unwrap();
    assert!(
        WslConfigFile::new(linked.join(".wslconfig"), dir.join("backups"))
            .load()
            .is_err()
    );
    let file = WslConfigFile::new(path.clone(), linked.clone());
    let snapshot = file.load().unwrap().unwrap();
    assert!(
        file.set_install_location(&dir.join("distros"), Some(snapshot.fingerprint()))
            .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), original);
    assert_eq!(fs::read_dir(&real).unwrap().count(), 1);
    #[cfg(windows)]
    fs::remove_dir(&linked).unwrap();
}
