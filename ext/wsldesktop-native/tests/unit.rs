//! Unit tests for parsers, redaction, configuration patching, tasks, and VHDX parsing.

use std::collections::BTreeMap;

use std::sync::Arc;
use wsldesktop_native::api::KeyValueEntry;
use wsldesktop_native::config::yaml::{
    WslcSettingsDocument, parse_binary_storage_bytes, sha256_hex, validate_yaml_value,
    wslc_settings_fields,
};
use wsldesktop_native::config::{
    decode_config_bytes, encode_config_bytes, parse_ini, patch_config_source, patch_ini,
    validate_config_source, validate_ini_value, wsl_conf_fields, wslconfig_fields,
};
use wsldesktop_native::platform::virtual_disk::{crc32c, parse_vhd_footer, parse_vhdx};
use wsldesktop_native::runtime::command::{
    CommandLogRing, CommandOrigin, anonymize_text, redact_arg, redact_text, truncate_utf8,
};
use wsldesktop_native::runtime::settings::{
    atomic_write_bytes, load_settings, save_settings, validate_terminal_template,
};
use wsldesktop_native::runtime::tasks::{ResourceLock, TaskEngine};

#[test]
fn redact_sensitive_patterns() {
    let input = "Authorization: Bearer abc123 password=hunter2 token=tok_xyz secret=shh https://user:pass@example.com/foo";
    let out = redact_text(input);
    assert!(!out.contains("abc123"), "bearer leaked: {out}");
    assert!(!out.contains("hunter2"), "password leaked: {out}");
    assert!(!out.contains("tok_xyz"), "token leaked: {out}");
    assert!(!out.contains("shh"), "secret leaked: {out}");
    assert!(!out.contains("user:pass"), "url userinfo leaked: {out}");
    assert!(out.contains("<REDACTED>"));
}

#[test]
fn redact_arg_handles_password_flags() {
    assert_eq!(redact_arg("--password=hunter2"), "--password=<REDACTED>");
    assert_eq!(redact_arg("normal-arg"), "normal-arg");
}

#[test]
fn anonymize_replaces_identity() {
    let out = anonymize_text(
        "user hhy on HOST-PC S-1-5-21-1234-5678-9012-1001",
        Some("hhy"),
        Some("HOST-PC"),
    );
    assert!(out.contains("<USER>"));
    assert!(out.contains("<HOST>"));
    assert!(!out.contains("hhy"));
    assert!(!out.contains("HOST-PC"));
}

#[test]
fn truncate_utf8_keeps_char_boundary() {
    let s = "你好世界".repeat(100);
    let out = truncate_utf8(&s, 16);
    // Truncated text keeps at most 16 content bytes plus the suffix marker.
    assert!(out.starts_with("你好"));
    assert!(out.ends_with("[truncated]"));
    assert!(std::str::from_utf8(out.as_bytes()).is_ok());
}

#[test]
fn command_log_ring_bounds_entries_and_redacts() {
    let ring = CommandLogRing::new();
    ring.record(
        "wsl",
        CommandOrigin::UserOperation,
        false,
        "wsl.exe",
        &["--password=topsecret".to_owned()],
        Some(0),
        12,
        "ok Authorization: Bearer xyz",
        "",
        0,
        None,
        1_700_000_000_000,
    );
    let snap = ring.snapshot();
    assert_eq!(snap.len(), 1);
    assert!(!snap[0].args.join(" ").contains("topsecret"));
    let out = ring.output(snap[0].id).expect("captured output");
    assert!(!out.stdout.contains("xyz"));
    assert!(out.stdout.contains("<REDACTED>"));
}

#[test]
fn command_log_ring_roundtrips_compressed_output() {
    use wsldesktop_native::runtime::command::MAX_COMMAND_LOG_ENTRIES;
    let ring = CommandLogRing::new();
    let mut big = String::new();
    for i in 0..800 {
        big.push_str(&format!(
            "line {i}: 诊断日志 Authorization: Bearer secret{i} payload\n"
        ));
    }
    let expected = redact_text(&big);
    ring.record(
        "wslc",
        CommandOrigin::UserOperation,
        false,
        "wslc.exe",
        &[],
        Some(0),
        3,
        &big,
        "err-stderr",
        0,
        None,
        42,
    );
    let summary = ring.snapshot().pop().expect("summary");
    let out = ring.output(summary.id).expect("output");
    assert_eq!(out.stdout, expected);
    assert_eq!(out.stderr, "err-stderr");
    for i in 0..MAX_COMMAND_LOG_ENTRIES {
        ring.record(
            "wsl",
            CommandOrigin::UserOperation,
            false,
            "wsl.exe",
            &[],
            Some(0),
            1,
            "ok",
            "",
            0,
            None,
            100 + i as u64,
        );
    }
    assert!(ring.output(summary.id).is_none());
}

#[test]
fn redact_text_only_scans_retained_prefix() {
    let mut input = "a".repeat(16 * 1024 + 64);
    input.push_str(" password=late");
    let out = redact_text(&input);
    assert!(out.starts_with(&"a".repeat(16 * 1024)));
    assert!(out.ends_with("[truncated]"));
    assert!(!out.contains("<REDACTED>"));
}

#[test]
fn ini_parse_and_patch_preserves_comments_and_crlf() {
    let src = "# top comment\r\n[wsl2]\r\nmemory=8GB # inline note\r\nswap=2GB\r\n";
    let schema = wslconfig_fields();
    let parsed = parse_ini(src, &schema);
    assert_eq!(
        parsed.values.get("wsl2.memory").map(String::as_str),
        Some("8GB")
    );
    assert_eq!(
        parsed.values.get("wsl2.swap").map(String::as_str),
        Some("2GB")
    );
    assert!(parsed.diagnostics.is_empty());

    let patched = patch_ini(src, "wsl2", "memory", Some("16GB"));
    assert!(patched.contains("# top comment\r\n"));
    assert!(patched.contains("memory=16GB # inline note\r\n"));
    assert!(patched.contains("swap=2GB\r\n"));

    let removed = patch_ini(src, "wsl2", "swap", None);
    assert!(!removed.contains("swap=2GB"));
    assert!(removed.contains("memory=8GB # inline note"));
}

#[test]
fn ini_inserts_missing_section_and_key() {
    let src = "[wsl2]\nmemory=4GB\n";
    let out = patch_ini(src, "experimental", "autoMemoryReclaim", Some("gradual"));
    assert!(out.contains("[experimental]"));
    assert!(out.contains("autoMemoryReclaim=gradual"));
}

#[test]
fn ini_schema_has_expected_field_counts() {
    assert_eq!(wslconfig_fields().len(), 31);
    assert_eq!(wsl_conf_fields().len(), 19);
    assert_eq!(wslc_settings_fields().len(), 12);
}

#[test]
fn ini_value_validation() {
    assert!(validate_ini_value("boolean", "true", &[]).is_none());
    assert!(validate_ini_value("boolean", "maybe", &[]).is_some());
    assert!(validate_ini_value("positiveCount", "0", &[]).is_some());
    assert!(validate_ini_value("positiveCount", "4", &[]).is_none());
    assert!(validate_ini_value("size", "8GB", &[]).is_none());
    assert!(validate_ini_value("size", "8XB", &[]).is_some());
}

#[test]
fn config_encoding_round_trip_utf16le_and_bom() {
    let text = "[wsl2]\r\nmemory=8GB\r\n";
    let utf8 = encode_config_bytes(text, "utf-8");
    let (decoded, enc) = decode_config_bytes(&utf8);
    assert_eq!(decoded, text);
    assert_eq!(enc, "utf-8");

    let utf8_bom = encode_config_bytes(text, "utf-8-bom");
    assert_eq!(&utf8_bom[..3], &[0xEF, 0xBB, 0xBF]);
    let (decoded2, enc2) = decode_config_bytes(&utf8_bom);
    assert_eq!(decoded2, text);
    assert_eq!(enc2, "utf-8-bom");

    let utf16 = encode_config_bytes(text, "utf-16le-bom");
    assert_eq!(&utf16[..2], &[0xFF, 0xFE]);
    let (decoded3, enc3) = decode_config_bytes(&utf16);
    assert_eq!(decoded3, text);
    assert_eq!(enc3, "utf-16le-bom");
}

#[test]
fn yaml_parse_and_patch_preserves_comments_bom_and_line_endings() {
    let src = "\u{FEFF}# comment\r\nsession:\r\n  cpuCount: 4 # cores\r\n  memorySize: 4GB\r\ncredentialStore: file\r\n";
    let doc = WslcSettingsDocument::parse(src);
    assert!(doc.has_bom);
    assert_eq!(doc.line_ending, "\r\n");
    assert_eq!(
        doc.values.get("session.cpuCount").map(String::as_str),
        Some("4")
    );
    assert!(doc.unknown_paths.is_empty());
    assert!(doc.diagnostics.is_empty());

    let mut changes = BTreeMap::new();
    changes.insert("session.cpuCount".to_owned(), Some("8".to_owned()));
    let patched = doc.with_changes(&changes);
    assert!(patched.starts_with('\u{FEFF}'));
    assert!(patched.contains("  cpuCount: 8 # cores\r\n"));
    assert!(patched.contains("  memorySize: 4GB\r\n"));
    assert!(patched.contains("# comment\r\n"));
}

#[test]
fn yaml_unknown_path_detection_and_validation() {
    let src = "session:\n  cpuCount: 4\n  unknownKey: 1\n";
    let doc = WslcSettingsDocument::parse(src);
    assert!(doc.unknown_paths.contains(&"session.unknownKey".to_owned()));

    let bad = WslcSettingsDocument::parse("session:\n  cpuCount: 0\n");
    assert!(!bad.diagnostics.is_empty());
    assert!(validate_yaml_value("session.cpuCount", "4").is_none());
    assert!(validate_yaml_value("session.cpuCount", "0").is_some());
    assert!(validate_yaml_value("session.memorySize", "4GB").is_none());
    assert!(validate_yaml_value("session.memorySize", "4GBX").is_some());
}

#[test]
fn patch_config_source_updates_nested_yaml_and_ini() {
    let yaml =
        "session:\n  cpuCount: 4 # cores\n  memorySize: 4GB\nexperimental:\n  portRelay: false\n";
    let out = patch_config_source(
        "wslcSettings",
        yaml,
        &[
            KeyValueEntry {
                key: "session.cpuCount".to_owned(),
                value: "8".to_owned(),
            },
            KeyValueEntry {
                key: "experimental.portRelay".to_owned(),
                value: "true".to_owned(),
            },
        ],
    )
    .expect("nested YAML patch should succeed");
    assert!(out.contains("cpuCount: 8 # cores"), "patched: {out}");
    assert!(out.contains("portRelay: true"), "patched: {out}");
    assert!(out.contains("memorySize: 4GB"), "patched: {out}");

    let invalid = patch_config_source(
        "wslcSettings",
        yaml,
        &[KeyValueEntry {
            key: "session.cpuCount".to_owned(),
            value: "0".to_owned(),
        }],
    );
    assert!(invalid.is_err());

    let ini = "[wsl2]\nmemory=4GB\n";
    let patched = patch_config_source(
        "wslconfig",
        ini,
        &[
            KeyValueEntry {
                key: "wsl2.memory".to_owned(),
                value: "8GB".to_owned(),
            },
            KeyValueEntry {
                key: "wsl2.processors".to_owned(),
                value: "4".to_owned(),
            },
        ],
    )
    .expect("INI patch should succeed");
    assert!(patched.contains("memory=8GB"), "patched: {patched}");
    assert!(patched.contains("processors=4"), "patched: {patched}");

    let diagnostics = validate_config_source("wslconfig", "[wsl2]\nbroken").unwrap();
    assert!(diagnostics.iter().any(|d| d.severity == "error"));
}

#[test]
fn yaml_storage_size_parsing() {
    assert_eq!(parse_binary_storage_bytes("1MiB"), Some(1024 * 1024));
    assert_eq!(
        parse_binary_storage_bytes("4GB"),
        Some(4 * 1024 * 1024 * 1024)
    );
    assert_eq!(parse_binary_storage_bytes("512MB"), Some(512 * 1024 * 1024));
    assert_eq!(
        parse_binary_storage_bytes("1TiB"),
        Some(1024 * 1024 * 1024 * 1024)
    );
    assert_eq!(parse_binary_storage_bytes("abc"), None);
}

#[test]
fn yaml_sha256_fingerprint_is_stable() {
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn terminal_template_validation() {
    assert!(validate_terminal_template("wt.exe -w 0 new-tab -- {command}").is_ok());
    assert!(validate_terminal_template("wt.exe {command} {command}").is_err());
    assert!(validate_terminal_template("wt.exe {command} {other}").is_err());
    assert!(validate_terminal_template("wt.exe no-placeholder").is_err());
}

#[test]
fn task_engine_locks_and_history() {
    let engine = TaskEngine::new();
    let (id1, _tok1) = engine
        .create_task(
            "wsl_start",
            "Debian",
            &[ResourceLock::WslDistroExclusive("Debian".to_owned())],
            false,
            None,
        )
        .unwrap();
    // Same distro exclusive lock conflicts.
    let conflict = engine.create_task(
        "wsl_compact",
        "Debian",
        &[ResourceLock::WslDistroExclusive("Debian".to_owned())],
        true,
        None,
    );
    assert!(conflict.is_err());
    let err = conflict.err().unwrap();
    assert!(err.starts_with("ERR_RESOURCE_LOCKED"));

    engine.update_progress(
        id1,
        wsldesktop_native::api::TaskProgress {
            kind: "steps".to_owned(),
            completed: Some(1),
            total: Some(4),
            transferred_bytes: None,
            total_bytes: None,
            layers: Vec::new(),
        },
    );
    engine.append_log(id1, "line one");
    assert_eq!(engine.task_log(id1), vec!["line one".to_owned()]);

    engine
        .finish_task(id1, "succeeded", Some("done".to_owned()), None)
        .expect("finish_task should persist task history");
    let snap = engine.snapshot();
    assert_eq!(snap.len(), 1);
    assert_eq!(snap[0].state, "succeeded");

    // After finish, the lock is released so a new task can acquire it.
    let (_id2, _tok2) = engine
        .create_task(
            "wsl_start",
            "Debian",
            &[ResourceLock::WslDistroExclusive("Debian".to_owned())],
            false,
            None,
        )
        .unwrap();
}

#[cfg(windows)]
#[test]
fn hidden_command_streaming_reports_lines_and_logs() {
    let log = CommandLogRing::new();
    let exe = wsldesktop_native::platform::system32_path("cmd.exe")
        .display()
        .to_string();
    let args = vec!["/C".to_owned(), "echo first & echo second".to_owned()];
    let mut lines = Vec::new();
    let out = wsldesktop_native::platform::run_hidden_command_streaming(
        &log,
        "test",
        &exe,
        &args,
        None,
        None,
        std::time::Duration::from_secs(10),
        None,
        None,
        &mut |line| lines.push(line.to_owned()),
    )
    .expect("streaming command should run");
    assert!(out.success());
    assert!(lines.iter().any(|line| line.trim() == "first"));
    assert!(lines.iter().any(|line| line.trim() == "second"));
    assert!(out.stdout.contains("first"));
    assert_eq!(log.snapshot().len(), 1);
}

#[test]
fn task_cancel_respects_non_interruptible() {
    let engine = TaskEngine::new();
    let (id, _tok) = engine
        .create_task("wsl_import", "Debian", &[], true, None)
        .unwrap();
    let err = engine.cancel_task(id).unwrap_err();
    assert!(err.starts_with("ERR_NON_INTERRUPTIBLE"));
    engine.set_non_interruptible(id, false);
    engine.cancel_task(id).unwrap();
    let snap = engine.snapshot();
    assert_eq!(snap[0].state, "cancelling");
}

#[test]
fn settings_round_trip_and_corrupt_quarantine() {
    let dir = std::env::temp_dir().join(format!(
        "wsldesktop-test-{}-{}",
        std::process::id(),
        wsldesktop_native::runtime::settings::unix_now_ms()
    ));
    std::fs::create_dir_all(&dir).unwrap();

    let mut s = wsldesktop_native::api::AppSettings {
        theme_preference: "dark".to_owned(),
        autostart_wsl_distros: vec!["Debian".to_owned()],
        sidebar_width: 320,
        terminal_dock_height: 360,
        ..Default::default()
    };
    let saved = save_settings(&dir, &s).unwrap();
    assert_eq!(saved.theme_preference, "dark");

    let (loaded, warning) = load_settings(&dir);
    assert!(warning.is_none());
    assert_eq!(loaded.theme_preference, "dark");
    assert_eq!(loaded.autostart_wsl_distros, vec!["Debian".to_owned()]);
    assert_eq!(loaded.sidebar_width, 320);
    assert_eq!(loaded.terminal_dock_height, 360);

    // Out-of-range panel sizes are clamped on save.
    s.sidebar_width = 5;
    s.terminal_dock_height = 9000;
    let clamped = save_settings(&dir, &s).unwrap();
    assert_eq!(clamped.sidebar_width, 180);
    assert_eq!(clamped.terminal_dock_height, 520);

    // Corrupt file gets quarantined and defaults are returned.
    let path = wsldesktop_native::runtime::settings::settings_path(&dir);
    std::fs::write(&path, b"{not valid json").unwrap();
    let (recovered, warning) = load_settings(&dir);
    assert!(warning.is_some());
    assert_eq!(recovered.theme_preference, "system");
    let corrupt_files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains(".corrupt."))
        .collect();
    assert!(!corrupt_files.is_empty());

    // Invalid terminal template rejected.
    s.terminal_profile.kind = "custom".to_owned();
    s.terminal_profile.template = Some("no placeholder".to_owned());
    assert!(save_settings(&dir, &s).is_err());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn atomic_write_replaces_existing() {
    let dir = std::env::temp_dir().join(format!("wsldesktop-atomic-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("file.txt");
    atomic_write_bytes(&target, b"first").unwrap();
    atomic_write_bytes(&target, b"second").unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"second");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn crc32c_known_vector() {
    // CRC-32C of "123456789" is 0xE3069283.
    assert_eq!(crc32c(b"123456789"), 0xE3069283);
}

#[test]
fn vhd_footer_parsing() {
    // Minimal 512-byte fixed VHD footer: "conectix", disk type 2 (fixed), capacity 1GiB.
    let mut footer = vec![0u8; 512];
    footer[..8].copy_from_slice(b"conectix");
    footer[60..64].copy_from_slice(&2u32.to_be_bytes());
    footer[48..56].copy_from_slice(&(1024u64 * 1024 * 1024).to_be_bytes());
    // Checksum field zeroed while computing.
    let mut sum: u32 = 0;
    for (i, b) in footer.iter().enumerate() {
        if !(64..68).contains(&i) {
            sum = sum.wrapping_add(*b as u32);
        }
    }
    let checksum = !sum;
    footer[64..68].copy_from_slice(&checksum.to_be_bytes());

    let mut cursor = std::io::Cursor::new(footer);
    let info = parse_vhd_footer(&mut cursor).unwrap();
    assert_eq!(info.capacity_bytes, Some(1024 * 1024 * 1024));
    assert!(info.is_fixed);
    assert!(!info.is_sparse);
}

#[test]
fn vhdx_minimal_header_parsing() {
    const GUID_METADATA: [u8; 16] = [
        0x06, 0xA2, 0x7C, 0x8B, 0x90, 0x47, 0x9A, 0x4B, 0xB8, 0xFE, 0x57, 0x5F, 0x05, 0x0F, 0x88,
        0x6E,
    ];
    const GUID_VIRTUAL_DISK_SIZE: [u8; 16] = [
        0x24, 0x42, 0xA5, 0x2F, 0x1B, 0xCD, 0x76, 0x48, 0xB2, 0x11, 0x5D, 0xBE, 0xD8, 0x3B, 0xF4,
        0xB8,
    ];
    let mut data = vec![0u8; 512 * 1024];
    data[0..8].copy_from_slice(b"vhdxfile");

    // Header 1 at 64 KiB: signature "head", checksum at 4..8, sequence at 8..16.
    let h1 = 64 * 1024;
    data[h1..h1 + 4].copy_from_slice(b"head");
    data[h1 + 8..h1 + 16].copy_from_slice(&1u64.to_le_bytes());
    let mut header = vec![0u8; 4096];
    header.copy_from_slice(&data[h1..h1 + 4096]);
    let checksum = crc32c(&header);
    data[h1 + 4..h1 + 8].copy_from_slice(&checksum.to_le_bytes());

    // Region table at 192 KiB: signature "regi", entry count at 8..12, entries from 16.
    let rt = 192 * 1024;
    data[rt..rt + 4].copy_from_slice(b"regi");
    data[rt + 8..rt + 12].copy_from_slice(&1u32.to_le_bytes());
    data[rt + 16..rt + 32].copy_from_slice(&GUID_METADATA);
    data[rt + 32..rt + 40].copy_from_slice(&(256u64 * 1024).to_le_bytes());
    data[rt + 40..rt + 44].copy_from_slice(&(64u32 * 1024).to_le_bytes());

    // Metadata region at 256 KiB: signature "metadata", item count at 10..12, items from 32.
    let mt = 256 * 1024;
    data[mt..mt + 8].copy_from_slice(b"metadata");
    data[mt + 10..mt + 12].copy_from_slice(&1u16.to_le_bytes());
    // Item 0: GUID_VIRTUAL_DISK_SIZE, offset 64, length 8.
    data[mt + 32..mt + 48].copy_from_slice(&GUID_VIRTUAL_DISK_SIZE);
    data[mt + 48..mt + 52].copy_from_slice(&64u32.to_le_bytes());
    data[mt + 52..mt + 56].copy_from_slice(&8u32.to_le_bytes());
    data[mt + 64..mt + 72].copy_from_slice(&(1024u64 * 1024 * 1024).to_le_bytes());

    let mut cursor = std::io::Cursor::new(data);
    let info = parse_vhdx(&mut cursor).unwrap();
    assert_eq!(info.capacity_bytes, Some(1024 * 1024 * 1024));
    assert!(!info.is_fixed);
}

#[test]
fn conpty_session_emits_output_and_exit() {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use wsldesktop_native::api::{StreamMessage, TerminalTarget};

    let target = TerminalTarget {
        kind: "defaultWsl".to_owned(),
        ..Default::default()
    };
    let messages: Arc<Mutex<Vec<StreamMessage>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = messages.clone();
    let inner = wsldesktop_native::terminal::ConPtyInner::spawn(&target, 100, 28, move |msg| {
        sink.lock().unwrap().push(msg);
    })
    .expect("ConPTY spawn should succeed");

    // Wait up to 15 seconds for the WSL shell prompt / initial output.
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut combined = String::new();
    let mut got_initial = false;
    while Instant::now() < deadline {
        {
            let msgs = messages.lock().unwrap();
            combined = msgs
                .iter()
                .filter(|m| m.kind == "data")
                .filter_map(|m| m.data.clone())
                .collect::<Vec<_>>()
                .join("");
            if combined.contains("$") || combined.contains("#") || combined.contains("~") {
                got_initial = true;
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        got_initial,
        "WSL prompt not received; combined={combined:?}"
    );

    // Run a marker command inside the WSL shell and verify its output arrives.
    let _ = inner.write("echo WSLDESKTOP_CONPTY_OK\r");
    let deadline2 = Instant::now() + Duration::from_secs(10);
    let mut got_marker = false;
    while Instant::now() < deadline2 {
        {
            let msgs = messages.lock().unwrap();
            combined = msgs
                .iter()
                .filter(|m| m.kind == "data")
                .filter_map(|m| m.data.clone())
                .collect::<Vec<_>>()
                .join("");
            if combined.contains("WSLDESKTOP_CONPTY_OK") {
                got_marker = true;
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = inner.write("exit\r");
    let deadline3 = Instant::now() + Duration::from_secs(10);
    let mut got_exit = false;
    while Instant::now() < deadline3 {
        {
            let msgs = messages.lock().unwrap();
            if msgs.iter().any(|m| m.kind == "exit") {
                got_exit = true;
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    inner.close();
    assert!(
        got_marker,
        "WSL marker output not received; combined={combined:?}"
    );
    assert!(
        got_exit,
        "WSL shell did not report exit; combined={combined:?}"
    );
}

#[test]
fn task_engine_records_command_log_lines_in_task_log() {
    let ring = CommandLogRing::new();
    let engine = Arc::new(TaskEngine::new());
    let (id, _token) = engine
        .create_task("wsl_start", "Debian", &[], false, None)
        .expect("task created");
    let engine_sink = engine.clone();
    ring.set_task_sink(Arc::new(move |entry| {
        engine_sink.append_command_log(entry);
    }));
    ring.record(
        "wsl",
        CommandOrigin::UserOperation,
        false,
        "wsl.exe",
        &[
            "--distribution".to_owned(),
            "Debian".to_owned(),
            "--exec".to_owned(),
            "/bin/true".to_owned(),
        ],
        Some(0),
        42,
        "ok",
        "",
        0,
        Some(id),
        1_700_000_000_000,
    );
    let lines = engine.task_log(id);
    assert!(
        lines
            .iter()
            .any(|l| l.contains("$ wsl.exe --distribution Debian --exec /bin/true")),
        "lines: {lines:?}"
    );
    assert!(
        lines.iter().any(|l| l.contains("exit 0")),
        "lines: {lines:?}"
    );
}

#[test]
fn task_logs_roundtrip_after_seal_and_append() {
    let engine = Arc::new(TaskEngine::new());
    let (id, _token) = engine
        .create_task("wsl_import", "Debian", &[], false, None)
        .expect("task created");
    let lines: Vec<String> = (0..600)
        .map(|i| format!("第{i}行 Authorization: Bearer secret{i}\n细节"))
        .collect();
    for line in &lines {
        engine.append_log(id, line.clone());
    }
    engine
        .finish_task(id, "succeeded", Some("ok".to_owned()), None)
        .expect("task finished");
    let expected: Vec<String> = lines.iter().map(|line| redact_text(line)).collect();
    assert_eq!(engine.task_log(id), expected);
    engine.append_log(id, "late line".to_owned());
    let reopened = engine.task_log(id);
    assert_eq!(reopened.len(), expected.len() + 1);
    assert_eq!(reopened[0], expected[0]);
    assert_eq!(reopened[expected.len()], "late line");
}

#[test]
fn task_logs_keep_the_bounded_tail_after_seal() {
    let engine = Arc::new(TaskEngine::new());
    let (id, _token) = engine
        .create_task("wsl_export", "Debian", &[], false, None)
        .expect("task created");
    for i in 0..2005 {
        engine.append_log(id, format!("line {i}"));
    }
    engine
        .finish_task(id, "succeeded", Some("ok".to_owned()), None)
        .expect("task finished");
    let lines = engine.task_log(id);
    assert_eq!(lines.len(), 2000);
    assert_eq!(lines.first().map(String::as_str), Some("line 5"));
    assert_eq!(lines.last().map(String::as_str), Some("line 2004"));
}

#[test]
fn wslc_resource_parser_handles_case_variants_and_types() {
    use wsldesktop_native::wslc::resources::parse_wslc_ndjson;
    let ndjson = concat!(
        "{\"ID\":\"c1\",\"Names\":\"web\",\"State\":\"running\",\"Image\":\"nginx:latest\",\"Ports\":\"8080\",\"SizeBytes\":4096}\n",
        "{\"id\":\"i1\",\"Repository\":\"nginx\",\"Tag\":\"latest\",\"Size\":\"bad\",\"Containers\":0}\n",
        "{\"Name\":\"vol\",\"Driver\":\"guest\",\"Subnet\":42}\n",
        "not-json\n"
    );
    let rows = parse_wslc_ndjson("sess", "container", ndjson);
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].id, "c1");
    assert_eq!(rows[0].name, "web");
    assert_eq!(rows[0].size_bytes, Some(4096));
    assert_eq!(rows[1].id, "i1");
    assert_eq!(rows[1].name, "i1");
    assert_eq!(rows[1].size_bytes, None);
    assert_eq!(rows[2].id, "vol");
    assert_eq!(rows[2].name, "vol");
    assert_eq!(rows[2].driver.as_deref(), Some("guest"));
    assert_eq!(rows[2].subnet, None);

    let images = parse_wslc_ndjson(
        "sess",
        "image",
        "{\"ID\":\"sha256:x\",\"Repository\":\"nginx\",\"Tag\":\"<none>\"}\n",
    );
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].name, "nginx");
    assert_eq!(images[0].id, "sha256:x");

    let array = parse_wslc_ndjson("sess", "volume", "[{\"Name\":\"v1\",\"Driver\":\"vhd\"}]");
    assert_eq!(array.len(), 1);
    assert_eq!(array[0].name, "v1");
    assert_eq!(array[0].driver.as_deref(), Some("vhd"));
}

#[test]
fn diagnostics_export_contains_redacted_command_output() {
    use std::io::Read;
    use wsldesktop_native::api::{WslSnapshot, WslcSnapshot};
    use wsldesktop_native::runtime::diagnostics::export_diagnostics;
    let ring = CommandLogRing::new();
    let mut output = String::new();
    for i in 0..30 {
        output.push_str(&format!(
            "line {i}: Authorization: Bearer topsecret-token\n"
        ));
    }
    ring.record(
        "wsl",
        CommandOrigin::UserOperation,
        false,
        "wsl.exe",
        &["--version".to_owned()],
        Some(0),
        5,
        &output,
        "KEEP_THIS_MARKER",
        0,
        None,
        1,
    );
    let commands = ring.full_snapshot();
    let dir = std::env::temp_dir().join(format!("wsldesktop-diag-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let out = dir.join("diag.zip");
    let summary = export_diagnostics(
        &dir,
        &out,
        false,
        "9.9.9",
        &WslSnapshot::default(),
        &WslcSnapshot::default(),
        &[],
        &commands,
        &[],
    )
    .expect("export");
    assert!(summary.bytes > 0);
    let file = std::fs::File::open(&out).expect("zip file");
    let mut archive = zip::ZipArchive::new(file).expect("zip archive");
    let mut entry = archive.by_name("commands.json").expect("commands.json");
    let mut text = String::new();
    entry.read_to_string(&mut text).expect("read commands.json");
    assert!(text.contains("KEEP_THIS_MARKER"));
    assert!(!text.contains("topsecret-token"));
    assert!(text.contains("<REDACTED>"));
    drop(entry);
    let mut system = archive.by_name("system.json").expect("system.json");
    let mut system_json = String::new();
    system
        .read_to_string(&mut system_json)
        .expect("read system.json");
    assert!(system_json.contains("\"appVersion\": \"9.9.9\""));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn app_version_matches_nsh_manifest() {
    let manifest: serde_json::Value =
        serde_json::from_str(include_str!("../../../nsh.json")).expect("nsh.json parses");
    assert_eq!(
        manifest["version"].as_str(),
        Some(env!("CARGO_PKG_VERSION")),
        "nsh.json version must match wsldesktop-native Cargo.toml version"
    );
}

#[test]
fn command_log_records_background_probes_by_default() {
    let ring = CommandLogRing::new();
    ring.record(
        "wsl",
        CommandOrigin::BackgroundProbe,
        false,
        "wsl.exe",
        &["--list".to_owned()],
        Some(0),
        5,
        "ok",
        "",
        0,
        None,
        1_700_000_000_000,
    );
    assert_eq!(ring.snapshot().len(), 1);
}

#[test]
fn vhdx_real_metadata_region_parses_capacity_and_logical_bytes() {
    use wsldesktop_native::platform::virtual_disk::{crc32c, parse_vhdx};
    // Mirrors the layout written by WSL: 1 MiB metadata region at 2 MiB with
    // metadata items past 64 KiB, a 32 MiB block size, and a 2 GiB virtual disk.
    let mut data = vec![0u8; 8 * 1024 * 1024];
    data[0..8].copy_from_slice(b"vhdxfile");
    let h1 = 64 * 1024;
    data[h1..h1 + 4].copy_from_slice(b"head");
    data[h1 + 8..h1 + 16].copy_from_slice(&1u64.to_le_bytes());
    let checksum = crc32c(&data[h1..h1 + 4096]);
    data[h1 + 4..h1 + 8].copy_from_slice(&checksum.to_le_bytes());

    const GUID_METADATA: [u8; 16] = [
        0x06, 0xA2, 0x7C, 0x8B, 0x90, 0x47, 0x9A, 0x4B, 0xB8, 0xFE, 0x57, 0x5F, 0x05, 0x0F, 0x88,
        0x6E,
    ];
    const GUID_BAT: [u8; 16] = [
        0x66, 0x77, 0xC2, 0x2D, 0x23, 0xF6, 0x00, 0x42, 0x9D, 0x64, 0x11, 0x5E, 0x9B, 0xFD, 0x4A,
        0x08,
    ];
    const GUID_FILE_PARAMS: [u8; 16] = [
        0x37, 0x67, 0xA1, 0xCA, 0x36, 0xFA, 0x43, 0x4D, 0xB3, 0xB6, 0x33, 0xF0, 0xAA, 0x44, 0xE7,
        0x6B,
    ];
    const GUID_DISK_SIZE: [u8; 16] = [
        0x24, 0x42, 0xA5, 0x2F, 0x1B, 0xCD, 0x76, 0x48, 0xB2, 0x11, 0x5D, 0xBE, 0xD8, 0x3B, 0xF4,
        0xB8,
    ];
    let rt = 192 * 1024;
    data[rt..rt + 4].copy_from_slice(b"regi");
    data[rt + 8..rt + 12].copy_from_slice(&2u32.to_le_bytes());
    data[rt + 16..rt + 32].copy_from_slice(&GUID_METADATA);
    data[rt + 32..rt + 40].copy_from_slice(&(1024u64 * 1024).to_le_bytes());
    data[rt + 40..rt + 44].copy_from_slice(&(1024u32 * 1024).to_le_bytes());
    data[rt + 48..rt + 64].copy_from_slice(&GUID_BAT);
    data[rt + 64..rt + 72].copy_from_slice(&(2u64 * 1024 * 1024).to_le_bytes());
    data[rt + 72..rt + 76].copy_from_slice(&(64u32 * 1024).to_le_bytes());

    let mt = 1024 * 1024;
    data[mt..mt + 8].copy_from_slice(b"metadata");
    data[mt + 10..mt + 12].copy_from_slice(&2u16.to_le_bytes());
    // Metadata items live above 64 KiB (0x10000), as in real VHDX files.
    data[mt + 32..mt + 48].copy_from_slice(&GUID_FILE_PARAMS);
    data[mt + 48..mt + 52].copy_from_slice(&0x10000u32.to_le_bytes());
    data[mt + 52..mt + 56].copy_from_slice(&8u32.to_le_bytes());
    data[mt + 64..mt + 80].copy_from_slice(&GUID_DISK_SIZE);
    data[mt + 80..mt + 84].copy_from_slice(&0x10008u32.to_le_bytes());
    data[mt + 84..mt + 88].copy_from_slice(&8u32.to_le_bytes());
    data[mt + 0x10000..mt + 0x10004].copy_from_slice(&(32u32 * 1024 * 1024).to_le_bytes());
    data[mt + 0x10004..mt + 0x10008].copy_from_slice(&0u32.to_le_bytes());
    data[mt + 0x10008..mt + 0x10010].copy_from_slice(&(2u64 * 1024 * 1024 * 1024).to_le_bytes());

    let bat = 2 * 1024 * 1024;
    // Two fully-present payload blocks (state 6) followed by unmapped entries.
    data[bat..bat + 8].copy_from_slice(&(6u64 | (1u64 << 20)).to_le_bytes());
    data[bat + 8..bat + 16].copy_from_slice(&(6u64 | (2u64 << 20)).to_le_bytes());

    let mut cursor = std::io::Cursor::new(data);
    let info = parse_vhdx(&mut cursor).unwrap();
    assert_eq!(info.capacity_bytes, Some(2 * 1024 * 1024 * 1024));
    assert_eq!(info.allocation, "dynamic");
    assert_eq!(info.logical_bytes, Some(64 * 1024 * 1024));
}

#[test]
fn font_family_names_are_normalized_and_deduplicated() {
    use wsldesktop_native::platform::fonts::{normalize_font_family_names, parse_font_value_name};
    assert_eq!(
        parse_font_value_name("Cambria & Cambria Math (TrueType)").as_deref(),
        Some("Cambria")
    );
    assert_eq!(
        parse_font_value_name("Arial (TrueType)").as_deref(),
        Some("Arial")
    );
    assert_eq!(
        parse_font_value_name("Arial Black (TrueType)").as_deref(),
        Some("Arial Black")
    );
    assert_eq!(
        parse_font_value_name("Bahnschrift Light Condensed (TrueType)").as_deref(),
        Some("Bahnschrift Light Condensed")
    );
    let names = normalize_font_family_names(&[
        "Arial (TrueType)".to_owned(),
        "Arial (OpenType)".to_owned(),
        "Consolas (TrueType)".to_owned(),
        "Segoe UI (TrueType)".to_owned(),
    ]);
    assert_eq!(names, vec!["Arial", "Consolas", "Segoe UI"]);
}

#[test]
fn lxss_registry_reads_live_distro_and_disk_metadata() {
    // Real-host integration: the registry lookup must resolve installed distros so
    // their BasePath/VhdFileName and VHDX size fields populate the UI.
    if cfg!(not(windows)) {
        return;
    }
    let entries = wsldesktop_native::wsl::read_lxss_registry();
    // Registry enumeration is the sole source of BasePath/VhdFileName for WSL2 distros.
    for e in &entries {
        assert!(!e.registry_id.is_empty());
        assert!(!e.name.is_empty());
    }
    if entries.is_empty() {
        // No WSL distro registered on this host: nothing to verify beyond the API contract.
        return;
    }
    let entry = entries.iter().find(|e| e.base_path.is_some());
    assert!(
        entry.is_some(),
        "registered distro entries must carry BasePath"
    );
    let base = entry.unwrap().base_path.clone().unwrap();
    let vhd = entry
        .unwrap()
        .vhd_file_name
        .clone()
        .unwrap_or_else(|| "ext4.vhdx".to_owned());
    let disk = std::path::Path::new(&base).join(&vhd);
    if disk.exists() {
        let info = wsldesktop_native::platform::virtual_disk::inspect_virtual_disk(&disk).unwrap();
        assert!(
            info.capacity_bytes.is_some_and(|b| b > 0),
            "VHDX capacity must parse"
        );
        assert!(
            info.logical_bytes.is_some_and(|b| b > 0),
            "VHDX logical usage must parse"
        );
        assert!(
            info.allocated_bytes.is_some_and(|b| b > 0),
            "host allocation must be reported"
        );
    }
}
