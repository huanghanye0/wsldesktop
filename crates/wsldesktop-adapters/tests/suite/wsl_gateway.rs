use crate::support::{TestDir, args_of, cancelled, cmd_out, ok_out, push_ok, wsl_gateway};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use wsldesktop_adapters::{
    wsl::NativeWslGateway,
    wsl_online::{PackageArchitecture, download_package, parse_catalog},
};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    migration::WslVersion,
    ports::{
        CancellationToken, CommandOutput, CommandRunner, CommandSpec, RegistryDistro, WslAction,
        WslEnvironment, WslGateway, WslProgressSink,
    },
    task::TaskProgress,
    test_support::{FakeCommandRunner, FakeDiskMetadataPort, FakeRegistryPort},
    wsl::WslCapabilities,
    wsl_install::OnlinePackage,
    wsl_lifecycle::ExportFormat,
};

struct NoopProgress;
impl WslProgressSink for NoopProgress {
    fn progress(&self, _: TaskProgress) -> DomainResult<()> {
        Ok(())
    }
}

struct ExportRunner {
    fail: bool,
    cancel: bool,
}
impl CommandRunner for ExportRunner {
    fn run(
        &self,
        command: &CommandSpec,
        cancellation: &CancellationToken,
    ) -> DomainResult<CommandOutput> {
        assert_eq!(command.args()[0], "--export");
        fs::write(Path::new(&command.args()[2]), b"new archive bytes").unwrap();
        if self.cancel {
            cancellation.cancel();
            return Err(DomainError::new(ErrorKind::Cancelled));
        }
        if self.fail {
            return Err(DomainError::new(ErrorKind::CommandFailed));
        }
        Ok(ok_out(b""))
    }
}

fn minimal_tar() -> Vec<u8> {
    let mut header = [0u8; 512];
    header[..9].copy_from_slice(b"etc/issue");
    header[100..108].copy_from_slice(b"0000644\0");
    header[108..116].copy_from_slice(b"0000000\0");
    header[116..124].copy_from_slice(b"0000000\0");
    header[124..136].copy_from_slice(b"00000000003\0");
    header[136..148].copy_from_slice(b"00000000000\0");
    header[148..156].fill(b' ');
    header[156] = b'0';
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    let checksum: u64 = header.iter().map(|b| u64::from(*b)).sum();
    header[148..156].copy_from_slice(format!("{checksum:06o}\0 ").as_bytes());
    let mut archive = header.to_vec();
    archive.extend_from_slice(b"abc");
    archive.resize(2048, 0);
    archive
}

fn ok_runner() -> Arc<FakeCommandRunner> {
    Arc::new(FakeCommandRunner::new(ok_out(b"")))
}

fn ok_gateway() -> NativeWslGateway {
    wsl_gateway(ok_runner(), Vec::new())
}

fn reg_wsl2(id: &str, name: &str, path: impl Into<PathBuf>) -> RegistryDistro {
    let mut entry = RegistryDistro::new(id, name, path);
    entry.flags = 0xf;
    entry
}

#[test]
fn discovery_only_uses_host_queries_and_registry_flags_override_cli_version() {
    let runner = Arc::new(
        FakeCommandRunner::default().with_response(ok_out(b"NAME STATE VERSION\nDebian Stopped 1")),
    );
    push_ok(
        &runner,
        &[
            b"NAME STATE VERSION\nDebian Stopped 1",
            b"WSL version: 3.0.5.0",
            b"Default version: 2",
        ],
    );
    let disks = Arc::new(FakeDiskMetadataPort::default());
    let gateway = NativeWslGateway::new(
        runner.clone(),
        Arc::new(FakeRegistryPort::new(vec![reg_wsl2(
            "{1}",
            "Debian",
            r"D:\WSL\Debian",
        )])),
        disks.clone(),
        "wsl.exe",
    );
    let snapshot = gateway.discover().unwrap();
    assert_eq!(snapshot.environment, WslEnvironment::Ready);
    assert_eq!(snapshot.version.as_deref(), Some("3.0.5.0"));
    assert_eq!(snapshot.distros[0].version, WslVersion::Wsl2);
    let calls: Vec<_> = runner.calls().iter().map(args_of).collect();
    assert_eq!(
        calls,
        vec![
            vec!["--list", "--verbose"],
            vec!["--version"],
            vec!["--status"]
        ]
    );
    assert_eq!(
        disks.calls()[0].to_string_lossy(),
        r"D:\WSL\Debian\ext4.vhdx"
    );
}

#[test]
fn service_errors_in_stdout_remain_structured_and_redacted() {
    let runner = Arc::new(FakeCommandRunner::new(cmd_out(
        -1,
        b"Error: Wsl/Service/0x80080005 token=private",
        b"",
    )));
    let snapshot = wsl_gateway(runner.clone(), Vec::new()).discover().unwrap();
    assert_eq!(snapshot.environment, WslEnvironment::ServiceUnavailable);
    let diagnostic = format!("{:?}", snapshot.diagnostic.unwrap());
    assert!(diagnostic.contains("0x80080005") && !diagnostic.contains("private"));
    assert_eq!(runner.calls().len(), 1);
}

#[test]
fn utf16le_inbox_listing_and_empty_environment_do_not_wake_any_distro() {
    let listing = include_bytes!("../../../wsldesktop-core/fixtures/wsl/list-utf16le.bin");
    let runner = Arc::new(FakeCommandRunner::new(ok_out(listing.as_slice())));
    assert_eq!(
        wsl_gateway(runner.clone(), Vec::new())
            .discover()
            .unwrap()
            .distros
            .len(),
        7
    );
    assert!(runner.calls().iter().all(|c| matches!(
        c.args()[0].to_str(),
        Some("--list" | "--version" | "--status")
    )));
    let empty_runner = Arc::new(FakeCommandRunner::new(cmd_out(
        -1,
        "适用于 Linux 的 Windows 子系统没有已安装的分发。".as_bytes(),
        b"",
    )));
    let snapshot = wsl_gateway(empty_runner, Vec::new()).discover().unwrap();
    assert_eq!(snapshot.environment, WslEnvironment::Ready);
    assert!(snapshot.distros.is_empty());
}

#[test]
fn concurrent_discovery_merges_version_status_and_disks_deterministically() {
    struct ConcurrentWslRunner;
    impl CommandRunner for ConcurrentWslRunner {
        fn supports_concurrent_queries(&self) -> bool {
            true
        }
        fn run(&self, command: &CommandSpec, _: &CancellationToken) -> DomainResult<CommandOutput> {
            let args = args_of(command);
            let body: &[u8] = if args == ["--list", "--verbose"] {
                b"NAME STATE VERSION\nUbuntu Running 2\nDebian Stopped 2"
            } else if args == ["--version"] {
                b"WSL version: 3.0.5.0"
            } else if args == ["--status"] {
                b"Default version: 2"
            } else {
                panic!("unexpected command: {args:?}");
            };
            Ok(ok_out(body))
        }
    }
    let snapshot = wsl_gateway(
        Arc::new(ConcurrentWslRunner),
        vec![
            reg_wsl2("{1}", "Ubuntu", r"D:\WSL\Ubuntu"),
            reg_wsl2("{2}", "Debian", r"D:\WSL\Debian"),
        ],
    )
    .discover()
    .unwrap();
    assert_eq!(snapshot.environment, WslEnvironment::Ready);
    assert_eq!(snapshot.version.as_deref(), Some("3.0.5.0"));
    assert_eq!(snapshot.default_version, Some(WslVersion::Wsl2));
    assert_eq!(
        snapshot
            .distros
            .iter()
            .map(|d| d.name.as_str())
            .collect::<Vec<_>>(),
        ["Debian", "Ubuntu"]
    );
}

#[test]
fn package_installation_rejects_nonempty_destination_before_launching_wsl() {
    let dir = TestDir::new("import");
    let existing = dir.write("keep.txt", b"owned existing contents");
    let runner = ok_runner();
    let result = wsl_gateway(runner.clone(), Vec::new()).execute(
        &WslAction::InstallPackage {
            name: "Ubuntu".into(),
            location: dir.path().to_owned(),
            archive: Path::new("missing.wsl").into(),
            version: WslVersion::Wsl2,
            vhd_size_bytes: None,
        },
        &CancellationToken::default(),
    );
    assert!(result.is_err() && runner.calls().is_empty());
    assert_eq!(fs::read(&existing).unwrap(), b"owned existing contents");
}

#[test]
fn legacy_package_deploys_through_stdin_then_initializes_the_single_family_alias() {
    let dir = TestDir::new("legacy");
    let family = "Canonical.Ubuntu_family";
    let executable = dir.write(format!("{family}/ubuntu.exe"), b"fake alias");
    let archive = dir.write("包 ' $().appx", b"sanitized signed package fixture");
    let runner = ok_runner();
    wsl_gateway(runner.clone(), Vec::new())
        .with_legacy_alias_root(dir.path())
        .execute(
            &WslAction::InitializeLegacyPackage {
                source_name: "Ubuntu".into(),
                family: family.into(),
                archive: archive.clone(),
            },
            &CancellationToken::default(),
        )
        .unwrap();
    let calls = runner.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].program().file_name().unwrap(), "powershell.exe");
    assert_eq!(calls[0].args().last().unwrap(), "-");
    let script = std::str::from_utf8(calls[0].stdin().unwrap()).unwrap();
    assert!(script.contains("Add-AppxPackage -Path"));
    let encoded = STANDARD.encode(
        archive
            .to_str()
            .unwrap()
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    assert!(script.contains(&encoded) && !script.contains("$()"));
    assert_eq!(calls[1].program(), executable);
    assert_eq!(calls[1].args(), ["install", "--root"]);
    assert!(calls.iter().all(|c| c.timeout().is_none()));
}

#[test]
fn legacy_package_rejects_unsafe_family_names_without_running_commands() {
    let runner = ok_runner();
    let gateway = wsl_gateway(runner.clone(), Vec::new());
    for family in ["", ".", "..", "a/b", "a\\b", "a'", "a$"] {
        let action = WslAction::InitializeLegacyPackage {
            source_name: "Ubuntu".into(),
            family: family.into(),
            archive: Path::new("missing.appx").into(),
        };
        assert!(
            gateway
                .execute(&action, &CancellationToken::default())
                .is_err()
        );
    }
    assert!(runner.calls().is_empty());
}

#[test]
fn migration_unregister_rejects_changed_identity_and_overlapping_registered_paths() {
    let runner = ok_runner();
    let registry = Arc::new(FakeRegistryPort::default());
    let gateway = NativeWslGateway::new(
        runner.clone(),
        registry.clone(),
        Arc::new(FakeDiskMetadataPort::default()),
        "wsl.exe",
    );
    let action = WslAction::UnregisterMigrationSource {
        name: "Ubuntu".into(),
        registry_id: "expected-id".into(),
        base_path: Path::new(r"D:\WSL\Ubuntu").into(),
    };
    registry.set_response(vec![RegistryDistro::new(
        "other-id",
        "Ubuntu",
        r"D:\WSL\Ubuntu",
    )]);
    assert!(
        gateway
            .execute(&action, &CancellationToken::default())
            .is_err()
    );
    registry.set_response(vec![
        RegistryDistro::new("expected-id", "Ubuntu", r"D:\WSL\Ubuntu"),
        RegistryDistro::new("child-id", "Debian", r"\\?\d:\wsl\ubuntu\child\"),
    ]);
    assert!(
        gateway
            .execute(&action, &CancellationToken::default())
            .is_err()
    );
    assert!(runner.calls().is_empty());
    let source = TestDir::new("migration-source");
    let action = WslAction::UnregisterMigrationSource {
        name: "Ubuntu".into(),
        registry_id: "expected-id".into(),
        base_path: source.path().to_owned(),
    };
    registry.set_response(vec![RegistryDistro::new(
        "expected-id",
        "Ubuntu",
        source.path(),
    )]);
    gateway
        .execute(&action, &CancellationToken::default())
        .unwrap();
    assert_eq!(runner.calls()[0].args(), ["--unregister", "Ubuntu"]);
}

#[test]
fn uid_verification_rejects_a_successful_command_with_the_wrong_linux_user() {
    let runner = Arc::new(FakeCommandRunner::new(ok_out(b"0\n")));
    let gateway = wsl_gateway(runner.clone(), Vec::new());
    let action = WslAction::VerifyDefaultUid {
        name: "Ubuntu".into(),
        expected_uid: 1000,
    };
    assert!(
        gateway
            .execute(&action, &CancellationToken::default())
            .is_err()
    );
    runner.set_response(ok_out(b"1000\n"));
    gateway
        .execute(&action, &CancellationToken::default())
        .unwrap();
    assert_eq!(
        runner.calls()[0].args(),
        ["--distribution", "Ubuntu", "--exec", "id", "-u"]
    );
}

#[test]
fn export_preserves_existing_files_on_failure_or_cancellation_and_cleans_staging() {
    for (fail, cancel) in [(true, false), (false, true), (false, false)] {
        let dir = TestDir::new("export");
        let dest = dir.write("backup.tar", b"original backup");
        let gateway = wsl_gateway(Arc::new(ExportRunner { fail, cancel }), Vec::new());
        let result = gateway.execute(
            &WslAction::ExportFormatted {
                name: "Debian".into(),
                archive: dest.clone(),
                format: ExportFormat::Tar,
            },
            &CancellationToken::default(),
        );
        assert_eq!(result.is_err(), fail || cancel);
        let expected = if fail || cancel {
            b"original backup".as_slice()
        } else {
            b"new archive bytes".as_slice()
        };
        assert_eq!(fs::read(&dest).unwrap(), expected);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}

#[test]
fn tar_gz_export_works_without_requiring_modern_wsl_format_flags() {
    let dir = TestDir::new("export");
    let path = dir.join("backup.tar.gz");
    wsl_gateway(
        Arc::new(ExportRunner {
            fail: false,
            cancel: false,
        }),
        Vec::new(),
    )
    .execute(
        &WslAction::ExportFormatted {
            name: "Debian".into(),
            archive: path.clone(),
            format: ExportFormat::TarGz,
        },
        &CancellationToken::default(),
    )
    .unwrap();
    let mut bytes = Vec::new();
    flate2::read::GzDecoder::new(fs::File::open(&path).unwrap())
        .read_to_end(&mut bytes)
        .unwrap();
    assert_eq!(bytes, b"new archive bytes");
}

#[test]
fn lifecycle_commands_use_separate_arguments_and_operation_timeouts() {
    let runner = ok_runner();
    wsl_gateway(runner.clone(), Vec::new())
        .execute(
            &WslAction::Stop("Debian Work".into()),
            &CancellationToken::default(),
        )
        .unwrap();
    let call = runner.calls().pop().unwrap();
    assert_eq!(call.args(), ["--terminate", "Debian Work"]);
    assert_eq!(call.timeout(), Some(Duration::from_secs(60)));
}

#[test]
fn migration_backup_inspection_rejects_truncation_and_cleanup_preserves_changed_files() {
    let dir = TestDir::new("migration");
    let bytes = minimal_tar();
    let archive = dir.write("backup.tar", &bytes);
    let gw = ok_gateway();
    let cancel = CancellationToken::default();
    let backup = gw
        .inspect_migration_backup(&archive, &cancel, &NoopProgress)
        .unwrap();
    assert_eq!(backup.path(), Path::new(&archive));
    assert_eq!(backup.bytes(), 2048);
    fs::write(&archive, b"new user contents").unwrap();
    assert!(
        gw.cleanup_migration_backup(&backup, &cancel, &NoopProgress)
            .is_err()
    );
    assert_eq!(fs::read(&archive).unwrap(), b"new user contents");
    fs::write(&archive, &bytes[..600]).unwrap();
    assert!(
        gw.inspect_migration_backup(&archive, &cancel, &NoopProgress)
            .is_err()
    );
}

#[test]
fn migration_source_cleanup_keeps_appx_nonempty_and_registered_directories() {
    let dir = TestDir::new("migration");
    let packages = dir.join("Packages");
    let appx = packages.join("Canonical.Ubuntu/LocalState");
    fs::create_dir_all(&appx).unwrap();
    let gw = ok_gateway().with_packages_root(&packages);
    assert!(gw.cleanup_migration_source(&appx).unwrap() && appx.is_dir());
    let nonempty = dir.join("nonempty");
    let user_file = dir.write("nonempty/user-file", b"keep");
    assert!(gw.cleanup_migration_source(&nonempty).unwrap());
    assert_eq!(fs::read(&user_file).unwrap(), b"keep");
    let registered = dir.join("registered");
    let child = registered.join("empty-child");
    fs::create_dir_all(&child).unwrap();
    let guarded = wsl_gateway(
        ok_runner(),
        vec![RegistryDistro::new("registered-id", "Ubuntu", &registered)],
    );
    assert!(guarded.cleanup_migration_source(&child).unwrap() && child.is_dir());
    let empty = dir.join("empty");
    fs::create_dir(&empty).unwrap();
    assert!(!gw.cleanup_migration_source(&empty).unwrap() && !empty.exists());
}

#[test]
fn migration_vhdx_backup_rejects_a_truncated_allocated_payload_even_with_valid_headers() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../wsldesktop-core/fixtures/vhdx/dynamic.json"
    ))
    .unwrap();
    let mut bytes = vec![0; fixture["length"].as_u64().unwrap() as usize];
    for seg in fixture["segments"].as_array().unwrap() {
        let offset = seg["offset"].as_u64().unwrap() as usize;
        let hex = seg["hex"].as_str().unwrap();
        for ix in 0..hex.len() / 2 {
            bytes[offset + ix] = u8::from_str_radix(&hex[ix * 2..ix * 2 + 2], 16).unwrap();
        }
    }
    bytes[2 * 1_048_576..2 * 1_048_576 + 8]
        .copy_from_slice(&((4 * 1_048_576u64) | 6).to_le_bytes());
    let dir = TestDir::new("migration");
    let path = dir.write("truncated.vhdx", bytes);
    let gw = ok_gateway();
    let cancel = CancellationToken::default();
    let set_len = |len| {
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(len)
            .unwrap()
    };
    assert!(
        gw.inspect_migration_backup(&path, &cancel, &NoopProgress)
            .is_err()
    );
    set_len(36 * 1_048_576);
    assert_eq!(
        gw.inspect_migration_backup(&path, &cancel, &NoopProgress)
            .unwrap()
            .bytes(),
        36 * 1_048_576
    );
    set_len(36 * 1_048_576 - 1);
    assert!(
        gw.inspect_migration_backup(&path, &cancel, &NoopProgress)
            .is_err()
    );
}

#[test]
fn official_catalog_schema_selects_architecture_and_modern_or_legacy_packages() {
    let manifest = br#"{
        "ModernDistributions":{"Ubuntu":[{"Name":"Ubuntu-24.04","FriendlyName":"Ubuntu 24.04 LTS","Default":true,"Amd64Url":{"Url":"https://example.org/x64.wsl","Sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},"Arm64Url":{"Url":"https://example.org/arm64.wsl","Sha256":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}}]},
        "Distributions":[{"Name":"Ubuntu","FriendlyName":"Ubuntu","Amd64PackageUrl":"https://example.org/ubuntu.appx","Arm64PackageUrl":"https://example.org/ubuntu-arm64.appx","PackageFamilyName":"Canonical.Ubuntu_123"}]
    }"#;
    let modern = parse_catalog(
        manifest,
        PackageArchitecture::Arm64,
        WslCapabilities::from_version(Some("2.4.4")),
    )
    .unwrap();
    assert!(modern.iter().any(|d| d.name() == "Ubuntu" && matches!(d.package(), OnlinePackage::Modern { url, .. } if url == "https://example.org/arm64.wsl")));
    let legacy = parse_catalog(
        manifest,
        PackageArchitecture::X64,
        WslCapabilities::from_version(Some("2.4.3")),
    )
    .unwrap();
    assert_eq!(legacy.len(), 1);
    assert!(
        matches!(legacy[0].package(), OnlinePackage::Legacy { url, family } if url == "https://example.org/ubuntu.appx" && family == "Canonical.Ubuntu_123")
    );
}

#[test]
fn official_catalog_accepts_prefixed_sha256_hashes() {
    let manifest = br#"{"ModernDistributions":{"openSUSE":[{"Name":"openSUSE-Tumbleweed","FriendlyName":"openSUSE Tumbleweed","Default":true,"Amd64Url":{"Url":"https://github.com/openSUSE/WSL-instarball/releases/download/v1/tumbleweed.wsl","Sha256":"0x8dc758983be62edd24ff55f5f0c99df211925b48d73b33765acc01b1967ce314"}}]}}"#;
    let distros = parse_catalog(
        manifest,
        PackageArchitecture::X64,
        WslCapabilities::from_version(Some("3.0.5")),
    )
    .unwrap();
    let entry = distros
        .iter()
        .find(|d| d.name() == "openSUSE-Tumbleweed")
        .expect("openSUSE-Tumbleweed should be parsed");
    assert!(
        matches!(entry.package(), OnlinePackage::Modern { sha256, .. } if sha256[0] == 0x8d && sha256[31] == 0x14)
    );
}

#[test]
fn cancelled_download_does_not_start_a_request_or_modify_an_existing_file() {
    struct PanicProgress;
    impl WslProgressSink for PanicProgress {
        fn progress(&self, _: TaskProgress) -> DomainResult<()> {
            panic!("a cancelled download cannot report progress");
        }
    }
    let dir = TestDir::new("download");
    let dest = dir.write("package.wsl", b"existing user file");
    let pkg = OnlinePackage::Modern {
        url: "https://example.org/package.wsl".into(),
        sha256: [0; 32],
    };
    assert_eq!(
        download_package(&pkg, &dest, &cancelled(), &PanicProgress)
            .unwrap_err()
            .kind(),
        &ErrorKind::Cancelled
    );
    assert_eq!(fs::read(&dest).unwrap(), b"existing user file");
}
