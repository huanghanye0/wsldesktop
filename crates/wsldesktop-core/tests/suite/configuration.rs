use proptest::prelude::*;
use wsldesktop_core::{
    configuration::{
        ConfigBackup, ConfigBackupId, ConfigDocument, ConfigDraft, ConfigFormat, ConfigSnapshot,
        DefaultUserApproval, DistroConfigDocument, GuestConfigRequest, IniChange, WslcSetting,
        WslcSettingChange, WslcSettingsDocument, expired_config_backups,
    },
    error::ErrorKind,
    migration::WslVersion,
    wsl_config::WslConfigDocument,
};

use super::common::{distro, encode_text, utf16le_bom};

fn draft(format: ConfigFormat, bytes: &[u8]) -> ConfigDraft {
    ConfigDraft::new(ConfigSnapshot::from_bytes(format, Some(bytes.to_vec())).unwrap())
}

fn wsl_doc(bytes: &[u8]) -> WslConfigDocument {
    WslConfigDocument::from_bytes(bytes.to_vec()).unwrap()
}

fn wslc_doc(bytes: &[u8]) -> WslcSettingsDocument {
    WslcSettingsDocument::from_bytes(bytes.to_vec()).unwrap()
}

fn patch_ini(src: &[u8], changes: &[IniChange]) -> Vec<u8> {
    let doc = wsl_doc(src);
    let patched = doc.with_changes(changes).unwrap();
    assert_eq!(doc.bytes(), src);
    patched
}

fn patch_wslc(src: &[u8], changes: &[WslcSettingChange]) -> Vec<u8> {
    let doc = wslc_doc(src);
    let patched = doc.with_changes(changes).unwrap();
    assert_eq!(doc.bytes(), src);
    patched
}

fn set_w(setting: WslcSetting, value: &str) -> WslcSettingChange {
    WslcSettingChange::set(setting, value)
}

#[test]
fn native_wslc_default_template_keeps_the_official_lf_bytes_after_checkout() {
    let source = ConfigFormat::WslcSettings.default_source();
    assert!(source.starts_with("# wslc user settings\n") && !source.contains('\r'));
    assert_eq!(source.len(), 1395);
}

#[test]
fn malformed_yaml_can_be_opened_as_source_and_repaired_without_losing_the_original_snapshot() {
    let orig = b"\xef\xbb\xbf# keep\r\nsession: [\r\n".to_vec();
    assert!(ConfigSnapshot::from_bytes(ConfigFormat::WslcSettings, Some(orig.clone())).is_err());
    let snap =
        ConfigSnapshot::from_source_bytes(ConfigFormat::WslcSettings, Some(orig.clone())).unwrap();
    assert_eq!(snap.bytes(), Some(orig.as_slice()));
    let mut d = ConfigDraft::new(snap.clone());
    assert_eq!(d.source(), "# keep\r\nsession: [\r\n");
    assert!(!d.is_dirty() && d.document().is_err());
    d.set_source("# keep\r\nsession:\r\n  cpuCount: 2\r\n");
    assert_eq!(
        d.bytes().unwrap(),
        b"\xef\xbb\xbf# keep\r\nsession:\r\n  cpuCount: 2\r\n"
    );
    assert_eq!(d.baseline().fingerprint(), snap.fingerprint());
    assert_eq!(d.baseline().bytes(), Some(orig.as_slice()));
    assert!(d.changes().unwrap().is_restart_required());
    d.set_source("credentialStore: file\r\n");
    let ch = d.changes().unwrap();
    assert!(ch.is_credential_store_changed() && !ch.is_restart_required());
}

#[test]
fn equivalent_yaml_and_ini_values_do_not_require_a_restart() {
    let mut yaml = draft(
        ConfigFormat::WslcSettings,
        b"session: {cpuCount: 4, memorySize: 1.5GB}\ncredentialStore: wincred\n",
    );
    for (src, restart, cred) in [
        (
            "session: {cpuCount: 4, memorySize: 1536MB}\ncredentialStore: default\nfuture: {keep: true}\n",
            false,
            false,
        ),
        (
            "session: {cpuCount: 4, memorySize: 1536MB}\ncredentialStore: file\nfuture: {keep: true}\n",
            false,
            true,
        ),
        (
            "session: {cpuCount: 2, memorySize: 1536MB}\ncredentialStore: file\nfuture: {keep: true}\n",
            true,
            true,
        ),
    ] {
        yaml.set_source(src);
        let ch = yaml.changes().unwrap();
        assert_eq!(
            (ch.is_restart_required(), ch.is_credential_store_changed()),
            (restart, cred)
        );
    }

    let mut host = draft(
        ConfigFormat::WslConfig,
        b"[wsl2]\nmemory=4GB\nprocessors=2\nguiApplications=true\n",
    );
    for src in [
        "[wsl2]\nmemory=4096MB\nprocessors=0x2\nguiApplications=1\n",
        "[wsl2]\nmemory=\" +4G\"\nprocessors=02\nguiApplications=TRUE\n",
    ] {
        host.set_source(src);
        assert!(!host.changes().unwrap().is_restart_required());
    }

    let mut guest = draft(
        ConfigFormat::WslConf,
        b"[boot]\nsystemd=false\ninitTimeout=100\n[network]\nhostname=1\n",
    );
    for (src, restart) in [
        (
            "[boot]\nsystemd=0\ninitTimeout=0144\n[network]\nhostname=1\n",
            false,
        ),
        (
            "[boot]\nsystemd=0\ninitTimeout=0144\n[network]\nhostname=01\n",
            true,
        ),
    ] {
        guest.set_source(src);
        assert_eq!(guest.changes().unwrap().is_restart_required(), restart);
    }
}

#[test]
fn default_user_approval_cannot_be_reused_for_another_distro_or_source() {
    let orig = distro(
        "Ubuntu",
        WslVersion::Wsl2,
        Some("first-distro"),
        Some("first-path"),
    );
    let bytes = b"[user]\ndefault=bob\n";
    let snap = ConfigSnapshot::from_bytes(ConfigFormat::WslConf, Some(bytes.to_vec())).unwrap();
    let approval = DefaultUserApproval::new(&orig, &snap).unwrap();
    let req = GuestConfigRequest::new(orig, "backups").with_default_user_approval(approval.clone());
    assert!(req.is_default_user_approved("bob", bytes));
    assert!(!req.is_default_user_approved("Bob", bytes));
    assert!(!req.is_default_user_approved("bob", b"[user]\ndefault=bob\n[boot]\nsystemd=true\n"));
    for (name, id, path, ver) in [
        ("Debian", "first-distro", "first-path", WslVersion::Wsl2),
        ("Ubuntu", "replaced-distro", "first-path", WslVersion::Wsl2),
        ("Ubuntu", "first-distro", "moved-path", WslVersion::Wsl2),
        ("Ubuntu", "first-distro", "first-path", WslVersion::Wsl1),
    ] {
        let cur = distro(name, ver, Some(id), Some(path));
        let req =
            GuestConfigRequest::new(cur, "backups").with_default_user_approval(approval.clone());
        assert!(!req.is_default_user_approved("bob", bytes));
    }
}

#[test]
fn ini_patches_preserve_comments_continued_values_and_migrate_legacy_network() {
    assert_eq!(
        patch_ini(
            b"# keep\r\n[wsl2]\r\n  memory = 8GB  # memory note\r\nunknown = untouched\r\n\r\n[experimental]\r\nsparseVhd=true\r\n",
            &[IniChange::set("wsl2", "memory", "4GB")],
        ),
        b"# keep\r\n[wsl2]\r\n  memory = 4GB  # memory note\r\nunknown = untouched\r\n\r\n[experimental]\r\nsparseVhd=true\r\n"
    );

    let cont = b"[wsl2]\nfuture=\"first\\\n[experimental]\"\nmemory=8GB # retain\n";
    assert_eq!(
        wsl_doc(cont).value("wsl2", "memory").unwrap().as_deref(),
        Some("8GB")
    );
    assert_eq!(
        patch_ini(cont, &[IniChange::set("wsl2", "memory", "4GB")]),
        b"[wsl2]\nfuture=\"first\\\n[experimental]\"\nmemory=4GB # retain\n"
    );

    let needle = b"\"first\\\n[wsl2]\\\nlast\"\n";
    for orig in [
        b"[general]\nfuture=\"first\\\n[wsl2]\\\nlast\"\n".as_slice(),
        b"[general]\nfuture=\"first\\\n[wsl2]\\\nlast\"\n[wsl2]\nprocessors=4\n".as_slice(),
        b"[general]\nfuture= \"first\\\n[wsl2]\\\nlast\"\n[wsl2]\nprocessors=4\n".as_slice(),
    ] {
        let bytes = patch_ini(orig, &[IniChange::set("wsl2", "memory", "4GB")]);
        let doc = wsl_doc(&bytes);
        assert_eq!(
            doc.value("general", "future").unwrap().as_deref(),
            Some("first[wsl2]last")
        );
        assert_eq!(doc.value("wsl2", "memory").unwrap().as_deref(), Some("4GB"));
        assert!(bytes.windows(needle.len()).any(|w| w == needle));
    }

    let legacy = b"# keep\n[wsl2]\nmemory=8GB # memory note\n\n[experimental]\n  networkingMode=nat # old network note\nautoMemoryReclaim=dropCache\n";
    assert_eq!(
        wsl_doc(legacy)
            .value("wsl2", "networkingMode")
            .unwrap()
            .as_deref(),
        Some("nat")
    );
    let patched = patch_ini(
        legacy,
        &[
            IniChange::set("wsl2", "networkingMode", "mirrored"),
            IniChange::unset("wsl2", "memory"),
        ],
    );
    assert_eq!(
        patched,
        b"# keep\n[wsl2]\nnetworkingMode = mirrored\n# memory note\n\n[experimental]\n  # old network note\nautoMemoryReclaim=dropCache\n"
    );
    let cur = wsl_doc(&patched);
    assert_eq!(cur.value("experimental", "networkingMode").unwrap(), None);
    assert_eq!(cur.value("wsl2", "memory").unwrap(), None);
}

#[test]
fn wslc_yaml_patches_preserve_comments_flow_dotted_keys_multiline_scalars_and_aliases() {
    let cases: &[(&str, Vec<WslcSettingChange>, &str)] = &[
        (
            "# wslc settings\n# template comment\nsession:\n  # idle time\n  idleTimeout: 30  # seconds\n  unknown: [keep, unchanged]\n\ncredentialStore: wincred # backend\n",
            vec![
                set_w(WslcSetting::IdleTimeout, "60"),
                set_w(WslcSetting::CredentialStore, "file"),
            ],
            "# wslc settings\n# template comment\nsession:\n  # idle time\n  idleTimeout: 60  # seconds\n  unknown: [keep, unchanged]\n\ncredentialStore: file # backend\n",
        ),
        (
            "{session: {future: [one, two]}} # keep\n",
            vec![
                set_w(WslcSetting::IdleTimeout, "60"),
                set_w(WslcSetting::CredentialStore, "file"),
            ],
            "{session: {future: [one, two], idleTimeout: 60}, credentialStore: file} # keep\n",
        ),
        (
            "session.idleTimeout: 30 # unknown literal key\n",
            vec![set_w(WslcSetting::IdleTimeout, "60")],
            "session.idleTimeout: 30 # unknown literal key\nsession:\n  idleTimeout: 60\n",
        ),
        (
            "session:\n  memorySize: >- # memory note\n    2GB\n\n  unknown: keep # unknown\n",
            vec![set_w(WslcSetting::MemorySize, "4GB")],
            "session:\n  memorySize: 4GB # memory note\n\n  unknown: keep # unknown\n",
        ),
        (
            "session:\n  memorySize: |- # memory note\n    2GB\n  unknown: keep\n",
            vec![set_w(WslcSetting::MemorySize, "4GB")],
            "session:\n  memorySize: 4GB # memory note\n  unknown: keep\n",
        ),
        (
            "session:\n  memorySize: '2\n    GB' # memory note\n  unknown: keep\n",
            vec![set_w(WslcSetting::MemorySize, "4GB")],
            "session:\n  memorySize: 4GB # memory note\n  unknown: keep\n",
        ),
        (
            "size: &size 2GB # keep\nsession:\n  memorySize: *size # memory note\n",
            vec![set_w(WslcSetting::MemorySize, "4GB")],
            "size: &size 2GB # keep\nsession:\n  memorySize: 4GB # memory note\n",
        ),
        (
            "session:\n  memorySize: 2\n    GB # memory note\n  unknown: keep\n",
            vec![set_w(WslcSetting::MemorySize, "4GB")],
            "session:\n  memorySize: 4GB # memory note\n  unknown: keep\n",
        ),
    ];
    for (orig, changes, expected) in cases {
        let bytes = patch_wslc(orig.as_bytes(), changes);
        assert_eq!(String::from_utf8(bytes).unwrap(), *expected);
    }

    let tmpl =
        b"# template\nsession:\n  # idleTimeout: default\n\ncredentialStore: wincred # backend\n";
    let patched = patch_wslc(tmpl, &[set_w(WslcSetting::IdleTimeout, "60")]);
    assert_eq!(
        patched,
        b"# template\nsession:\n  idleTimeout: 60\n  # idleTimeout: default\n\ncredentialStore: wincred # backend\n"
    );
    let cur = wslc_doc(&patched);
    assert_eq!(
        cur.value(WslcSetting::IdleTimeout).unwrap().as_deref(),
        Some("60")
    );
    assert_eq!(
        cur.with_changes(&[WslcSettingChange::restore_default(WslcSetting::IdleTimeout)]).unwrap(),
        b"# template\nsession:\n  idleTimeout: default\n  # idleTimeout: default\n\ncredentialStore: wincred # backend\n"
    );

    let aliased = b"session:\n  memorySize: &size 2GB # keep\nfuture: *size # retained alias\n";
    let doc = wslc_doc(aliased);
    assert_eq!(
        doc.with_changes(&[set_w(WslcSetting::MemorySize, "4GB")])
            .unwrap_err()
            .kind(),
        &ErrorKind::UnsupportedCapability
    );
    assert_eq!(doc.bytes(), aliased);
}

#[test]
fn wslc_memory_sizes_and_storage_paths_enforce_native_validation_rules() {
    let doc = wslc_doc(b"{}\n");
    let valid_mem = [
        "1MB",
        "1 MiB",
        " +2.5 GB",
        "1e3MB",
        "1048576B",
        "4294967295 MB",
        "0.001GB",
        "\t 2GB",
    ];
    let bad_mem = [
        "0",
        "0MB",
        "1KB",
        "0.5MB",
        "4294967296 MB",
        "1e99GB",
        "8%",
        "2XB",
        "NaNGB",
        "1 MB extra",
    ];
    for setting in [WslcSetting::MemorySize, WslcSetting::MaxStorageSize] {
        for v in valid_mem {
            let patched = doc.with_changes(&[set_w(setting, v)]).unwrap();
            assert_eq!(
                wslc_doc(&patched).value(setting).unwrap().as_deref(),
                Some(v)
            );
        }
        for v in bad_mem {
            assert!(doc.with_changes(&[set_w(setting, v)]).is_err(), "{v}");
        }
    }
    for (path, ok) in [
        (r"C:\data", true),
        ("D:/storage", true),
        (r"\\server\share\wslc", true),
        ("//server/share/data", true),
        (r"\\?\C:\data", true),
        ("relative", false),
        (r"C:data", false),
        ("/tmp/data", false),
        (r"\data", false),
        ("!:/data", false),
        ("1:/data", false),
        (r"\\server", false),
    ] {
        assert_eq!(
            doc.with_changes(&[set_w(WslcSetting::StoragePath, path)])
                .is_ok(),
            ok,
            "{path}"
        );
    }
}

#[test]
fn config_backup_ids_are_canonical_and_rotation_keeps_the_latest_five_distinct_snapshots() {
    let id = ConfigBackupId::new(1_234_567, 42);
    assert_eq!(id.file_name(), "00000000000001234567-00000042.bak");
    assert_eq!(ConfigBackupId::parse(&id.file_name()).unwrap(), id);
    for bad in [
        "../1.bak",
        "00000000000001234567-42.bak",
        "1-00000042.bak",
        "00000000000001234567-00000042.bak/other",
    ] {
        assert!(ConfigBackupId::parse(bad).is_err());
    }
    let mut backups: Vec<_> = (1..=7)
        .rev()
        .map(|ts| ConfigBackup::new(ConfigBackupId::new(ts, 0), 10, [0; 32]))
        .collect();
    backups.push(backups[0].clone());
    assert_eq!(
        expired_config_backups(&backups),
        vec![ConfigBackupId::new(2, 0), ConfigBackupId::new(1, 0)]
    );
}

#[test]
fn config_source_editing_preserves_host_encoding_and_normalizes_guest_output() {
    let source = "# keep\r\n[wsl2]\r\nmemory=2GB\r\n";
    let bytes = utf16le_bom(source);
    let host = ConfigDocument::from_bytes(ConfigFormat::WslConfig, bytes.clone()).unwrap();
    assert_eq!(host.source_text(), source);
    assert_eq!(host.with_source(source).unwrap(), bytes);
    let guest = ConfigDocument::from_bytes(
        ConfigFormat::WslConf,
        b"\xef\xbb\xbf# keep\r\n[boot]\r\nsystemd=false\r\n".to_vec(),
    )
    .unwrap();
    assert_eq!(
        guest
            .with_source("# keep\r\n[boot]\r\nsystemd=true\r\n")
            .unwrap(),
        b"# keep\n[boot]\nsystemd=true\n"
    );
    let yaml = ConfigDocument::from_bytes(
        ConfigFormat::WslcSettings,
        b"\xef\xbb\xbf# keep\r\nsession: {idleTimeout: 30}\r\n".to_vec(),
    )
    .unwrap();
    assert_eq!(
        yaml.with_source("# keep\r\nsession: {idleTimeout: 60}\r\n")
            .unwrap(),
        b"\xef\xbb\xbf# keep\r\nsession: {idleTimeout: 60}\r\n"
    );
    assert!(yaml.with_source("session: [\n").is_err());
}

#[test]
fn configuration_draft_shares_native_field_and_source_edits_without_losing_invalid_source() {
    let mut d = draft(
        ConfigFormat::WslcSettings,
        b"# keep\nsession:\n  idleTimeout: 30 # seconds\n",
    );
    assert!(!d.is_dirty());
    d.set_wslc(WslcSetting::IdleTimeout, Some("60")).unwrap();
    assert_eq!(
        d.source(),
        "# keep\nsession:\n  idleTimeout: 60 # seconds\n"
    );
    assert!(d.is_dirty());
    d.set_source("session: [\n");
    assert!(d.document().is_err() && d.source() == "session: [\n");
    assert!(d.set_wslc(WslcSetting::IdleTimeout, Some("90")).is_err());
    assert_eq!(d.source(), "session: [\n");
    d.set_source("# keep\nsession:\n  idleTimeout: 90 # seconds\n");
    assert_eq!(
        d.wslc_value(WslcSetting::IdleTimeout).unwrap().as_deref(),
        Some("90")
    );
    d.discard();
    assert_eq!(
        d.wslc_value(WslcSetting::IdleTimeout).unwrap().as_deref(),
        Some("30")
    );
    assert!(!d.is_dirty());
}

#[test]
fn configuration_source_syntax_errors_block_form_parsing_at_the_affected_line() {
    let mut d = draft(ConfigFormat::WslConfig, b"[wsl2]\nmemory=4GB\n");
    for src in [
        "# keep\n[wsl2\n",
        "[wsl2]\n; not a native comment\n",
        "[wsl2]\nmemory 4GB\n",
    ] {
        d.set_source(src);
        assert!(matches!(
            d.document().unwrap_err().kind(),
            ErrorKind::ConfigSyntaxError { line: 2, .. }
        ));
        assert_eq!(d.source(), src);
    }
}

#[test]
fn configuration_effects_separate_next_install_and_credentials_from_runtime_changes() {
    let mut d = draft(
        ConfigFormat::WslConfig,
        b"[wsl2]\nmemory=4GB\n[general]\ndistributionInstallPath=\"C:\\\\data\"\n",
    );
    d.set_ini("general", "distributionInstallPath", Some(r"D:\data"))
        .unwrap();
    let ch = d.changes().unwrap();
    assert!(ch.is_install_location_changed() && !ch.is_restart_required());
    d.set_ini("wsl2", "memory", Some("8GB")).unwrap();
    assert!(d.changes().unwrap().is_restart_required());

    let mut d = draft(
        ConfigFormat::WslcSettings,
        b"# keep\ncredentialStore: wincred\nsession:\n  idleTimeout: 30\n",
    );
    d.set_wslc(WslcSetting::CredentialStore, Some("file"))
        .unwrap();
    let ch = d.changes().unwrap();
    assert!(ch.is_credential_store_changed() && !ch.is_restart_required());
    d.set_wslc(WslcSetting::IdleTimeout, Some("60")).unwrap();
    assert!(d.changes().unwrap().is_restart_required());
    d.discard();
    d.set_source("# updated comment\ncredentialStore: wincred\nsession: {idleTimeout: 30}\n");
    let ch = d.changes().unwrap();
    assert!(!ch.has_semantic_changes() && !ch.is_restart_required());
}

#[test]
fn ini_deduplication_retains_first_values_comments_and_source_encoding() {
    let source = "# keep\r\n[wsl2]\r\nmemory=4G # first\r\nmemory=8G # duplicate\r\n[WSL2]\r\nMEMORY=16G\r\nunknown=one\r\nunknown=two\\\r\ncontinued # keep this comment\r\n";
    let mut d = draft(ConfigFormat::WslConfig, &utf16le_bom(source));
    d.deduplicate_ini().unwrap();
    assert_eq!(
        d.source(),
        "# keep\r\n[wsl2]\r\nmemory=4G # first\r\n# duplicate\r\n[WSL2]\r\nunknown=one\r\n# keep this comment\r\n"
    );
    assert_eq!(
        d.ini_value("wsl2", "memory").unwrap().as_deref(),
        Some("4G")
    );
    let once = d.bytes().unwrap().to_vec();
    assert!(once.starts_with(&[0xff, 0xfe]));
    d.deduplicate_ini().unwrap();
    assert_eq!(d.bytes().unwrap(), once);
}

proptest! {
    #[test]
    fn global_ini_paths_are_escaped_without_changing_unknown_text_or_encoding(
        note in "[a-zA-Z0-9 #中_]{0,48}",
        component in "[A-Za-z0-9_中]{1,18}",
        crlf in any::<bool>(),
        encoding in 0u8..3,
    ) {
        let nl = if crlf { "\r\n" } else { "\n" };
        let bytes = encode_text(
            &format!("# {note}{nl}[wsl2]{nl}kernel=\"D:\\\\Old\" # keep{nl}unknown=untouched{nl}"),
            encoding,
        );
        let path = format!("E:\\Kernels\\{component}");
        let changes = [IniChange::set("wsl2", "kernel", &path)];
        let patched = patch_ini(&bytes, &changes);
        let expected = encode_text(
            &format!("# {note}{nl}[wsl2]{nl}kernel=\"E:\\\\Kernels\\\\{component}\" # keep{nl}unknown=untouched{nl}"),
            encoding,
        );
        prop_assert_eq!(patched.as_slice(), expected.as_slice());
        let cur = wsl_doc(&patched);
        prop_assert_eq!(cur.value("wsl2", "kernel").unwrap(), Some(path));
        prop_assert_eq!(cur.with_changes(&changes).unwrap(), patched);
    }

    #[test]
    fn wslc_yaml_changes_preserve_generated_unicode_comments_and_unknown_values(
        note in "[a-zA-Z0-9 #中_]{0,48}",
        value in 1u32..3600,
        crlf in any::<bool>(),
        bom in any::<bool>(),
    ) {
        let nl = if crlf { "\r\n" } else { "\n" };
        let enc = u8::from(bom);
        let bytes = encode_text(
            &format!("# {note}{nl}session:{nl}  idleTimeout: 30 # {note}{nl}  future: [one, {{two: three}}]{nl}{nl}credentialStore: wincred{nl}"),
            enc,
        );
        let changes = [set_w(WslcSetting::IdleTimeout, &value.to_string())];
        let patched = patch_wslc(&bytes, &changes);
        let expected = encode_text(
            &format!("# {note}{nl}session:{nl}  idleTimeout: {value} # {note}{nl}  future: [one, {{two: three}}]{nl}{nl}credentialStore: wincred{nl}"),
            enc,
        );
        prop_assert_eq!(patched.as_slice(), expected.as_slice());
        prop_assert_eq!(wslc_doc(&patched).with_changes(&changes).unwrap(), patched);
    }

    #[test]
    fn guest_ini_output_preserves_unmodified_content_as_utf8_without_bom_or_crlf(
        note in "[a-zA-Z0-9 #中_]{0,48}",
        crlf in any::<bool>(),
        encoding in 0u8..3,
    ) {
        let nl = if crlf { "\r\n" } else { "\n" };
        let bytes = encode_text(
            &format!("# {note}{nl}[boot]{nl}systemd=false # keep{nl}{nl}[unknown]{nl}custom=value{nl}"),
            encoding,
        );
        let doc = DistroConfigDocument::from_bytes(bytes.clone()).unwrap();
        let changes = [IniChange::set("boot", "systemd", "true")];
        let patched = doc.with_changes(&changes).unwrap();
        let expected = format!("# {note}\n[boot]\nsystemd=true # keep\n\n[unknown]\ncustom=value\n");
        prop_assert_eq!(patched.as_slice(), expected.as_bytes());
        prop_assert!(!patched.starts_with(b"\xef\xbb\xbf") && !patched.contains(&b'\r'));
        prop_assert_eq!(doc.bytes(), bytes.as_slice());
        prop_assert_eq!(
            DistroConfigDocument::from_bytes(patched.clone()).unwrap().with_changes(&changes).unwrap(),
            patched
        );
    }
}
