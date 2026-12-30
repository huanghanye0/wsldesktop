//! Performance benchmarks for CPU-bound and mocked-I/O paths.
//!
//! Run with:
//! `cargo test --release --manifest-path ext/wsldesktop-native/Cargo.toml --test perf -- --ignored --nocapture`

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use wsldesktop_native::api::{TelemetryRequest, WslcActionRequest};
use wsldesktop_native::config::patch_ini;
use wsldesktop_native::config::yaml::WslcSettingsDocument;
use wsldesktop_native::platform::telemetry::TelemetrySampler;
use wsldesktop_native::runtime::command::{CommandLogRing, CommandOrigin, redact_text};
use wsldesktop_native::wsl::discover_with_runner;
use wsldesktop_native::wslc::resources::list_resources_with_runner;

fn bench<F: FnMut()>(name: &str, iterations: usize, mut f: F) -> f64 {
    // Warm up once.
    f();
    let start = Instant::now();
    for _ in 0..iterations {
        f();
    }
    let elapsed = start.elapsed();
    let per = elapsed.as_secs_f64() * 1000.0 / iterations as f64;
    println!("BENCH {name}: total={elapsed:.4?} per={per:.4}ms iterations={iterations}");
    per
}

#[test]
#[ignore]
fn parse_wsl_list_10k() {
    let mut list = String::from("  NAME                   STATE           VERSION\n");
    for i in 0..10_000 {
        list.push_str(&format!("* Distro-{i:05}            Running         2\n"));
    }
    bench("parse_wsl_list_10k", 20, || {
        let rows = wsldesktop_native::wsl::parse_wsl_list(&list);
        assert_eq!(rows.len(), 10_000);
    });
}

#[test]
#[ignore]
fn parse_wslc_ndjson_5k() {
    let mut ndjson = String::new();
    for i in 0..5_000 {
        ndjson.push_str(&format!(
            "{{\"ID\":\"{:064x}\",\"Name\":\"/c{}\",\"State\":\"running\",\"Image\":\"nginx:latest\"}}\n",
            i, i
        ));
    }
    bench("parse_wslc_ndjson_5k", 20, || {
        let rows = wsldesktop_native::wslc::resources::parse_wslc_ndjson("s", "container", &ndjson);
        assert_eq!(rows.len(), 5_000);
    });
}

#[test]
#[ignore]
fn parse_vhdx_500x() {
    // Reuse a compact synthetic VHDX in memory.
    let mut data = vec![0u8; 512 * 1024];
    data[0..8].copy_from_slice(b"vhdxfile");
    let h1 = 64 * 1024;
    data[h1..h1 + 4].copy_from_slice(b"head");
    data[h1 + 8..h1 + 16].copy_from_slice(&1u64.to_le_bytes());
    let mut header = vec![0u8; 4096];
    header.copy_from_slice(&data[h1..h1 + 4096]);
    let checksum = wsldesktop_native::platform::virtual_disk::crc32c(&header);
    data[h1 + 4..h1 + 8].copy_from_slice(&checksum.to_le_bytes());
    let rt = 192 * 1024;
    data[rt..rt + 4].copy_from_slice(b"regi");
    data[rt + 8..rt + 12].copy_from_slice(&1u32.to_le_bytes());
    data[rt + 16..rt + 32].copy_from_slice(&[
        0x06, 0xA2, 0x7C, 0x8B, 0x90, 0x47, 0x9A, 0x4B, 0xB8, 0xFE, 0x57, 0x5F, 0x05, 0x0F, 0x88,
        0x6E,
    ]);
    data[rt + 32..rt + 40].copy_from_slice(&(256u64 * 1024).to_le_bytes());
    data[rt + 40..rt + 44].copy_from_slice(&(64u32 * 1024).to_le_bytes());
    let mt = 256 * 1024;
    data[mt..mt + 8].copy_from_slice(b"metadata");
    data[mt + 10..mt + 12].copy_from_slice(&1u16.to_le_bytes());
    data[mt + 32..mt + 48].copy_from_slice(&[
        0x24, 0x42, 0xA5, 0x2F, 0x1B, 0xCD, 0x76, 0x48, 0xB2, 0x11, 0x5D, 0xBE, 0xD8, 0x3B, 0xF4,
        0xB8,
    ]);
    data[mt + 48..mt + 52].copy_from_slice(&64u32.to_le_bytes());
    data[mt + 52..mt + 56].copy_from_slice(&8u32.to_le_bytes());
    data[mt + 64..mt + 72].copy_from_slice(&(1024u64 * 1024 * 1024).to_le_bytes());

    bench("parse_vhdx_500x", 1, || {
        for _ in 0..500 {
            let mut cursor = std::io::Cursor::new(&data);
            let info = wsldesktop_native::platform::virtual_disk::parse_vhdx(&mut cursor).unwrap();
            assert_eq!(info.capacity_bytes, Some(1024 * 1024 * 1024));
        }
    });
}

#[test]
#[ignore]
fn redact_10k_lines() {
    let mut input = String::new();
    for i in 0..10_000 {
        input.push_str(&format!(
            "line {i}: Authorization: Bearer tok_{i} password=pw{i} https://u:p@host/x\n"
        ));
    }
    bench("redact_10k_lines", 10, || {
        let out = redact_text(&input);
        assert!(
            out.len() <= 16 * 1024 + 64,
            "redacted output len {}",
            out.len()
        );
        assert!(out.contains("<REDACTED>"));
    });
}

#[test]
#[ignore]
fn patch_ini_1000x() {
    let src = "# comment\r\n[wsl2]\r\nmemory=8GB # note\r\nprocessors=4\r\n[experimental]\r\nautoMemoryReclaim=gradual\r\n";
    bench("patch_ini_1000x", 1, || {
        let mut cur = src.to_owned();
        for i in 0..1000 {
            cur = patch_ini(&cur, "wsl2", "memory", Some(&format!("{}GB", 4 + (i % 16))));
        }
        assert!(cur.contains("memory="));
    });
}

#[test]
#[ignore]
fn patch_yaml_1000x() {
    let src =
        "# header\nsession:\n  cpuCount: 4 # cores\n  memorySize: 4GB\ncredentialStore: file\n";
    let doc = WslcSettingsDocument::parse(src);
    bench("patch_yaml_1000x", 1, || {
        let mut cur = doc.clone();
        for i in 0..1000 {
            let mut changes = BTreeMap::new();
            changes.insert(
                "session.cpuCount".to_owned(),
                Some((1 + (i % 16)).to_string()),
            );
            let next = cur.with_changes(&changes);
            cur = WslcSettingsDocument::parse(&next);
        }
        assert_eq!(
            cur.values.get("session.cpuCount").map(String::as_str),
            Some("8")
        );
    });
}

#[test]
#[ignore]
fn telemetry_sample_100x() {
    let sampler = TelemetrySampler::new();
    let req = TelemetryRequest {
        drives: vec!["C:\\".to_owned()],
        wsl_paths: Vec::new(),
        wslc_paths: Vec::new(),
    };
    bench("telemetry_sample_100x", 1, || {
        for _ in 0..100 {
            let snap = sampler.sample(&req);
            assert!(snap.memory_total_bytes > 0);
        }
    });
}

#[test]
#[ignore]
fn command_runner_quick_20x() {
    let ring = CommandLogRing::new();
    bench("command_runner_quick_20x", 1, || {
        for _ in 0..20 {
            let out = wsldesktop_native::platform::run_hidden_command(
                &ring,
                "cmd",
                "cmd.exe",
                &["/C".to_owned(), "echo ok".to_owned()],
                None,
                None,
                Duration::from_secs(10),
                None,
                None,
            )
            .unwrap();
            assert_eq!(out.exit_code, 0);
        }
    });
}

#[test]
#[ignore]
fn command_runner_large_5k() {
    let ring = CommandLogRing::new();
    // Emit 5000 lines via a single cmd loop using a temporary script.
    let script = std::env::temp_dir().join(format!("wsldesktop-bench-{}.cmd", std::process::id()));
    let body = "@echo off\r\nfor /L %%i in (1,1,5000) do @echo line %%i of benchmark output with some padding text\r\n";
    std::fs::write(&script, body).unwrap();
    bench("command_runner_large_5k", 3, || {
        let out = wsldesktop_native::platform::run_hidden_command(
            &ring,
            "cmd",
            "cmd.exe",
            &["/C".to_owned(), script.display().to_string()],
            None,
            None,
            Duration::from_secs(30),
            None,
            None,
        )
        .unwrap();
        assert_eq!(out.exit_code, 0);
        assert!(out.stdout.lines().count() >= 5000);
    });
    let _ = std::fs::remove_file(&script);
}

#[test]
#[ignore]
fn wsl_discover_mock_25ms() {
    let dir = std::env::temp_dir();
    let runner = |args: &[String]| -> Result<(i32, String, String), String> {
        std::thread::sleep(Duration::from_millis(25));
        if args.iter().any(|a| a == "--list") {
            Ok((
                0,
                "  NAME      STATE    VERSION\n* Debian    Running  2\n".to_owned(),
                String::new(),
            ))
        } else if args.iter().any(|a| a == "--version") {
            Ok((
                0,
                "WSL version: 3.0.5.0\nKernel version: 6.18\n".to_owned(),
                String::new(),
            ))
        } else {
            Ok((
                0,
                "Default Version: 2\nDefault Distribution: Debian\n".to_owned(),
                String::new(),
            ))
        }
    };
    let mut last = 0.0;
    for _ in 0..5 {
        let start = Instant::now();
        let snap = discover_with_runner(Path::new(&dir), &[], runner);
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(snap.status, "ready");
        assert_eq!(snap.default_distro.as_deref(), Some("Debian"));
        last = ms;
    }
    println!(
        "BENCH wsl_discover_mock_25ms: parallel_total={last:.2}ms (single command = 25ms, budget = 45ms)"
    );
    assert!(
        last <= 45.0,
        "parallel WSL discovery took {last:.2}ms > 45ms budget"
    );
}

#[test]
#[ignore]
fn wslc_resources_mock_25ms() {
    let runner = |args: &[String]| -> Result<(i32, String, String), String> {
        std::thread::sleep(Duration::from_millis(25));
        if args.iter().any(|a| a == "list") && !args.iter().any(|a| a == "volume" || a == "network")
        {
            Ok((
                0,
                "{\"ID\":\"abc\",\"Name\":\"/c1\",\"State\":\"running\",\"Image\":\"nginx\"}\n"
                    .to_owned(),
                String::new(),
            ))
        } else if args.iter().any(|a| a == "images") {
            Ok((
                0,
                "{\"ID\":\"img1\",\"Repository\":\"nginx\",\"Tag\":\"latest\"}\n".to_owned(),
                String::new(),
            ))
        } else if args.iter().any(|a| a == "volume") {
            Ok((
                0,
                "{\"Name\":\"vol1\",\"Driver\":\"guest\"}\n".to_owned(),
                String::new(),
            ))
        } else {
            Ok((
                0,
                "{\"Name\":\"net1\",\"Driver\":\"bridge\"}\n".to_owned(),
                String::new(),
            ))
        }
    };
    let mut last = 0.0;
    for _ in 0..5 {
        let start = Instant::now();
        let list = list_resources_with_runner("sess", runner).unwrap();
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(list.len(), 4);
        last = ms;
    }
    println!(
        "BENCH wslc_resources_mock_25ms: parallel_total={last:.2}ms (single command = 25ms, budget = 45ms)"
    );
    assert!(
        last <= 45.0,
        "parallel WSLC listing took {last:.2}ms > 45ms budget"
    );
}

#[test]
#[ignore]
fn task_notification_coalescing_1000x() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use wsldesktop_native::api::TaskProgress;
    use wsldesktop_native::runtime::tasks::{ResourceLock, TaskEngine};

    let engine = Arc::new(TaskEngine::new());
    let count = Arc::new(AtomicUsize::new(0));
    let count_cb = count.clone();
    engine.set_on_change(Arc::new(move || {
        count_cb.fetch_add(1, Ordering::SeqCst);
    }));
    let (id, _tok) = engine
        .create_task(
            "wsl_export",
            "Debian",
            &[ResourceLock::WslGlobalShared],
            false,
            None,
        )
        .unwrap();
    // Initial create emits once; reset counter.
    count.store(0, Ordering::SeqCst);
    for i in 0..1000 {
        engine.update_progress(
            id,
            TaskProgress {
                kind: "bytes".to_owned(),
                completed: None,
                total: None,
                transferred_bytes: Some(i * 1024),
                total_bytes: Some(1024 * 1024),
                layers: Vec::new(),
            },
        );
    }
    let emitted = count.load(Ordering::SeqCst);
    println!("BENCH task_notify_1000x: emitted={emitted} (budget <= 10/s coalesced)");
    assert!(
        emitted <= 10,
        "1000 rapid updates emitted {emitted} notifications; expected <= 10"
    );
}

#[test]
#[ignore]
fn action_validation_wslc_1000x() {
    let req = WslcActionRequest {
        kind: "run".to_owned(),
        session: Some("s".to_owned()),
        run_options: Some(wsldesktop_native::api::RunContainerOptions {
            image: "nginx:latest".to_owned(),
            name: Some("web".to_owned()),
            interactive: false,
            restart_policy: "no".to_owned(),
            ports: vec![wsldesktop_native::api::PortMapping {
                host_ip: None,
                host_port: "8080".to_owned(),
                container_port: "80".to_owned(),
                protocol: "tcp".to_owned(),
            }],
            mounts: Vec::new(),
            env: vec![wsldesktop_native::api::KeyValueEntry {
                key: "A".to_owned(),
                value: "1".to_owned(),
            }],
            labels: Vec::new(),
            entrypoint: None,
            workdir: None,
            user: None,
            network: None,
            cpus: None,
            memory_mib: None,
            remove_on_exit: false,
            command: Vec::new(),
        }),
        ..Default::default()
    };
    bench("wslc_run_validation_1000x", 1, || {
        for _ in 0..1000 {
            wsldesktop_native::wslc::actions::prepare_wslc_action(&req).unwrap();
        }
    });
    let _ = CommandOrigin::UserOperation;
}
