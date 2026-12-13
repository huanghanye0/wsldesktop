use crate::{
    error::{DomainError, DomainResult, ErrorKind},
    migration::WslVersion,
    ports::WslAction,
    wsl::WslCapabilities,
    wsl_lifecycle::validate_distro_name,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportFormat {
    Wsl,
    Tar,
    TarGz,
    Vhdx,
}

impl ImportFormat {
    pub fn from_path(path: &Path) -> DomainResult<Self> {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if name.ends_with(".wsl") {
            Ok(Self::Wsl)
        } else if name.ends_with(".tar.gz") {
            Ok(Self::TarGz)
        } else if name.ends_with(".tar") {
            Ok(Self::Tar)
        } else if name.ends_with(".vhdx") {
            Ok(Self::Vhdx)
        } else {
            Err(DomainError::new(ErrorKind::UnsupportedCapability))
        }
    }
}
use std::path::Path;

pub const GIB: u64 = 1 << 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpacePreflight {
    minimum_bytes: u64,
    recommended_bytes: u64,
}

impl SpacePreflight {
    pub fn online() -> Self {
        Self {
            minimum_bytes: 2 * GIB,
            recommended_bytes: 4 * GIB,
        }
    }
    pub fn import(format: ImportFormat, bytes: u64, in_place: bool) -> Self {
        if in_place {
            return Self {
                minimum_bytes: 0,
                recommended_bytes: 0,
            };
        }
        let minimum_bytes = if format == ImportFormat::Vhdx {
            bytes.saturating_add(bytes.div_ceil(10)).saturating_add(GIB)
        } else {
            bytes.max(GIB)
        };
        Self {
            minimum_bytes,
            recommended_bytes: if format == ImportFormat::Vhdx {
                minimum_bytes
            } else {
                bytes.saturating_mul(2).max(2 * GIB)
            },
        }
    }
    pub fn check(self, available_bytes: u64) -> DomainResult<bool> {
        if available_bytes < self.minimum_bytes {
            Err(DomainError::new(ErrorKind::DiskSpaceInsufficient {
                required_bytes: self.minimum_bytes,
                available_bytes,
            }))
        } else {
            Ok(available_bytes < self.recommended_bytes)
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InstallOptions {
    vhd_size_gib: Option<u32>,
    in_place: bool,
}

impl InstallOptions {
    pub fn with_vhd_size_gib(mut self, size: Option<u32>) -> Self {
        self.vhd_size_gib = size;
        self
    }
    pub fn with_in_place(mut self, in_place: bool) -> Self {
        self.in_place = in_place;
        self
    }
    pub fn is_in_place(self) -> bool {
        self.in_place
    }
    pub fn vhd_size_gib(self) -> Option<u32> {
        self.vhd_size_gib
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum OnlinePackage {
    Modern { url: String, sha256: [u8; 32] },
    Legacy { url: String, family: String },
}

impl std::fmt::Debug for OnlinePackage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Modern { .. } => "Modern package",
            Self::Legacy { .. } => "Legacy package",
        })
    }
}

impl OnlinePackage {
    pub fn extension(&self) -> &'static str {
        match self {
            Self::Modern { .. } => "wsl",
            Self::Legacy { url, .. }
                if url
                    .split('?')
                    .next()
                    .is_some_and(|url| url.to_ascii_lowercase().ends_with(".appxbundle")) =>
            {
                "appxbundle"
            }
            Self::Legacy { .. } => "appx",
        }
    }
    pub fn url(&self) -> &str {
        match self {
            Self::Modern { url, .. } | Self::Legacy { url, .. } => url,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OnlineDistro {
    name: String,
    friendly_name: String,
    package: OnlinePackage,
}

impl OnlineDistro {
    pub fn new(name: String, friendly_name: String, package: OnlinePackage) -> Self {
        Self {
            name,
            friendly_name,
            package,
        }
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn friendly_name(&self) -> &str {
        &self.friendly_name
    }
    pub fn package(&self) -> &OnlinePackage {
        &self.package
    }
}

pub fn import_action(
    name: &str,
    location: &Path,
    archive: &Path,
    version: WslVersion,
    capabilities: WslCapabilities,
) -> DomainResult<WslAction> {
    import_action_with_options(
        name,
        location,
        archive,
        version,
        capabilities,
        InstallOptions::default(),
    )
}

pub fn import_action_with_options(
    name: &str,
    location: &Path,
    archive: &Path,
    version: WslVersion,
    capabilities: WslCapabilities,
    options: InstallOptions,
) -> DomainResult<WslAction> {
    validate_distro_name(name)?;
    let format = ImportFormat::from_path(archive)?;
    if format == ImportFormat::Vhdx
        && (version != WslVersion::Wsl2 || !capabilities.has_vhd_export())
    {
        return Err(DomainError::new(ErrorKind::UnsupportedCapability));
    }
    let modern = format == ImportFormat::Wsl && capabilities.has_install_from_file();
    if options.is_in_place() {
        if format != ImportFormat::Vhdx || options.vhd_size_gib().is_some() {
            return Err(DomainError::new(ErrorKind::UnsupportedCapability));
        }
        if archive.parent() != Some(location) {
            return Err(DomainError::new(ErrorKind::InvalidPath {
                path: location.into(),
            }));
        }
        return Ok(WslAction::ImportInPlace {
            name: name.into(),
            archive: archive.into(),
        });
    }
    if let Some(size) = options.vhd_size_gib()
        && (size == 0
            || version != WslVersion::Wsl2
            || !modern
            || !capabilities.has_install_vhd_size())
    {
        return Err(DomainError::new(ErrorKind::UnsupportedCapability));
    }
    Ok(if modern {
        WslAction::InstallPackage {
            name: name.into(),
            location: location.into(),
            archive: archive.into(),
            version,
            vhd_size_bytes: options.vhd_size_gib().map(|size| u64::from(size) * GIB),
        }
    } else {
        WslAction::Import {
            name: name.into(),
            location: location.into(),
            archive: archive.into(),
            version,
        }
    })
}

pub fn suggest_name(seed: &str, registered: &[crate::ports::WslDistro]) -> String {
    let base = seed
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || "._-".contains(*ch))
        .take(64)
        .collect::<String>();
    let base = base.trim_matches('.');
    let base = if base.is_empty() { "Distro" } else { base };
    if registered
        .iter()
        .all(|distro| !distro.name.eq_ignore_ascii_case(base))
    {
        return base.into();
    }
    for number in 2u64.. {
        let suffix = format!("-{number}");
        let name = format!("{}{}", &base[..base.len().min(64 - suffix.len())], suffix);
        if registered
            .iter()
            .all(|distro| !distro.name.eq_ignore_ascii_case(&name))
        {
            return name;
        }
    }
    unreachable!()
}

pub fn validate_in_place_destination(
    name: &str,
    archive: &Path,
    registered: &[crate::ports::WslDistro],
) -> DomainResult<()> {
    let parent = archive.parent().ok_or_else(|| {
        DomainError::new(ErrorKind::InvalidPath {
            path: archive.into(),
        })
    })?;
    if ImportFormat::from_path(archive)? != ImportFormat::Vhdx {
        return Err(DomainError::new(ErrorKind::UnsupportedCapability));
    }
    match crate::wsl_lifecycle::validate_clone_destination(name, parent, registered) {
        Err(error) if error.kind() == &ErrorKind::PathNotEmpty => {}
        result => {
            return result.and_then(|_| {
                Err(DomainError::new(ErrorKind::InvalidPath {
                    path: archive.into(),
                }))
            });
        }
    }
    let entries = std::fs::read_dir(parent)
        .map_err(|error| DomainError::io(crate::error::IoOperation::Read, parent, &error))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| DomainError::io(crate::error::IoOperation::Read, parent, &error))?;
    if entries.len() != 1
        || entries[0].path() != archive
        || !entries[0]
            .file_type()
            .map_err(|error| DomainError::io(crate::error::IoOperation::Read, archive, &error))?
            .is_file()
    {
        return Err(DomainError::new(ErrorKind::PathNotEmpty));
    }
    Ok(())
}
