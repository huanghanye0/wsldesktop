//! WSL domain: discovery, registry metadata, online catalog, migrations, actions, and keepalive.

mod actions;
mod catalog;
mod discovery;
mod keepalive;
mod migrations;
mod registry;
mod transfer;

pub use actions::{estimate_move_space, execute_wsl_action, prepare_wsl_action};
pub use catalog::{
    fetch_online_catalog, parse_online_catalog_json, validate_allowlisted_https_url,
};
pub use discovery::{
    ParsedWslRow, discover, discover_with_runner, parse_loose_semver, parse_wsl_list,
    parse_wsl_status, parse_wsl_version,
};
pub use keepalive::KeepaliveManager;
pub use migrations::list_migrations;
pub use registry::{LxssRegistryEntry, read_lxss_registry};

const MANAGED_EXACT: &[&str] = &[
    "docker-desktop",
    "docker-desktop-data",
    "rancher-desktop",
    "rancher-desktop-data",
];

/// Returns true if a distribution name is managed by Docker/Rancher/Podman.
pub fn is_managed_distro(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    MANAGED_EXACT.contains(&lower.as_str()) || lower.starts_with("podman-machine-")
}

/// Validates a distribution name (1..=64 ASCII alphanumeric/`._-`, not `.` or `..`).
pub fn validate_distro_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 64 || name == "." || name == ".." {
        return Err("ERR_INVALID_ARGUMENT: invalid distribution name".to_owned());
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(
            "ERR_INVALID_ARGUMENT: distribution name contains invalid characters".to_owned(),
        );
    }
    Ok(())
}
