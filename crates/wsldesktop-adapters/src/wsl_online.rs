use crate::{check_cancelled, http_agent, http_error, write_io};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    ports::{CancellationToken, WslProgressSink},
    task::TaskProgress,
    wsl::WslCapabilities,
    wsl_install::{OnlineDistro, OnlinePackage},
    wsl_lifecycle::validate_distro_name,
};

#[derive(Clone, Copy)]
pub enum PackageArchitecture {
    X64,
    Arm64,
}

impl PackageArchitecture {
    fn pick<T>(self, x64: T, arm64: T) -> T {
        match self {
            Self::X64 => x64,
            Self::Arm64 => arm64,
        }
    }
}

pub(crate) fn fetch_catalog(capabilities: WslCapabilities) -> DomainResult<Vec<OnlineDistro>> {
    let response = http_agent(Some(Duration::from_secs(15)), Duration::from_secs(15))
        .get("https://raw.githubusercontent.com/microsoft/WSL/master/distributions/DistributionInfo.json")
        .call()
        .map_err(http_error)?;
    let mut bytes = Vec::new();
    response
        .into_body()
        .into_reader()
        .take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| DomainError::new(ErrorKind::CommandFailed))?;
    parse_catalog(
        &bytes,
        if cfg!(target_arch = "aarch64") {
            PackageArchitecture::Arm64
        } else {
            PackageArchitecture::X64
        },
        capabilities,
    )
}

pub fn download_package(
    package: &OnlinePackage,
    destination: &Path,
    cancellation: &CancellationToken,
    sink: &dyn WslProgressSink,
) -> DomainResult<()> {
    check_cancelled(cancellation)?;
    validate_url(package.url())?;
    #[cfg(windows)]
    let _parent = {
        crate::wsl::validate_host_path(destination)?;
        crate::elevated::PinnedDirectory::open(crate::parent_path(destination)?, false)?
    };
    let response = http_agent(None, Duration::from_secs(15))
        .get(package.url())
        .call()
        .map_err(|error| {
            if cancellation.is_cancelled() {
                DomainError::new(ErrorKind::Cancelled)
            } else {
                http_error(error)
            }
        })?;
    check_cancelled(cancellation)?;
    let total = response.body().content_length();
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)
        .map_err(|e| write_io(destination, e))?;
    let mut download = DownloadFile {
        path: destination.into(),
        file: Some(file),
        completed: false,
    };
    let mut source = response.into_body().into_reader();
    let mut buffer = vec![0; 256 * 1024];
    let mut hash = Sha256::new();
    let mut transferred = 0u64;
    sink.progress(TaskProgress::ByteStream {
        transferred_bytes: 0,
        total_bytes: total,
    })?;
    loop {
        check_cancelled(cancellation)?;
        let count = source.read(&mut buffer).map_err(|_| {
            DomainError::new(if cancellation.is_cancelled() {
                ErrorKind::Cancelled
            } else {
                ErrorKind::CommandFailed
            })
        })?;
        if count == 0 {
            break;
        }
        download
            .file
            .as_mut()
            .unwrap()
            .write_all(&buffer[..count])
            .map_err(|e| write_io(destination, e))?;
        hash.update(&buffer[..count]);
        transferred = transferred
            .checked_add(count as u64)
            .ok_or_else(|| DomainError::new(ErrorKind::SerializationFailed))?;
        sink.progress(TaskProgress::ByteStream {
            transferred_bytes: transferred,
            total_bytes: total,
        })?;
    }
    check_cancelled(cancellation)?;
    if transferred == 0
        || total.is_some_and(|total| total != transferred)
        || matches!(package, OnlinePackage::Modern { sha256, .. } if hash.finalize().as_slice() != sha256)
    {
        return Err(DomainError::new(ErrorKind::SerializationFailed));
    }
    download
        .file
        .as_ref()
        .unwrap()
        .sync_all()
        .map_err(|e| write_io(destination, e))?;
    download.completed = true;
    Ok(())
}

struct DownloadFile {
    path: PathBuf,
    file: Option<File>,
    completed: bool,
}
impl Drop for DownloadFile {
    fn drop(&mut self) {
        self.file.take();
        if !self.completed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase")]
struct Manifest {
    #[serde(default)]
    modern_distributions: BTreeMap<String, Vec<ModernEntry>>,
    #[serde(default)]
    distributions: Vec<LegacyEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ModernEntry {
    name: String,
    friendly_name: String,
    #[serde(default)]
    default: bool,
    amd64_url: Option<Download>,
    arm64_url: Option<Download>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Download {
    url: String,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LegacyEntry {
    name: String,
    friendly_name: String,
    amd64_package_url: Option<String>,
    arm64_package_url: Option<String>,
    package_family_name: String,
}

pub fn parse_catalog(
    bytes: &[u8],
    architecture: PackageArchitecture,
    capabilities: WslCapabilities,
) -> DomainResult<Vec<OnlineDistro>> {
    if bytes.len() > 1024 * 1024 {
        return Err(DomainError::new(ErrorKind::SerializationFailed));
    }
    let manifest: Manifest = serde_json::from_slice(bytes)
        .map_err(|_| DomainError::new(ErrorKind::SerializationFailed))?;
    let mut distros = BTreeMap::new();
    if capabilities.has_install_from_file() {
        for (alias, versions) in manifest.modern_distributions {
            for version in versions {
                let Some(download) = architecture.pick(version.amd64_url, version.arm64_url) else {
                    continue;
                };
                validate_url(&download.url)?;
                let sha256 = decode_hash(&download.sha256)?;
                validate_distro_name(&version.name)?;
                let distro = OnlineDistro::new(
                    version.name.clone(),
                    version.friendly_name.clone(),
                    OnlinePackage::Modern {
                        url: download.url,
                        sha256,
                    },
                );
                if version.default {
                    validate_distro_name(&alias)?;
                    distros.insert(
                        alias.to_ascii_lowercase(),
                        OnlineDistro::new(
                            alias.clone(),
                            version.friendly_name,
                            distro.package().clone(),
                        ),
                    );
                }
                distros.insert(version.name.to_ascii_lowercase(), distro);
            }
        }
    }
    for distro in manifest.distributions {
        let Some(url) = architecture.pick(distro.amd64_package_url, distro.arm64_package_url)
        else {
            continue;
        };
        validate_url(&url)?;
        validate_distro_name(&distro.name)?;
        if distro.package_family_name.is_empty()
            || !distro
                .package_family_name
                .bytes()
                .all(|ch| ch.is_ascii_alphanumeric() || b"._-".contains(&ch))
        {
            return Err(DomainError::new(ErrorKind::SerializationFailed));
        }
        distros
            .entry(distro.name.to_ascii_lowercase())
            .or_insert_with(|| {
                OnlineDistro::new(
                    distro.name,
                    distro.friendly_name,
                    OnlinePackage::Legacy {
                        url,
                        family: distro.package_family_name,
                    },
                )
            });
    }
    Ok(distros.into_values().collect())
}

fn validate_url(url: &str) -> DomainResult<()> {
    let authority = url
        .strip_prefix("https://")
        .and_then(|url| url.split(['/', '?', '#']).next());
    if authority.is_none_or(|authority| authority.is_empty() || authority.contains('@'))
        || url.chars().any(char::is_control)
    {
        return Err(DomainError::new(ErrorKind::SerializationFailed));
    }
    Ok(())
}

fn decode_hash(value: &str) -> DomainResult<[u8; 32]> {
    let trimmed = value.trim();
    let hex = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    if hex.len() != 64 || !hex.bytes().all(|ch| ch.is_ascii_hexdigit()) {
        return Err(DomainError::new(ErrorKind::SerializationFailed));
    }
    let mut bytes = [0; 32];
    for (ix, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[ix * 2..ix * 2 + 2], 16)
            .map_err(|_| DomainError::new(ErrorKind::SerializationFailed))?;
    }
    Ok(bytes)
}
