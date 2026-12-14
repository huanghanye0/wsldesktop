use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind, IoOperation},
    ports::{
        CancellationToken, ReleaseAsset, ReleaseInfo, UpdateCheckerPort, UpdateDownloadOutcome,
        UpdateDownloadRequest, UpdateProgressSink, UpdateRequest,
    },
};

const RESPONSE_LIMIT: usize = 1024 * 1024;
const RELEASE_URL: &str = "https://github.com/huanghanye0/wsldesktop/releases/tag/";
const DOWNLOAD_URL_PREFIX: &str = "https://github.com/huanghanye0/wsldesktop/releases/download/";
const MAX_PORTABLE_EXE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_PORTABLE_LICENSE_BYTES: u64 = 1024 * 1024;
const ALLOWED_DOWNLOAD_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "github-releases.githubusercontent.com",
];

#[derive(Deserialize)]
struct ApiAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    digest: Option<String>,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    html_url: String,
    body: Option<String>,
    draft: bool,
    prerelease: bool,
    #[serde(default)]
    assets: Vec<ApiAsset>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedHttpsUrl {
    pub host: String,
    pub port: u16,
    pub path_and_query: String,
}

pub fn normalize_sha256_hex(value: &str) -> Option<String> {
    let trimmed = value.trim();
    let hex = trimmed.strip_prefix("sha256:").unwrap_or(trimmed);
    if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(hex.to_ascii_lowercase())
    } else {
        None
    }
}

pub fn parse_sha256sums(bytes: &[u8], asset_name: &str) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.splitn(2, |c: char| c.is_ascii_whitespace());
        let hash = parts.next()?;
        let rest = parts.next()?.trim_start();
        let file = rest
            .strip_prefix('*')
            .unwrap_or(rest)
            .strip_prefix("./")
            .unwrap_or_else(|| rest.strip_prefix('*').unwrap_or(rest));
        if file == asset_name
            && let Some(normalized) = normalize_sha256_hex(hash)
        {
            return Some(normalized);
        }
    }
    None
}

pub fn parse_allowed_download_url(url: &str) -> DomainResult<ParsedHttpsUrl> {
    if url.bytes().any(|b| b.is_ascii_control() || b == b' ') {
        return Err(DomainError::new(ErrorKind::SerializationFailed));
    }
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| DomainError::new(ErrorKind::SerializationFailed))?;
    let slash = rest
        .find('/')
        .ok_or_else(|| DomainError::new(ErrorKind::SerializationFailed))?;
    let authority = &rest[..slash];
    let path_and_query = &rest[slash..];
    if authority.is_empty() || authority.contains('@') || path_and_query.is_empty() {
        return Err(DomainError::new(ErrorKind::SerializationFailed));
    }
    let (host, port) = match authority.split_once(':') {
        Some((host, port_str)) => {
            let port = port_str
                .parse::<u16>()
                .ok()
                .filter(|&p| p == 443)
                .ok_or_else(|| DomainError::new(ErrorKind::SerializationFailed))?;
            (host, port)
        }
        None => (authority, 443),
    };
    let host_lower = host.to_ascii_lowercase();
    if !ALLOWED_DOWNLOAD_HOSTS.contains(&host_lower.as_str()) {
        return Err(DomainError::new(ErrorKind::SerializationFailed));
    }
    Ok(ParsedHttpsUrl {
        host: host_lower,
        port,
        path_and_query: path_and_query.to_owned(),
    })
}

fn is_safe_asset_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

fn expected_asset_url(tag_name: &str, name: &str) -> String {
    format!("{DOWNLOAD_URL_PREFIX}{tag_name}/{name}")
}

pub fn parse_release_response(
    bytes: &[u8],
    request: &UpdateRequest,
) -> DomainResult<Option<ReleaseInfo>> {
    if bytes.len() > RESPONSE_LIMIT {
        return Err(DomainError::new(ErrorKind::SerializationFailed));
    }
    let current = semver::Version::parse(&request.current_version)
        .map_err(|_| DomainError::new(ErrorKind::SerializationFailed))?;
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Response {
        One(Release),
        Many(Vec<Release>),
    }
    let releases = match serde_json::from_slice(bytes)
        .map_err(|_| DomainError::new(ErrorKind::SerializationFailed))?
    {
        Response::One(release) => vec![release],
        Response::Many(releases) => releases,
    };
    Ok(releases
        .into_iter()
        .filter_map(|release| {
            let version = semver::Version::parse(
                release
                    .tag_name
                    .strip_prefix('v')
                    .unwrap_or(&release.tag_name),
            )
            .ok()?;
            let prerelease = release.prerelease || !version.pre.is_empty();
            if release.draft
                || (prerelease && !request.include_prerelease)
                || !version.cmp_precedence(&current).is_gt()
                || release.html_url.strip_prefix(RELEASE_URL) != Some(release.tag_name.as_str())
            {
                return None;
            }
            Some((version, release, prerelease))
        })
        .max_by(|a, b| a.0.cmp_precedence(&b.0))
        .map(|(version, release, prerelease)| {
            let version_str = version.to_string();
            let installer_name = format!("WSLDesktop-{version_str}-x64-setup.exe");
            let portable_name = format!("WSLDesktop-{version_str}-x64-portable.zip");
            let mut result = ReleaseInfo::default();
            result.version = version_str;
            result.url = release.html_url;
            result.notes = release.body.unwrap_or_default();
            result.is_prerelease = prerelease;
            for asset in release.assets {
                if !is_safe_asset_name(&asset.name)
                    || asset.browser_download_url
                        != expected_asset_url(&release.tag_name, &asset.name)
                {
                    continue;
                }
                if asset.name == "SHA256SUMS.txt" {
                    result.checksums_url = Some(asset.browser_download_url);
                    continue;
                }
                let sha256 = asset
                    .digest
                    .as_deref()
                    .and_then(|d| d.strip_prefix("sha256:"))
                    .and_then(normalize_sha256_hex);
                let mut parsed = ReleaseAsset::default();
                parsed.name = asset.name.clone();
                parsed.url = asset.browser_download_url;
                parsed.size = asset.size;
                parsed.sha256 = sha256;
                if asset.name == installer_name {
                    result.installer_asset = Some(parsed);
                } else if asset.name == portable_name {
                    result.portable_asset = Some(parsed);
                }
            }
            result
        }))
}

pub fn extract_portable_archive(
    zip_path: &Path,
    staging_dir: &Path,
) -> DomainResult<(PathBuf, Option<PathBuf>)> {
    let file = File::open(zip_path)
        .map_err(|error| crate::io_failure(IoOperation::Read, zip_path, error))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|_| DomainError::new(ErrorKind::SerializationFailed))?;
    let mut exe_out = None;
    let mut license_out = None;
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|_| DomainError::new(ErrorKind::SerializationFailed))?;
        let Some(enclosed) = entry.enclosed_name() else {
            return Err(DomainError::new(ErrorKind::SerializationFailed));
        };
        if entry.is_dir() || enclosed.components().count() != 1 {
            continue;
        }
        let Some(name) = enclosed.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let (target_name, max_bytes, is_exe) = if name.eq_ignore_ascii_case("wsldesktop.exe") {
            ("wsldesktop.exe.new", MAX_PORTABLE_EXE_BYTES, true)
        } else if name.eq_ignore_ascii_case("LICENSE") {
            ("LICENSE.new", MAX_PORTABLE_LICENSE_BYTES, false)
        } else {
            continue;
        };
        if entry.size() == 0 || entry.size() > max_bytes {
            return Err(DomainError::new(ErrorKind::SerializationFailed));
        }
        let dest = staging_dir.join(target_name);
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&dest)
            .map_err(|error| crate::write_io(&dest, error))?;
        let mut buf = vec![0u8; 64 * 1024];
        let mut written = 0u64;
        loop {
            let count = entry
                .read(&mut buf)
                .map_err(|_| DomainError::new(ErrorKind::SerializationFailed))?;
            if count == 0 {
                break;
            }
            written = written
                .checked_add(count as u64)
                .filter(|&w| w <= max_bytes)
                .ok_or_else(|| DomainError::new(ErrorKind::SerializationFailed))?;
            out.write_all(&buf[..count])
                .map_err(|error| crate::write_io(&dest, error))?;
        }
        if written == 0 {
            return Err(DomainError::new(ErrorKind::SerializationFailed));
        }
        out.sync_all()
            .map_err(|error| crate::write_io(&dest, error))?;
        if is_exe {
            exe_out = Some(dest);
        } else {
            license_out = Some(dest);
        }
    }
    let exe = exe_out.ok_or_else(|| DomainError::new(ErrorKind::SerializationFailed))?;
    Ok((exe, license_out))
}

pub fn apply_portable_swap(
    current_exe: &Path,
    staged_exe: &Path,
    staged_license: Option<&Path>,
) -> DomainResult<()> {
    let dir = crate::parent_path(current_exe)?;
    let backup = portable_backup_path(current_exe);
    if backup.exists() {
        let _ = fs::remove_file(&backup);
    }
    fs::rename(current_exe, &backup).map_err(|error| crate::write_io(current_exe, error))?;
    if let Err(error) = fs::rename(staged_exe, current_exe) {
        let _ = fs::rename(&backup, current_exe);
        return Err(crate::write_io(current_exe, error));
    }
    if let Some(license) = staged_license {
        let target_license = dir.join("LICENSE");
        let _ = fs::remove_file(&target_license);
        let _ = fs::rename(license, &target_license);
    }
    Ok(())
}

pub fn portable_backup_path(executable: &Path) -> PathBuf {
    let mut os = executable.as_os_str().to_os_string();
    os.push(".old");
    PathBuf::from(os)
}

pub fn cleanup_stale_portable_backup(executable: &Path) {
    let backup = portable_backup_path(executable);
    if backup.is_file() {
        let _ = fs::remove_file(&backup);
    }
}

pub fn installer_update_args(locale_tag: &str, all_users: bool) -> Vec<&'static str> {
    let lang = if locale_tag == "zh-CN" {
        "/LANG=chinesesimplified"
    } else {
        "/LANG=english"
    };
    let mut args = vec!["/SILENT", "/NORESTART", "/SP-", "/RELAUNCH", lang];
    if all_users {
        args.push("/ALLUSERS");
    }
    args
}

pub fn is_path_under_program_files(exe: &Path, program_files_dirs: &[PathBuf]) -> bool {
    let exe_str = exe.to_string_lossy().to_ascii_lowercase();
    program_files_dirs.iter().any(|root| {
        let root_str = root
            .to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .to_ascii_lowercase();
        !root_str.is_empty()
            && exe_str.starts_with(&root_str)
            && matches!(exe_str.as_bytes().get(root_str.len()), Some(b'\\' | b'/'))
    })
}

pub fn file_matches_sha256(path: &Path, expected_sha256: &str) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.file_type().is_file() || meta.len() == 0 {
        return false;
    }
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(count) => hasher.update(&buf[..count]),
            Err(_) => return false,
        }
    }
    format!("{:x}", hasher.finalize()) == expected_sha256
}

pub fn spawn_relaunch(executable: &Path) -> DomainResult<()> {
    #[cfg(windows)]
    {
        windows::spawn_detached(executable, &[])
    }
    #[cfg(not(windows))]
    {
        let _ = executable;
        crate::unsupported()
    }
}

pub(crate) fn unique_staging_dir(parent: &Path, prefix: &str) -> DomainResult<PathBuf> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    for _ in 0..32 {
        let candidate = parent.join(format!(
            ".{prefix}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        match fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(crate::write_io(&candidate, error)),
        }
    }
    Err(DomainError::new(ErrorKind::IoFailure {
        operation: IoOperation::Write,
        path: parent.to_path_buf(),
        code: None,
    }))
}

pub struct NativeUpdateChecker;
impl UpdateCheckerPort for NativeUpdateChecker {
    fn check(&self, request: &UpdateRequest) -> DomainResult<Option<ReleaseInfo>> {
        semver::Version::parse(&request.current_version)
            .map_err(|_| DomainError::new(ErrorKind::SerializationFailed))?;
        #[cfg(windows)]
        {
            parse_release_response(&windows::fetch(request)?, request)
        }
        #[cfg(not(windows))]
        {
            let _ = request;
            crate::unsupported()
        }
    }

    fn download_and_install(
        &self,
        request: &UpdateDownloadRequest,
        cancellation: &CancellationToken,
        progress: &dyn UpdateProgressSink,
    ) -> DomainResult<UpdateDownloadOutcome> {
        #[cfg(windows)]
        {
            windows::download_and_install(request, cancellation, progress)
        }
        #[cfg(not(windows))]
        {
            let _ = (request, cancellation, progress);
            crate::unsupported()
        }
    }
}

#[cfg(windows)]
mod windows;
