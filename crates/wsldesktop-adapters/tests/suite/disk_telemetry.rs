use crate::support::{TestDir, create_reparse_junction, create_sparse_file};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};
use windows::{
    Win32::{
        Foundation::FILETIME,
        Storage::FileSystem::{
            DDD_EXACT_MATCH_ON_REMOVE, DDD_NO_BROADCAST_SYSTEM, DDD_RAW_TARGET_PATH,
            DDD_REMOVE_DEFINITION, DefineDosDeviceW, GetLogicalDrives,
        },
        System::Threading::{GetCurrentProcess, GetProcessTimes},
    },
    core::PCWSTR,
};
use wsldesktop_adapters::{
    host::NativeHostIntegration,
    telemetry::{NativeHostTelemetryPort, query_process},
    wsl::NativeDiskMetadata,
};
use wsldesktop_core::{
    error::ErrorKind,
    ports::{DiskMetadataPort, HostIntegration, HostTelemetryPort},
    telemetry::{StorageEngine, StoragePath, TelemetryRequest},
    test_support::FakeCommandRunner,
};

fn process_times() -> (u64, u64, u64) {
    let (mut c, mut e, mut k, mut u) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    unsafe { GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u) }.unwrap();
    let ticks = |v: FILETIME| (u64::from(v.dwHighDateTime) << 32) | u64::from(v.dwLowDateTime);
    (ticks(c), ticks(k), ticks(u))
}

fn assert_invalid_disk_path(path: &Path) {
    let obs = NativeDiskMetadata.inspect(path);
    assert!(obs.path_exists.is_none());
    assert!(matches!(
        obs.error.unwrap().kind(),
        ErrorKind::InvalidPath { .. }
    ));
}

#[test]
fn a_disk_open_for_writing_is_discovered_readonly_without_changing_its_bytes() {
    let bytes = include_bytes!("../../../wsldesktop-core/fixtures/vhdx/fixed.vhd");
    let dir = TestDir::new("disk");
    let path = dir.join("shared.vhd");
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    file.write_all(bytes).unwrap();
    file.sync_all().unwrap();
    let obs = NativeDiskMetadata.inspect(&path);
    let after = fs::read(&path).unwrap();
    drop(file);
    assert!(obs.error.is_none() && obs.is_fixed);
    assert_eq!(obs.capacity_bytes, Some(1_073_741_824));
    assert_eq!(after, bytes);
}

#[test]
fn ntfs_sparse_disk_uses_allocated_size_instead_of_logical_eof() {
    let dir = TestDir::new("disk");
    let path = dir.join("sparse.vhdx");
    let file = create_sparse_file(&path, 64 * 1024 * 1024);
    let obs = NativeDiskMetadata.inspect(&path);
    drop(file);
    assert!(obs.is_sparse && obs.capacity_bytes.is_none() && obs.error.is_some());
    assert_eq!(obs.logical_bytes, Some(67_108_864));
    assert!(obs.allocated_bytes.unwrap() < 67_108_864);
}

#[test]
fn guest_paths_are_rejected_before_any_filesystem_access() {
    for path in [
        r"\\wsl.localhost\Stopped\ext4.vhdx",
        r"\\WSL$\Stopped\ext4.vhdx",
        r"\\?\UNC\wsl.localhost\Stopped\ext4.vhdx",
    ] {
        assert_invalid_disk_path(Path::new(path));
    }
}

#[test]
fn reparse_directories_are_rejected_before_following_the_target() {
    let dir = TestDir::new("alias");
    let link = dir.join("link");
    let target: Vec<_> = r"\??\UNC\wsl.localhost\Stopped".encode_utf16().collect();
    create_reparse_junction(&link, &target, &[]);
    assert_invalid_disk_path(&link.join("ext4.vhdx"));
    fs::remove_dir(&link).unwrap();
}

#[test]
fn dos_drive_aliases_are_rejected_without_accessing_the_guest_target() {
    let used = unsafe { GetLogicalDrives() };
    let letter = (0u8..26)
        .rev()
        .find(|ix| used & (1u32 << ix) == 0)
        .expect("unused test drive letter");
    let ch = char::from(b'A' + letter);
    let drive: Vec<_> = format!("{ch}:").encode_utf16().chain([0]).collect();
    let target: Vec<_> = r"\??\UNC\wsl.localhost\Stopped"
        .encode_utf16()
        .chain([0])
        .collect();
    let base = DDD_RAW_TARGET_PATH | DDD_NO_BROADCAST_SYSTEM;
    unsafe { DefineDosDeviceW(base, PCWSTR(drive.as_ptr()), PCWSTR(target.as_ptr())) }.unwrap();
    let obs = NativeDiskMetadata.inspect(Path::new(&format!("{ch}:\\ext4.vhdx")));
    unsafe {
        DefineDosDeviceW(
            base | DDD_REMOVE_DEFINITION | DDD_EXACT_MATCH_ON_REMOVE,
            PCWSTR(drive.as_ptr()),
            PCWSTR(target.as_ptr()),
        )
    }
    .unwrap();
    assert!(obs.path_exists.is_none());
    assert!(matches!(
        obs.error.unwrap().kind(),
        ErrorKind::InvalidPath { .. }
    ));
}

#[test]
fn native_process_query_reads_private_working_set_and_cpu_times_without_elevation() {
    let before = process_times();
    let sample = query_process(std::process::id()).unwrap().unwrap();
    let after = process_times();
    assert_eq!(sample.pid(), std::process::id());
    assert!(!sample.name().is_empty());
    assert!(sample.private_working_set_bytes() > 0);
    assert!(sample.private_working_set_bytes() <= sample.working_set_bytes());
    assert_eq!(sample.created_100ns(), before.0);
    assert!((before.1..=after.1).contains(&sample.kernel_time_100ns()));
    assert!((before.2..=after.2).contains(&sample.user_time_100ns()));
}

#[test]
fn native_host_sample_provides_memory_and_raw_cpu_without_waiting_for_a_second_sample() {
    let sample = NativeHostTelemetryPort.sample().unwrap();
    assert!(sample.memory_total_bytes > 0);
    assert!(sample.memory_available_bytes <= sample.memory_total_bytes);
    assert_eq!(sample.host_cpu_percent, None);
    assert!(sample.cpu_sample.is_some());
}

#[test]
fn native_volume_space_deduplicates_paths_on_the_same_drive_without_creating_directories() {
    let root = std::env::temp_dir();
    let missing = root.join(format!(
        "wsldesktop-telemetry-missing-{}",
        std::process::id()
    ));
    assert!(!missing.exists());
    let req = TelemetryRequest::default().with_disk_roots([root, missing.clone()]);
    let sample = NativeHostTelemetryPort.sample_for(&req).unwrap();
    assert_eq!(sample.disks.len(), 1);
    assert!(sample.disks[0].total_bytes > 0);
    assert!(sample.disks[0].free_bytes <= sample.disks[0].total_bytes);
    assert!(!missing.exists());
}

#[test]
fn offline_disk_telemetry_reads_physical_sparse_size_without_opening_a_distro() {
    let dir = TestDir::new("telemetry");
    let path = dir.join("disk.vhdx");
    let file = create_sparse_file(&path, 64 * 1024 * 1024);
    let req = TelemetryRequest::default()
        .with_storage_paths([StoragePath::new(StorageEngine::Wsl, path)]);
    let sample = NativeHostTelemetryPort.sample_for(&req).unwrap();
    drop(file);
    assert!(sample.wsl_storage_bytes.unwrap() < 67_108_864);
    assert_eq!(sample.wslc_storage_bytes, None);
}

#[test]
fn offline_session_storage_counts_only_known_vhdx_files_and_deduplicates_overlapping_requests() {
    let dir = TestDir::new("telemetry");
    for name in ["storage.vhdx", "swap.vhdx", "volumes/data.vhdx"] {
        dir.write(name, [1; 4096]);
    }
    dir.write("unrelated.vhdx", [1; 8192]);
    dir.write("volumes/metadata.json", [1; 8192]);
    let wslc_bytes = |paths: Vec<PathBuf>| {
        let req = TelemetryRequest::default().with_storage_paths(
            paths
                .into_iter()
                .map(|p| StoragePath::new(StorageEngine::Wslc, p)),
        );
        NativeHostTelemetryPort
            .sample_for(&req)
            .unwrap()
            .wslc_storage_bytes
    };
    let expected = wslc_bytes(vec![
        dir.join("storage.vhdx"),
        dir.join("swap.vhdx"),
        dir.join("volumes/data.vhdx"),
    ]);
    assert_eq!(
        wslc_bytes(vec![
            dir.path().to_owned(),
            dir.join("storage.vhdx"),
            dir.path().to_owned()
        ]),
        expected
    );
}

#[test]
fn native_overview_status_lists_crash_names_without_reading_contents_or_starting_commands() {
    let dir = TestDir::new("telemetry");
    dir.write("crash-100.log", b"sanitized crash");
    dir.write("crash-200.log", b"sanitized crash");
    dir.write("app-100.log", b"routine log");
    fs::create_dir(dir.join("crash-directory.log")).unwrap();
    let runner = Arc::new(FakeCommandRunner::default());
    let host = NativeHostIntegration::new(runner.clone());
    assert_eq!(
        host.overview_status(dir.path()).unwrap().crash_logs(),
        ["crash-200.log", "crash-100.log"]
    );
    assert!(runner.calls().is_empty());
    let missing = dir.join("missing");
    assert!(
        host.overview_status(&missing)
            .unwrap()
            .crash_logs()
            .is_empty()
    );
    assert!(!missing.exists());
}

#[test]
fn rejected_guest_disk_paths_do_not_discard_the_native_memory_and_cpu_snapshot() {
    let req = TelemetryRequest::default()
        .with_disk_roots([PathBuf::from(r"\\wsl.localhost\stopped")])
        .with_storage_paths([StoragePath::new(
            StorageEngine::Wsl,
            PathBuf::from(r"\\wsl.localhost\stopped\ext4.vhdx"),
        )]);
    let snap = NativeHostTelemetryPort.sample_for(&req).unwrap();
    assert!(snap.memory_total_bytes > 0 && snap.cpu_sample.is_some());
    assert!(snap.disks.is_empty() && snap.wsl_storage_bytes.is_none());
    assert_eq!(snap.warnings.len(), 2);
}
