use std::path::Path;

use wsldesktop_core::{
    migration::WslVersion,
    ports::{DistroState, WslDistro},
    resource_lock::{ResourceLock, ResourceLockManager},
    task::TaskKind,
    wsl_lifecycle::{
        DistroCommand, ExportFormat, WslConfirmation, authorize_command, clone_metadata_flags,
        command_available, default_export_format, validate_clone_destination, validate_distro_name,
        validate_export_destination,
    },
};

use super::common::{caps, distro, lock};

#[test]
fn managed_and_orphaned_distros_do_not_expose_unsafe_lifecycle_actions() {
    let mut d = WslDistro::new("docker-desktop", WslVersion::Wsl2);
    d.is_managed = true;
    for cmd in [
        DistroCommand::Unregister,
        DistroCommand::Clone,
        DistroCommand::Compact,
    ] {
        assert!(!command_available(&d, cmd));
    }
    d.is_managed = false;
    d.is_orphaned = true;
    assert!(command_available(&d, DistroCommand::Unregister));
    assert!(!command_available(&d, DistroCommand::Start));
}

#[test]
fn export_defaults_and_clone_flags_preserve_only_supported_metadata() {
    let c = caps("0.58.0");
    assert_eq!(
        default_export_format(WslVersion::Wsl2, c),
        ExportFormat::Vhd
    );
    assert_eq!(
        default_export_format(WslVersion::Wsl1, c),
        ExportFormat::Tar
    );
    assert_eq!(clone_metadata_flags(0xffff), 7);
    let mut d = WslDistro::new("Debian", WslVersion::Wsl2);
    d.state = DistroState::Exporting;
    assert!(!command_available(&d, DistroCommand::Stop));
}

#[test]
fn clone_destinations_cannot_overlap_existing_installations() {
    let registered = [distro(
        "Debian",
        WslVersion::Wsl2,
        None,
        Some(r"D:\WSL\Debian"),
    )];
    for (name, path) in [
        ("Copy", r"d:\wsl\debian"),
        ("Copy", r"D:\WSL"),
        ("Copy", r"\\?\D:\WSL\Debian\child"),
        ("Copy", r"D:\WSL\\Debian\child"),
        ("Copy", r"D:\WSL\Debian.\child"),
        ("debian", r"E:\Copy"),
    ] {
        assert!(validate_clone_destination(name, Path::new(path), &registered).is_err());
    }
}

#[test]
fn distro_locks_use_the_same_case_insensitive_identity_as_wsl() {
    let locks = ResourceLockManager::new();
    let _guard = lock(
        &locks,
        1,
        TaskKind::WslExport,
        [ResourceLock::WslDistroExclusive("Debian".into())],
    )
    .unwrap();
    assert!(
        locks
            .check([ResourceLock::WslDistroExclusive("debian".into())])
            .is_err()
    );
}

#[test]
fn destructive_and_interrupting_actions_require_the_current_distro_confirmation() {
    let mut d = WslDistro::new("Debian", WslVersion::Wsl2);
    for (state, cmd, confirm, ok) in [
        (
            DistroState::Running,
            DistroCommand::Stop,
            WslConfirmation::default(),
            false,
        ),
        (
            DistroState::Running,
            DistroCommand::Stop,
            WslConfirmation::default().with_interruption(),
            true,
        ),
        (
            DistroState::Running,
            DistroCommand::Unregister,
            WslConfirmation::default().with_typed_name("debian"),
            false,
        ),
        (
            DistroState::Running,
            DistroCommand::Unregister,
            WslConfirmation::default().with_typed_name("Debian"),
            true,
        ),
        (
            DistroState::Stopped,
            DistroCommand::Stop,
            WslConfirmation::default().with_interruption(),
            false,
        ),
        (
            DistroState::Stopped,
            DistroCommand::OpenGuestFiles,
            WslConfirmation::default(),
            false,
        ),
        (
            DistroState::Stopped,
            DistroCommand::OpenGuestFiles,
            WslConfirmation::default().with_wakeup(),
            true,
        ),
    ] {
        d.state = state;
        assert_eq!(authorize_command(&d, cmd, &confirm).is_ok(), ok);
    }
}

#[test]
fn export_cannot_replace_a_registered_distro_disk_or_write_into_its_installation() {
    let registered = [distro(
        "Ubuntu",
        WslVersion::Wsl2,
        None,
        Some(r"D:\WSL\Ubuntu"),
    )];
    for (path, ok) in [
        (r"d:\wsl\ubuntu\ext4.vhdx", false),
        (r"\\?\D:\WSL\Ubuntu\backup.tar", false),
        (r"D:\WSL\\Ubuntu\backup.tar.gz", false),
        (r"E:\Backups\Ubuntu.vhdx", true),
    ] {
        assert_eq!(
            validate_export_destination(Path::new(path), &registered).is_ok(),
            ok
        );
    }
}

#[test]
fn new_distro_names_follow_the_ascii_and_length_policy() {
    for name in [
        "",
        ".",
        "..",
        "Ubuntu Linux",
        "发行版",
        "Debian:",
        "Ubuntu/",
    ] {
        assert!(validate_distro_name(name).is_err(), "{name}");
    }
    assert!(validate_distro_name(&"a".repeat(65)).is_err());
    assert!(
        validate_distro_name(&"a".repeat(64)).is_ok()
            && validate_distro_name("Ubuntu-24.04_2").is_ok()
    );
}
