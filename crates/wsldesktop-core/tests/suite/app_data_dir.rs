use std::path::Path;

use wsldesktop_core::app_data_dir::{AppDataDir, AppDataDirOptions, AppDataSource, ElevatedIpcDir};

use crate::support::TestDir;

#[test]
fn app_data_dir_resolution_precedence_portable_markers_and_validation() {
    let base = || AppDataDirOptions::new("app", "local");
    for (opts, expected_path, expected_source, portable) in [
        (
            base()
                .with_cli_path("cli")
                .with_env_path("env")
                .with_portable_flag(true)
                .with_data_dir_exists(true),
            "cli",
            AppDataSource::CommandLine,
            false,
        ),
        (
            base().with_env_path("env").with_portable_flag(true),
            "env",
            AppDataSource::Environment,
            false,
        ),
        (
            base().with_portable_flag(true),
            "app/data",
            AppDataSource::Portable,
            true,
        ),
        (
            base().with_data_dir_exists(true),
            "app/data",
            AppDataSource::Portable,
            true,
        ),
        (
            base(),
            "local/WSLDesktop",
            AppDataSource::LocalAppData,
            false,
        ),
    ] {
        let r = AppDataDir::resolve(&opts).unwrap();
        assert_eq!(
            (r.path(), r.source(), r.is_portable()),
            (Path::new(expected_path), expected_source, portable)
        );
    }
    assert_eq!(
        ElevatedIpcDir::new("local").unwrap().path(),
        Path::new("local").join("WSLDesktop/elevated-ipc")
    );
    assert!(AppDataDir::resolve(&base().with_cli_path("")).is_err());
    assert!(AppDataDir::resolve(&base().with_env_path("")).is_err());
    assert!(ElevatedIpcDir::new("").is_err());
}

#[test]
fn portable_directory_creation_failure_never_creates_standard_directory() {
    let dir = TestDir::new();
    let exe_dir = dir.path().join("blocked");
    std::fs::write(&exe_dir, b"file").unwrap();
    let local = dir.path().join("local");
    let resolved =
        AppDataDir::resolve(&AppDataDirOptions::new(exe_dir, &local).with_portable_flag(true))
            .unwrap();
    assert!(resolved.prepare().is_err() && resolved.is_portable() && !local.exists());
}
