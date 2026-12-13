use crate::support::{TestDir, cancelled};
use serde_json::json;
use std::{
    fs,
    io::Read,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, UNIX_EPOCH},
};
use wsldesktop_adapters::{
    diagnostic_bundle::{append_logs, write_archive},
    logging::SessionLogs,
};
use wsldesktop_core::{
    diagnostic::{LocalPrivacy, LogLevel},
    diagnostic_bundle::{BUNDLE_LIMIT_BYTES, DiagnosticBundle},
    ports::CancellationToken,
};

fn dir_contents(dir: &TestDir) -> String {
    fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect::<Vec<_>>()
        .join("\n")
}

fn dir_names(dir: &TestDir) -> Vec<String> {
    fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

pub fn run_panic_fixture() {
    let Some(path) = std::env::var_os("WSLDESKTOP_LOG_FIXTURE") else {
        return;
    };
    let _logs = SessionLogs::new(&PathBuf::from(path), LogLevel::Info)
        .unwrap()
        .install_global()
        .unwrap();
    panic!("token=sample-panic-secret");
}

#[test]
fn session_logs_filter_info_and_debug_and_redact_before_writing() {
    let dir = TestDir::new("logs");
    let logs = SessionLogs::new(dir.path(), LogLevel::Info).unwrap();
    logs.with_default(|| {
        tracing::debug!("initial-debug-must-be-filtered");
        tracing::info!("token=sample-info-secret");
    });
    logs.set_level(LogLevel::Debug).unwrap();
    logs.with_default(|| tracing::debug!("debug-visible secret=sample-debug-secret"));
    logs.flush().unwrap();
    let contents = dir_contents(&dir);
    for forbidden in [
        "initial-debug-must-be-filtered",
        "sample-info-secret",
        "sample-debug-secret",
    ] {
        assert!(!contents.contains(forbidden));
    }
    assert!(contents.contains("debug-visible") && contents.contains("<REDACTED>"));
    let restarted = TestDir::new("logs");
    assert_eq!(
        SessionLogs::new(restarted.path(), LogLevel::Info)
            .unwrap()
            .level(),
        LogLevel::Info
    );
}

#[test]
fn session_logs_rotate_by_utc_day_and_keep_files_within_both_caps() {
    let dir = TestDir::new("logs");
    let seconds = Arc::new(AtomicU64::new(10 * 86_400));
    let clock = seconds.clone();
    let logs = SessionLogs::with_clock(dir.path(), LogLevel::Info, move || {
        UNIX_EPOCH + Duration::from_secs(clock.load(Ordering::SeqCst))
    })
    .unwrap();
    logs.with_default(|| tracing::info!("first-day"));
    logs.flush().unwrap();
    seconds.store(11 * 86_400, Ordering::SeqCst);
    logs.with_default(|| tracing::info!("second-day"));
    logs.flush().unwrap();
    let names = dir_names(&dir);
    assert_eq!(names.len(), 2);
    assert!(names.iter().any(|n| n.starts_with("app-0000000010-")));
    assert!(names.iter().any(|n| n.starts_with("app-0000000011-")));
    let line = "z".repeat(64 * 1024);
    for _ in 0..1000 {
        logs.with_default(|| tracing::info!("{line}"));
        logs.flush().unwrap();
    }
    let sizes: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().metadata().unwrap().len())
        .collect();
    assert_eq!(sizes.len(), 5);
    assert!(sizes.iter().all(|&len| len <= 10 * 1024 * 1024));
    assert!(sizes.iter().sum::<u64>() <= 50 * 1024 * 1024);
}

#[test]
fn crash_snapshots_are_bounded_redacted_and_count_toward_retention() {
    let dir = TestDir::new("logs");
    let logs = SessionLogs::new(dir.path(), LogLevel::Info).unwrap();
    logs.with_default(|| tracing::info!("normal-log"));
    logs.flush().unwrap();
    for _ in 0..7 {
        let path = logs
            .record_crash(&format!(
                "token=sample-crash-secret\n{}",
                "界".repeat(500_000)
            ))
            .unwrap();
        let text = fs::read_to_string(path).unwrap();
        assert!(text.len() <= 1024 * 1024 && !text.contains("sample-crash-secret"));
    }
    let names = dir_names(&dir);
    assert!(names.len() <= 5);
    assert!(names.iter().filter(|n| n.starts_with("crash-")).count() <= 3);
}

#[cfg(windows)]
#[test]
fn the_global_panic_hook_writes_a_sanitized_crash_snapshot() {
    use wsldesktop_core::ports::{CommandRunner, CommandSpec};
    let dir = TestDir::new("logs");
    let output = wsldesktop_adapters::command::Win32CommandRunner
        .run(
            &CommandSpec::new(std::env::current_exe().unwrap())
                .with_args(["--exact", "panic_fixture", "--nocapture"])
                .with_env("WSLDESKTOP_LOG_FIXTURE", dir.path()),
            &CancellationToken::default(),
        )
        .unwrap();
    assert_ne!(output.exit_code(), Some(0));
    let contents = dir_contents(&dir);
    assert!(contents.contains("WSLDesktop panic"));
    assert!(!contents.contains("sample-panic-secret"));
    assert!(contents.contains("token=<REDACTED>"));
}

#[cfg(windows)]
#[test]
fn native_diagnostic_privacy_reads_identity_without_starting_a_workload() {
    use wsldesktop_core::ports::HostIntegration;
    let privacy = wsldesktop_adapters::host::NativeHostIntegration::system()
        .local_privacy()
        .unwrap();
    let (user, host) = (
        std::env::var("USERNAME").unwrap(),
        std::env::var("COMPUTERNAME").unwrap(),
    );
    assert_eq!(
        privacy.anonymize(&format!("C:\\Users\\{user}\\data on {host}")),
        "C:\\Users\\<USER>\\data on <HOST>"
    );
}

#[test]
fn zip_over_25_mib_keeps_recent_logs_and_reports_truncated_old_heads() {
    let dir = TestDir::new("large-archive");
    let mut bundle = DiagnosticBundle::new(LocalPrivacy::new("alice", "pc", "sid"), true);
    let recent = "recent\n".repeat(2 * 1024 * 1024);
    let old = format!(
        "old-head\n{}old-tail user=alice token=private-token\n",
        "旧\n".repeat(4 * 1024 * 1024)
    );
    assert!(recent.len() + old.len() > BUNDLE_LIMIT_BYTES);
    bundle.add_text("logs/app-recent.log", &recent).unwrap();
    bundle.add_text("logs/app-old.log", &old).unwrap();
    let archive = bundle.finish(json!({"schema_version": 1})).unwrap();
    let path = dir.join("diagnostics.zip");
    write_archive(&archive, &path, &CancellationToken::default()).unwrap();
    let mut zip = zip::ZipArchive::new(fs::File::open(&path).unwrap()).unwrap();
    let mut total = 0;
    for ix in 0..zip.len() {
        let mut entry = zip.by_index(ix).unwrap();
        let mut text = String::new();
        entry.read_to_string(&mut text).unwrap();
        total += text.len();
        assert!(!text.contains("alice") && !text.contains("private-token"));
        match entry.name().unwrap().as_ref() {
            "system-summary.json" => {
                let summary: serde_json::Value = serde_json::from_str(&text).unwrap();
                assert_eq!(summary["truncated_logs"][0]["file"], "logs/app-old.log");
                assert!(
                    summary["truncated_logs"][0]["removed_head_bytes"]
                        .as_u64()
                        .unwrap()
                        > 0
                );
            }
            "logs/app-recent.log" => assert_eq!(text, recent),
            "logs/app-old.log" => assert!(!text.contains("old-head") && text.contains("old-tail")),
            name => panic!("unexpected entry {name}"),
        }
    }
    assert!(total <= BUNDLE_LIMIT_BYTES);
}

#[test]
fn exports_only_managed_logs_and_cancel_preserves_the_existing_destination() {
    let dir = TestDir::new("archive");
    dir.write("app-0001.log", "token=private-token\nuser=alice\n");
    dir.write("crash-0001.log", "C:\\Users\\alice\\disk.vhdx");
    dir.write("container.log", "container-secret");
    let path = dir.join("diagnostics.zip");
    let mut bundle = DiagnosticBundle::new(LocalPrivacy::new("alice", "pc", "sid"), true);
    append_logs(&mut bundle, dir.path(), &CancellationToken::default()).unwrap();
    let archive = bundle.finish(json!({"schema_version": 1})).unwrap();
    write_archive(&archive, &path, &CancellationToken::default()).unwrap();
    let original = fs::read(&path).unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&original)).unwrap();
    assert_eq!(zip.len(), 3);
    let mut text = String::new();
    zip.by_name("logs/app-0001.log")
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    assert!(text.contains("<USER>") && !text.contains("private-token"));
    assert!(write_archive(&archive, &path, &cancelled()).is_err());
    assert_eq!(fs::read(&path).unwrap(), original);
    assert!(!fs::read_dir(dir.path()).unwrap().any(|e| {
        e.unwrap()
            .path()
            .extension()
            .is_some_and(|ext| ext == "tmp")
    }));
}
