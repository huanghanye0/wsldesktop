use crate::{
    error::{DomainError, DomainResult, ErrorKind},
    migration::WslVersion,
    ports::{DistroState, RegistryDistro, WslDistro, WslEnvironment},
};
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct DiskObservation {
    pub path_exists: Option<bool>,
    pub allocated_bytes: Option<u64>,
    pub logical_bytes: Option<u64>,
    pub is_sparse: bool,
    pub capacity_bytes: Option<u64>,
    pub is_fixed: bool,
    pub error: Option<DomainError>,
}

impl RegistryDistro {
    pub fn wsl_version(&self) -> WslVersion {
        if self.flags & 0x8 != 0 {
            WslVersion::Wsl2
        } else {
            WslVersion::Wsl1
        }
    }
    pub fn disk_path(&self) -> DomainResult<PathBuf> {
        let name = self.vhd_file_name.as_deref().unwrap_or("ext4.vhdx");
        if name.is_empty() || name.contains(['/', '\\', ':']) || matches!(name, "." | "..") {
            return Err(DomainError::new(ErrorKind::InvalidPath {
                path: name.into(),
            }));
        }
        let base = self.base_path.to_string_lossy();
        if base.contains('\\') || base.contains(':') {
            Ok(PathBuf::from(format!(
                "{}\\{name}",
                base.trim_end_matches(['/', '\\'])
            )))
        } else {
            Ok(self.base_path.join(name))
        }
    }
}

pub fn merge_discovery(
    mut rows: Vec<WslDistro>,
    registry: &[RegistryDistro],
    disks: &BTreeMap<String, DiskObservation>,
) -> Vec<WslDistro> {
    for entry in registry {
        let ix = rows
            .iter()
            .position(|row| row.name.eq_ignore_ascii_case(&entry.name));
        let row = if let Some(ix) = ix {
            &mut rows[ix]
        } else {
            let mut row = WslDistro::new(&entry.name, entry.wsl_version());
            row.state = DistroState::Unknown;
            rows.push(row);
            rows.last_mut().expect("inserted distro")
        };
        row.version = entry.wsl_version();
        row.base_path = Some(entry.base_path.clone());
        row.registry_id = Some(entry.id.clone());
        row.default_uid = entry.default_uid;
        row.flags = entry.flags;
        row.flavor = entry.flavor.clone();
        row.os_version = entry.os_version.clone();
        row.is_default = entry.is_default;
        row.disk_path = (row.version == WslVersion::Wsl2)
            .then(|| entry.disk_path().ok())
            .flatten();
        let name = entry.name.to_ascii_lowercase();
        row.is_managed = name == "docker-desktop"
            || name == "docker-desktop-data"
            || name == "rancher-desktop"
            || name == "rancher-desktop-data"
            || name == "podman-machine-default"
            || name.starts_with("podman-machine-");
        if let Some(disk) = disks.get(&entry.id) {
            row.is_orphaned = disk.path_exists == Some(false)
                && !matches!(
                    row.state,
                    DistroState::Installing | DistroState::Uninstalling
                );
            row.allocated_bytes = disk.allocated_bytes;
            row.logical_bytes = disk.logical_bytes;
            row.capacity_bytes = disk.capacity_bytes;
            row.is_sparse = disk.is_sparse;
            row.is_fixed = disk.is_fixed;
            row.disk_error = disk.error.clone();
        }
    }
    rows.sort_by(|a, b| {
        (a.is_managed || a.is_orphaned)
            .cmp(&(b.is_managed || b.is_orphaned))
            .then_with(|| b.is_default.cmp(&a.is_default))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    rows
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WslCapabilities(Option<[u32; 4]>);

impl WslCapabilities {
    pub fn from_version(version: Option<&str>) -> Self {
        Self(version.and_then(version_numbers))
    }
    fn at_least(self, major: u32, minor: u32, patch: u32) -> bool {
        self.0
            .is_some_and(|version| version >= [major, minor, patch, 0])
    }
    pub fn has_vhd_export(self) -> bool {
        self.at_least(0, 58, 0)
    }
    pub fn has_install_location(self) -> bool {
        self.at_least(2, 4, 4)
    }
    pub fn has_install_from_file(self) -> bool {
        self.has_install_location()
    }
    pub fn has_install_vhd_size(self) -> bool {
        self.at_least(2, 5, 7)
    }
    pub fn has_native_move(self) -> bool {
        self.at_least(2, 7, 12)
    }
    pub fn has_native_compact(self) -> bool {
        self.at_least(2, 9, 8)
    }
    pub fn has_config_crlf(self) -> bool {
        self.at_least(2, 5, 1)
    }
    pub fn has_install_path_config(self) -> bool {
        self.at_least(2, 4, 0)
    }
    pub fn has_set_sparse(self) -> bool {
        self.at_least(2, 0, 0)
    }
    pub fn requires_sparse_allow_unsafe(self) -> bool {
        self.at_least(2, 5, 6) && !self.at_least(3, 0, 2)
    }
}

fn version_numbers(text: &str) -> Option<[u32; 4]> {
    let pieces = text.trim().split('.').collect::<Vec<_>>();
    if !(3..=4).contains(&pieces.len()) {
        return None;
    }
    let mut numbers = [0; 4];
    for (ix, piece) in pieces.iter().enumerate() {
        numbers[ix] = piece.parse().ok()?;
    }
    Some(numbers)
}

pub fn parse_version(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let (label, value) = line.split_once([':', '：'])?;
        if !label
            .trim_start_matches('\u{feff}')
            .trim()
            .to_ascii_lowercase()
            .starts_with("wsl")
        {
            return None;
        }
        let value = value.trim();
        version_numbers(value).map(|_| value.to_owned())
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WslStatus {
    default_version: Option<WslVersion>,
}
impl WslStatus {
    pub fn default_version(self) -> Option<WslVersion> {
        self.default_version
    }
}
pub fn parse_status(text: &str) -> WslStatus {
    let default_version = text.lines().find_map(|line| {
        let (label, value) = line.split_once([':', '：'])?;
        if !matches!(
            label.trim().to_ascii_lowercase().as_str(),
            "default version" | "默认版本" | "既定のバージョン" | "既定のバージョンは"
        ) {
            return None;
        }
        match value.trim() {
            "1" => Some(WslVersion::Wsl1),
            "2" => Some(WslVersion::Wsl2),
            _ => None,
        }
    });
    WslStatus { default_version }
}

pub fn classify_environment(exit_code: i32, text: &str, registry_count: usize) -> WslEnvironment {
    if exit_code == 0 {
        return WslEnvironment::Ready;
    }
    let lower = text.to_ascii_lowercase();
    if [
        "wsl_e_wsl_optional_component_required",
        "0x8007019e",
        "wsl_e_virtual_machine_platform_required",
        "regdb_e_classnotreg",
        "0x80040154",
    ]
    .iter()
    .any(|code| lower.contains(code))
    {
        return WslEnvironment::NotInstalled;
    }
    if registry_count == 0
        && [
            "has no installed distributions",
            "没有已安装的分发",
            "没有安装的分发",
            "インストールされたディストリビューションがありません",
            "wsl_e_default_distro_not_found",
        ]
        .iter()
        .any(|message| lower.contains(message))
        && !lower.contains("wsl/service/")
    {
        return WslEnvironment::Ready;
    }
    WslEnvironment::ServiceUnavailable
}

pub fn parse_list(text: &str) -> DomainResult<Vec<WslDistro>> {
    let mut lines = text
        .trim_start_matches('\u{feff}')
        .lines()
        .filter(|line| !line.trim().is_empty());
    if lines
        .next()
        .map(|line| line.split_whitespace().collect::<Vec<_>>())
        != Some(vec!["NAME", "STATE", "VERSION"])
    {
        return Err(DomainError::new(ErrorKind::WslServiceUnavailable));
    }
    lines
        .map(|line| {
            let line = line.trim();
            let is_default = line.starts_with('*');
            let line = if is_default {
                line[1..].trim_start()
            } else {
                line
            };
            let (rest, version) = line
                .rsplit_once(char::is_whitespace)
                .ok_or_else(invalid_listing)?;
            let (name, state) = rest
                .trim_end()
                .rsplit_once(char::is_whitespace)
                .ok_or_else(invalid_listing)?;
            let state = match state {
                "Running" => DistroState::Running,
                "Stopped" => DistroState::Stopped,
                "Installing" => DistroState::Installing,
                "Uninstalling" => DistroState::Uninstalling,
                "Converting" => DistroState::Converting,
                "Exporting" => DistroState::Exporting,
                "Compacting" => DistroState::Compacting,
                _ => return Err(invalid_listing()),
            };
            let version = match version {
                "1" => WslVersion::Wsl1,
                "2" => WslVersion::Wsl2,
                _ => return Err(invalid_listing()),
            };
            if name.trim().is_empty() {
                return Err(invalid_listing());
            }
            let mut distro = WslDistro::new(name.trim(), version);
            distro.state = state;
            distro.is_default = is_default;
            Ok(distro)
        })
        .collect()
}

fn invalid_listing() -> DomainError {
    DomainError::new(ErrorKind::WslServiceUnavailable)
}
