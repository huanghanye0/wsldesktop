use wsldesktop_core::{
    app_data_dir::{AppDataDir, AppDataDirOptions},
    error::DomainResult,
    migration::{DistroMetadata, MigrationId, MigrationTransaction, WslVersion},
    persistence::JsonStore,
    ports::WslDistro,
    resource_lock::{ResourceLock, ResourceLockGuard, ResourceLockManager},
    task::{TaskId, TaskKind},
    wsl::WslCapabilities,
};

use crate::support::TestDir;

pub fn json_store(dir: &TestDir) -> JsonStore {
    JsonStore::new(
        AppDataDir::resolve(&AppDataDirOptions::new("app", "local").with_cli_path(dir.path()))
            .unwrap(),
    )
}

pub fn distro(
    name: &str,
    version: WslVersion,
    id: Option<&str>,
    base_path: Option<&str>,
) -> WslDistro {
    let mut distro = WslDistro::new(name, version);
    distro.registry_id = id.map(Into::into);
    distro.base_path = base_path.map(Into::into);
    distro
}

pub fn caps(version: &str) -> WslCapabilities {
    WslCapabilities::from_version(Some(version))
}

pub fn migration_tx(id: &str, source: &str, target: &str) -> MigrationTransaction {
    MigrationTransaction::new(
        MigrationId::new(id).unwrap(),
        "Ubuntu",
        source,
        target,
        DistroMetadata::new(WslVersion::Wsl2),
    )
}

pub fn utf16le_bom(text: &str) -> Vec<u8> {
    [0xff, 0xfe]
        .into_iter()
        .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
        .collect()
}

pub fn encode_text(text: &str, encoding: u8) -> Vec<u8> {
    match encoding {
        0 => text.as_bytes().to_vec(),
        1 => [b"\xef\xbb\xbf".as_slice(), text.as_bytes()].concat(),
        _ => utf16le_bom(text),
    }
}

pub fn lock(
    manager: &ResourceLockManager,
    id: u64,
    kind: TaskKind,
    locks: impl IntoIterator<Item = ResourceLock>,
) -> DomainResult<ResourceLockGuard> {
    manager.try_acquire(TaskId::new(id), kind, locks)
}

pub fn assert_absent(haystack: &str, needles: &[&str]) {
    for needle in needles {
        assert!(
            !haystack.contains(needle),
            "unexpectedly retained: {needle}"
        );
    }
}
