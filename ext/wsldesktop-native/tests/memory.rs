//! Retained-heap benchmarks for long-lived backend data structures.
//!
//! Run with:
//! `cargo test --release --manifest-path ext/wsldesktop-native/Cargo.toml --test memory -- --ignored --nocapture --test-threads=1`

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Arc;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::Instant;

use wsldesktop_native::runtime::command::{CommandLogRing, CommandOrigin};
use wsldesktop_native::runtime::tasks::TaskEngine;

struct CountingAlloc;

static LIVE: AtomicIsize = AtomicIsize::new(0);

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            LIVE.fetch_add(layout.size() as isize, Ordering::Relaxed);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        LIVE.fetch_sub(layout.size() as isize, Ordering::Relaxed);
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() {
            LIVE.fetch_add(layout.size() as isize, Ordering::Relaxed);
        }
        ptr
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let next = unsafe { System.realloc(ptr, layout, new_size) };
        if !next.is_null() {
            LIVE.fetch_add(
                new_size as isize - layout.size() as isize,
                Ordering::Relaxed,
            );
        }
        next
    }
}

#[global_allocator]
static ALLOC: CountingAlloc = CountingAlloc;

fn live() -> isize {
    LIVE.load(Ordering::Relaxed)
}

fn mib(bytes: isize) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

fn large_output(seed: usize) -> String {
    let mut out = String::with_capacity(16 * 1024);
    let mut i = 0usize;
    while out.len() < 16 * 1024 {
        out.push_str(&format!(
            "2026-12-30T10:{:02}:{:02}.{:03}Z INFO worker={:02} task={seed} event=healthcheck status=ok latency_ms=1.42\n",
            i % 60,
            (i * 7) % 60,
            i % 1000,
            i % 16
        ));
        i += 1;
    }
    while !out.is_char_boundary(16 * 1024) {
        out.pop();
    }
    out.truncate(16 * 1024);
    out
}

fn record_large(ring: &CommandLogRing, seed: usize) {
    let stdout = large_output(seed);
    let stderr = large_output(seed + 1);
    ring.record(
        "wsl",
        CommandOrigin::UserOperation,
        seed % 10 == 0,
        "wsl.exe",
        &[
            "--distribution".to_owned(),
            format!("Distro-{seed}"),
            "--exec".to_owned(),
            "/bin/true".to_owned(),
        ],
        Some(if seed % 10 == 0 { 1 } else { 0 }),
        12,
        &stdout,
        &stderr,
        0,
        None,
        1_700_000_000_000 + seed as u64,
    );
}

fn wslc_ndjson(count: usize) -> String {
    let mut out = String::with_capacity(count * 240);
    for i in 0..count {
        out.push_str(&format!(
            "{{\"ID\":\"{:064x}\",\"Name\":\"/container-{i}\",\"State\":\"running\",\"Image\":\"registry.example.com/team/app:1.4.2\",\"Ports\":\"0.0.0.0:8080->80/tcp\",\"Driver\":\"guest\",\"Subnet\":\"10.0.{}.0/24\",\"CreatedAt\":\"2026-12-30T10:00:00Z\",\"SizeBytes\":{}}}\n",
            i,
            i % 250,
            i * 4096
        ));
    }
    out
}

#[test]
#[ignore]
fn retained_heap_benchmarks() {
    // 1. Command log ring: 500 entries at the 16 KiB per-stream cap.
    {
        let base = live();
        let ring = CommandLogRing::new();
        let start = Instant::now();
        for seed in 0..500 {
            record_large(&ring, seed);
        }
        let record_ms = start.elapsed().as_secs_f64() * 1000.0;
        let retained = live() - base;
        let snap_start = Instant::now();
        let mut snapshots = 0usize;
        for _ in 0..20 {
            let snap = ring.snapshot();
            snapshots += snap.len();
        }
        let snapshot_ms = snap_start.elapsed().as_secs_f64() * 1000.0 / 20.0;
        let snap = ring.snapshot();
        let wire = serde_json::to_vec(&snap).map(|v| v.len()).unwrap_or(0);
        let json_start = Instant::now();
        for _ in 0..20 {
            let _ = serde_json::to_vec(&snap).expect("summary JSON");
        }
        let json_ms = json_start.elapsed().as_secs_f64() * 1000.0 / 20.0;
        let first_id = snap.first().map(|s| s.id).unwrap_or(0);
        let output_start = Instant::now();
        for _ in 0..20 {
            let out = ring.output(first_id).expect("captured output");
            assert_eq!(out.stdout.len(), 16 * 1024);
            assert_eq!(out.stderr.len(), 16 * 1024);
        }
        let output_ms = output_start.elapsed().as_secs_f64() * 1000.0 / 20.0;
        drop(snap);
        println!(
            "MEM command_log_500x32k: retained={} bytes ({:.2} MiB) record500={record_ms:.2}ms snapshot_avg={snapshot_ms:.2}ms json_wire={} bytes ({:.2} MiB) json_avg={json_ms:.2}ms output_avg={output_ms:.2}ms snapshots={snapshots}",
            retained,
            mib(retained),
            wire,
            mib(wire as isize)
        );

        // Model of the previous per-notification path: clone + serialize all full entries.
        let full = ring.full_snapshot();
        assert_eq!(full.len(), 500);
        let full_clone_start = Instant::now();
        let mut cloned = 0usize;
        for _ in 0..20 {
            let copy = full.clone();
            cloned += copy.len();
        }
        let full_clone_ms = full_clone_start.elapsed().as_secs_f64() * 1000.0 / 20.0;
        let full_json_start = Instant::now();
        let mut full_wire = 0usize;
        for _ in 0..5 {
            full_wire = serde_json::to_vec(&full).map(|v| v.len()).unwrap_or(0);
        }
        let full_json_ms = full_json_start.elapsed().as_secs_f64() * 1000.0 / 5.0;
        println!(
            "MEM command_log_baseline_model: full_clone_avg={full_clone_ms:.2}ms full_json_wire={} bytes ({:.2} MiB) full_json_avg={full_json_ms:.2}ms cloned={cloned}",
            full_wire,
            mib(full_wire as isize)
        );
        drop(full);
        drop(ring);
        println!("MEM command_log_after_drop: delta={} bytes", live() - base);
    }

    // 2. WSLC resource listing: 5,000 rows retained in the TSX mirror.
    {
        let base = live();
        let ndjson = wslc_ndjson(5_000);
        let start = Instant::now();
        let rows = wsldesktop_native::wslc::resources::parse_wslc_ndjson(
            "wslc-cli-user",
            "container",
            &ndjson,
        );
        let parse_ms = start.elapsed().as_secs_f64() * 1000.0;
        let retained = live() - base;
        let wire = serde_json::to_vec(&rows).map(|v| v.len()).unwrap_or(0);
        println!(
            "MEM wslc_resources_5000: retained={} bytes ({:.2} MiB) parse={parse_ms:.2}ms json_wire={} bytes ({:.2} MiB) rows={}",
            retained,
            mib(retained),
            wire,
            mib(wire as isize),
            rows.len()
        );
        drop(rows);
        drop(ndjson);
        println!(
            "MEM wslc_resources_after_drop: delta={} bytes",
            live() - base
        );
    }

    // 3. Task logs: 50 completed tasks at the 2,000-line cap.
    {
        let base = live();
        let engine = Arc::new(TaskEngine::new());
        let start = Instant::now();
        for task in 0..50 {
            let (id, _token) = engine
                .create_task("wsl_export", &format!("Distro-{task}"), &[], false, None)
                .expect("task created");
            for line in 0..2000 {
                engine.append_log(
                    id,
                    format!("line {line}: wsl.exe --distribution Distro-{task} --exec /bin/true [exit 0 · 12ms]"),
                );
            }
            engine
                .finish_task(id, "succeeded", Some("ok".to_owned()), None)
                .expect("task finished");
        }
        let append_ms = start.elapsed().as_secs_f64() * 1000.0;
        let retained = live() - base;
        println!(
            "MEM task_logs_50x2000: retained={} bytes ({:.2} MiB) build={append_ms:.2}ms",
            retained,
            mib(retained)
        );
        drop(engine);
        println!("MEM task_logs_after_drop: delta={} bytes", live() - base);
    }
}
