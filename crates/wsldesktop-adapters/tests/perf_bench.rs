#![cfg(windows)]

use std::{
    fs,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use wsldesktop_adapters::{
    command::Win32CommandRunner,
    telemetry::NativeHostTelemetryPort,
    wsl::{NativeDiskMetadata, NativeWslGateway},
    wslc::NativeWslcGateway,
};
use wsldesktop_core::{
    diagnostic::{LocalPrivacy, StreamingRedactor, redact_text},
    error::DomainResult,
    ports::{
        CancellationToken, CommandOutput, CommandRunner, CommandSpec, DiskMetadataPort,
        HostTelemetryPort, RegistryDistro, WslGateway, WslcGateway,
    },
    telemetry::{StorageEngine, StoragePath, TelemetryRequest},
    terminal_screen::TerminalScreen,
    test_support::{FakeDiskMetadataPort, FakeRegistryPort},
};

fn bench_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("wsldesktop-bench-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
#[ignore = "performance benchmark"]
fn bench_redaction_and_privacy() {
    let normal: Vec<String> = (0..10_000)
        .map(|i| {
            format!(
                "2026-12-13T10:00:{:02}.{:03}Z INFO container-runtime worker={} event=healthcheck status=ok latency_ms=1.42",
                i % 60,
                i % 1000,
                i % 16
            )
        })
        .collect();
    let mixed: Vec<String> = normal
        .iter()
        .enumerate()
        .map(|(i, line)| {
            if i % 100 == 0 {
                format!("Authorization: Bearer tok_{i}_secret_value https://user:pass{i}@registry.example.com/v2/")
            } else {
                line.clone()
            }
        })
        .collect();
    let start = Instant::now();
    let mut len: usize = normal.iter().map(|line| redact_text(line).len()).sum();
    let redact_normal = start.elapsed();
    let start = Instant::now();
    let mut redactor = StreamingRedactor::default();
    len += mixed
        .iter()
        .map(|line| redactor.redact(line).len())
        .sum::<usize>();
    let stream_mixed = start.elapsed();
    let privacy = LocalPrivacy::new("alice", "WORKSTATION-01", "S-1-5-21-12345-67890");
    let start = Instant::now();
    len += normal
        .iter()
        .map(|line| privacy.anonymize(line).len())
        .sum::<usize>();
    let anonymize_normal = start.elapsed();
    println!(
        "BENCH redaction: redact_normal_10k={redact_normal:?} stream_mixed_10k={stream_mixed:?} anonymize_normal_10k={anonymize_normal:?} sink={len}"
    );
}

#[test]
#[ignore = "performance benchmark"]
fn bench_terminal_screen_throughput() {
    let mut payload = Vec::with_capacity(4 * 1024 * 1024);
    for i in 0..50_000 {
        payload.extend_from_slice(
            format!(
                "\x1b[1;32m[INFO]\x1b[0m \x1b[36mworker-{:02}\x1b[0m compiled crate item #{:06} in \x1b[33m12.3ms\x1b[0m\r\n",
                i % 16,
                i
            )
            .as_bytes(),
        );
    }
    let mut screen = TerminalScreen::new(120, 40);
    let start = Instant::now();
    for chunk in payload.chunks(4096) {
        screen.feed(chunk);
    }
    let feed_elapsed = start.elapsed();
    let start = Instant::now();
    let spans: usize = (0..screen.total_lines())
        .map(|row| screen.line_spans(row).len())
        .sum();
    let spans_elapsed = start.elapsed();
    println!(
        "BENCH terminal: feed_50k_lines={feed_elapsed:?} line_spans_all={spans_elapsed:?} lines={} spans={spans}",
        screen.total_lines()
    );
}

#[test]
#[ignore = "performance benchmark"]
fn bench_telemetry_sampling() {
    let dir = bench_dir("tel");
    fs::create_dir_all(dir.join("volumes")).unwrap();
    for name in [
        "storage.vhdx",
        "swap.vhdx",
        "volumes/v1.vhdx",
        "volumes/v2.vhdx",
    ] {
        fs::write(dir.join(name), [0u8; 4096]).unwrap();
    }
    let req = TelemetryRequest::default()
        .with_disk_roots([dir.clone()])
        .with_storage_paths([StoragePath::new(StorageEngine::Wslc, dir.clone())])
        .with_active_wslc_sessions(["wslc-cli-user".to_owned(), "wslc-cli-dev".to_owned()]);
    let _ = NativeHostTelemetryPort.sample_for(&req).unwrap();
    let start = Instant::now();
    let mem = (0..100).fold(0u64, |acc, _| {
        acc.wrapping_add(
            NativeHostTelemetryPort
                .sample_for(&req)
                .unwrap()
                .memory_available_bytes,
        )
    });
    let elapsed = start.elapsed();
    let _ = fs::remove_dir_all(&dir);
    println!(
        "BENCH telemetry: sample_for_100x={elapsed:?} per_sample={:?} sink={mem}",
        elapsed / 100
    );
}

#[test]
#[ignore = "performance benchmark"]
fn bench_command_runner_and_large_output() {
    let runner = Win32CommandRunner;
    let quick = CommandSpec::new(r"C:\Windows\System32\cmd.exe").with_args(["/C", "echo ok"]);
    let _ = runner.run(&quick, &CancellationToken::default()).unwrap();
    let start = Instant::now();
    for _ in 0..20 {
        assert_eq!(
            runner
                .run(&quick, &CancellationToken::default())
                .unwrap()
                .exit_code(),
            Some(0)
        );
    }
    let quick_elapsed = start.elapsed();
    let large_script = "for /L %i in (1,1,5000) do @echo {\"ID\":\"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\",\"Names\":\"container-bench-item-%i\",\"Status\":\"Up 2 hours\",\"Image\":\"ghcr.io/example/service:latest\"}";
    let large = CommandSpec::new(r"C:\Windows\System32\cmd.exe").with_args(["/C", large_script]);
    let start = Instant::now();
    let out = runner.run(&large, &CancellationToken::default()).unwrap();
    let large_elapsed = start.elapsed();
    assert_eq!(out.exit_code(), Some(0));
    println!(
        "BENCH command_runner: quick_20x={quick_elapsed:?} per_cmd={:?} large_5k_lines={large_elapsed:?} bytes={}",
        quick_elapsed / 20,
        out.stdout().len()
    );
}

#[test]
#[ignore = "performance benchmark"]
fn bench_disk_metadata_inspect() {
    let dir = bench_dir("disk");
    let file_path = dir.join("ext4.vhdx");
    fs::write(&file_path, [0u8; 4096]).unwrap();
    let start = Instant::now();
    let exists = (0..500)
        .filter(|_| NativeDiskMetadata.inspect(&file_path).path_exists == Some(true))
        .count();
    let elapsed = start.elapsed();
    let _ = fs::remove_dir_all(&dir);
    println!(
        "BENCH disk_inspect: inspect_500x={elapsed:?} per_call={:?} sink={exists}",
        elapsed / 500
    );
}

struct DelayedConcurrentRunner(Duration);
impl CommandRunner for DelayedConcurrentRunner {
    fn supports_concurrent_queries(&self) -> bool {
        true
    }
    fn run(&self, command: &CommandSpec, _: &CancellationToken) -> DomainResult<CommandOutput> {
        std::thread::sleep(self.0);
        let args: Vec<_> = command
            .args()
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let has = |needle| args.iter().any(|a| a == needle);
        let body: &[u8] = if has("--list") {
            b"NAME STATE VERSION\nUbuntu Stopped 2\nDebian Stopped 2\nFedora Stopped 2\nAlpine Stopped 2"
        } else if has("--version") {
            b"WSL version: 3.0.5.0"
        } else if has("--status") {
            b"Default version: 2"
        } else if args.first().map(String::as_str) == Some("version") {
            include_bytes!("../../wsldesktop-core/fixtures/wslc/version.json")
        } else if args.first().map(String::as_str) == Some("system") {
            include_bytes!("../../wsldesktop-core/fixtures/wslc/info-sessions.json")
        } else if has("list") && !has("volume") && !has("network") {
            include_bytes!("../../wsldesktop-core/fixtures/wslc/containers.ndjson")
        } else if has("images") {
            include_bytes!("../../wsldesktop-core/fixtures/wslc/images.ndjson")
        } else if has("volume") {
            include_bytes!("../../wsldesktop-core/fixtures/wslc/volumes.ndjson")
        } else {
            include_bytes!("../../wsldesktop-core/fixtures/wslc/networks.ndjson")
        };
        Ok(CommandOutput::new(Some(0), body, b""))
    }
}

#[test]
#[ignore = "performance benchmark"]
fn bench_gateway_discovery_and_resources() {
    let runner = Arc::new(DelayedConcurrentRunner(Duration::from_millis(25)));
    let entries = ["Ubuntu", "Debian", "Fedora", "Alpine"]
        .into_iter()
        .enumerate()
        .map(|(i, name)| {
            let mut e = RegistryDistro::new(format!("{{{i}}}"), name, format!(r"D:\WSL\{name}"));
            e.flags = 0xf;
            e
        })
        .collect();
    let wsl = NativeWslGateway::new(
        runner.clone(),
        Arc::new(FakeRegistryPort::default().with_response(entries)),
        Arc::new(FakeDiskMetadataPort::default()),
        PathBuf::from("wsl.exe"),
    );
    let start = Instant::now();
    assert_eq!(wsl.discover().unwrap().distros.len(), 4);
    let wsl_discover = start.elapsed();
    let wslc = NativeWslcGateway::new(runner, Some(PathBuf::from("wslc.exe")), "<USER>");
    let start = Instant::now();
    assert_eq!(wslc.list_resources("wslc-cli-<USER>").unwrap().len(), 7);
    let wslc_list = start.elapsed();
    println!(
        "BENCH gateway (25ms/cmd): wsl_discover={wsl_discover:?} wslc_list_resources={wslc_list:?}"
    );
}
