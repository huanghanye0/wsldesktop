use std::{fs, path::Path};

use wsldesktop_core::{
    error::ErrorKind,
    migration::WslVersion,
    ports::{WslAction, WslDistro},
    wsl_install::{
        GIB, ImportFormat, InstallOptions, SpacePreflight, import_action,
        import_action_with_options, suggest_name, validate_in_place_destination,
    },
    wsl_lifecycle::command_spec,
};

use crate::support::TestDir;

use super::common::caps;

#[test]
fn modern_wsl_packages_preserve_installation_metadata_and_older_hosts_import_archives() {
    let (loc, arc) = (
        Path::new(r"D:\WSL\Ubuntu"),
        Path::new(r"E:\Packages\ubuntu.wsl"),
    );
    assert_eq!(
        import_action("Ubuntu", loc, arc, WslVersion::Wsl2, caps("2.4.4")).unwrap(),
        WslAction::InstallPackage {
            name: "Ubuntu".into(),
            location: loc.into(),
            archive: arc.into(),
            version: WslVersion::Wsl2,
            vhd_size_bytes: None,
        }
    );
    assert_eq!(
        import_action("Ubuntu", loc, arc, WslVersion::Wsl2, caps("2.4.3")).unwrap(),
        WslAction::Import {
            name: "Ubuntu".into(),
            location: loc.into(),
            archive: arc.into(),
            version: WslVersion::Wsl2,
        }
    );
}

#[test]
fn archives_bypass_oobe_and_vhdx_requires_wsl2_and_vhd_capability() {
    let (loc, latest) = (Path::new(r"D:\WSL\Copy"), caps("3.0.5"));
    for file in ["backup.tar", "backup.tar.gz"] {
        assert!(matches!(
            import_action("Copy", loc, Path::new(file), WslVersion::Wsl1, latest).unwrap(),
            WslAction::Import {
                version: WslVersion::Wsl1,
                ..
            }
        ));
    }
    for (ver, cap) in [
        (WslVersion::Wsl1, latest),
        (WslVersion::Wsl2, caps("0.57.0")),
    ] {
        assert_eq!(
            import_action("Copy", loc, Path::new("disk.vhdx"), ver, cap)
                .unwrap_err()
                .kind(),
            &ErrorKind::UnsupportedCapability
        );
    }
    assert!(matches!(
        import_action(
            "Copy",
            loc,
            Path::new("disk.vhdx"),
            WslVersion::Wsl2,
            latest
        )
        .unwrap(),
        WslAction::Import { .. }
    ));
    assert!(
        import_action(
            "Copy",
            loc,
            Path::new("unexpected.zip"),
            WslVersion::Wsl2,
            latest
        )
        .is_err()
    );
}

#[test]
fn suggested_names_skip_registered_names_case_insensitively() {
    let registered = [
        WslDistro::new("ubuntu", WslVersion::Wsl2),
        WslDistro::new("Ubuntu-2", WslVersion::Wsl2),
    ];
    assert_eq!(suggest_name("Ubuntu", &registered), "Ubuntu-3");
    assert_eq!(suggest_name("../发行版", &[]), "Distro");
    let long = "a".repeat(64);
    let suggested = suggest_name(&long, &[WslDistro::new(long.clone(), WslVersion::Wsl2)]);
    assert!(suggested.len() == 64 && suggested.ends_with("-2") && suggested != long);
}

#[test]
fn space_preflight_enforces_the_installation_decision_boundaries() {
    let online = SpacePreflight::online();
    assert!(online.check(2 * GIB - 1).is_err());
    assert!(online.check(2 * GIB).unwrap() && !online.check(4 * GIB).unwrap());

    let archive = SpacePreflight::import(ImportFormat::TarGz, 3 * GIB, false);
    assert!(archive.check(GIB - 1).is_err() && archive.check(3 * GIB - 1).is_err());
    assert!(archive.check(3 * GIB).unwrap() && !archive.check(6 * GIB).unwrap());

    let disk = SpacePreflight::import(ImportFormat::Vhdx, 10 * GIB, false);
    assert!(disk.check(12 * GIB - 1).is_err() && !disk.check(12 * GIB).unwrap());
    assert!(
        !SpacePreflight::import(ImportFormat::Vhdx, 10 * GIB, true)
            .check(0)
            .unwrap()
    );
}

#[test]
fn install_options_select_vhd_size_only_for_supported_modern_packages() {
    let options = InstallOptions::default().with_vhd_size_gib(Some(128));
    let loc = Path::new(r"D:\WSL\Ubuntu");
    let action = import_action_with_options(
        "Ubuntu",
        loc,
        Path::new(r"E:\ubuntu.wsl"),
        WslVersion::Wsl2,
        caps("2.5.7"),
        options,
    )
    .unwrap();
    assert!(
        matches!(action, WslAction::InstallPackage { vhd_size_bytes: Some(b), .. } if b == 128 * GIB)
    );
    let cmd = command_spec(Path::new("wsl.exe"), &action).unwrap();
    assert_eq!(
        cmd.args()[cmd.args().len() - 2..],
        ["--vhd-size", "137438953472"]
    );
    for (archive, ver) in [(r"E:\ubuntu.wsl", "2.5.6"), (r"E:\backup.tar", "3.0.5")] {
        assert!(
            import_action_with_options(
                "Ubuntu",
                loc,
                Path::new(archive),
                WslVersion::Wsl2,
                caps(ver),
                options
            )
            .is_err()
        );
    }
}

#[test]
fn in_place_import_requires_an_exclusive_existing_disk_directory() {
    let dir = TestDir::new();
    let archive = dir.path().join("ext4.vhdx");
    fs::write(&archive, b"synthetic disk").unwrap();
    validate_in_place_destination("Ubuntu", &archive, &[]).unwrap();
    let action = import_action_with_options(
        "Ubuntu",
        dir.path(),
        &archive,
        WslVersion::Wsl2,
        caps("0.58.0"),
        InstallOptions::default().with_in_place(true),
    )
    .unwrap();
    assert!(matches!(action, WslAction::ImportInPlace { .. }));
    let sibling = dir.path().join("keep.txt");
    fs::write(&sibling, b"user file").unwrap();
    assert!(validate_in_place_destination("Ubuntu", &archive, &[]).is_err());
    assert_eq!(fs::read(&sibling).unwrap(), b"user file");
}
