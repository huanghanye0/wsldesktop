use super::{
    RESPONSE_LIMIT, apply_portable_swap, extract_portable_archive, file_matches_sha256,
    installer_update_args, is_path_under_program_files, normalize_sha256_hex,
    parse_allowed_download_url, parse_sha256sums, unique_staging_dir,
};
use crate::{
    TemporaryPartFile, check_cancelled,
    command::windows::{is_win32_error, wide_str},
    elevated::PinnedDirectory,
    write_io,
};
use sha2::{Digest, Sha256};
use std::{
    ffi::c_void,
    fs::{self, OpenOptions},
    io::Write,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::ERROR_INSUFFICIENT_BUFFER,
        Networking::WinHttp::*,
        System::Threading::{CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS},
    },
    core::{PCWSTR, w},
};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind, IoOperation},
    ports::{
        CancellationToken, UpdateDownloadOutcome, UpdateDownloadRequest, UpdateInstallMode,
        UpdateProgressSink, UpdateRequest,
    },
};

const MAX_REDIRECTS: usize = 5;
const MAX_CHECKSUMS_BYTES: usize = 256 * 1024;
const MAX_ASSET_BYTES: u64 = 256 * 1024 * 1024;

struct Internet(*mut c_void);
impl Internet {
    fn new(handle: *mut c_void) -> DomainResult<Self> {
        if handle.is_null() {
            Err(failure(windows::core::Error::from_thread()))
        } else {
            Ok(Self(handle))
        }
    }
}
impl Drop for Internet {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

struct StagingDirGuard(PathBuf);
impl Drop for StagingDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn open_session(version: &str, timeout_ms: i32) -> DomainResult<Internet> {
    let agent = wide_str(&format!("WSLDesktop/{version}"));
    let session = Internet::new(unsafe {
        WinHttpOpen(
            PCWSTR(agent.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        )
    })?;
    unsafe { WinHttpSetTimeouts(session.0, timeout_ms, timeout_ms, timeout_ms, timeout_ms) }
        .map_err(failure)?;
    Ok(session)
}

fn configure_request(handle: *mut c_void) -> DomainResult<()> {
    for (option, value) in [
        (
            WINHTTP_OPTION_DISABLE_FEATURE,
            WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_REDIRECTS,
        ),
        (
            WINHTTP_OPTION_AUTOLOGON_POLICY,
            WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH,
        ),
    ] {
        unsafe { WinHttpSetOption(Some(handle), option, Some(&value.to_ne_bytes())) }
            .map_err(failure)?;
    }
    Ok(())
}

fn query_status_code(handle: *mut c_void) -> DomainResult<u32> {
    let mut status = 0u32;
    let mut length = size_of::<u32>() as u32;
    unsafe {
        WinHttpQueryHeaders(
            handle,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(std::ptr::addr_of_mut!(status).cast()),
            &mut length,
            std::ptr::null_mut(),
        )
    }
    .map_err(failure)?;
    Ok(status)
}

fn query_header_string(handle: *mut c_void, query: u32) -> DomainResult<Option<String>> {
    let mut length = 0u32;
    let first = unsafe {
        WinHttpQueryHeaders(
            handle,
            query,
            PCWSTR::null(),
            None,
            &mut length,
            std::ptr::null_mut(),
        )
    };
    if let Err(error) = first {
        if !is_win32_error(&error, ERROR_INSUFFICIENT_BUFFER.0) {
            return Ok(None);
        }
    } else if length == 0 {
        return Ok(None);
    }
    if length == 0 || length > 32 * 1024 {
        return Ok(None);
    }
    let mut buffer = vec![0u16; (length as usize).div_ceil(2)];
    unsafe {
        WinHttpQueryHeaders(
            handle,
            query,
            PCWSTR::null(),
            Some(buffer.as_mut_ptr().cast()),
            &mut length,
            std::ptr::null_mut(),
        )
    }
    .map_err(failure)?;
    let chars = (length as usize) / 2;
    let value = String::from_utf16_lossy(&buffer[..chars.min(buffer.len())])
        .trim_end_matches('\0')
        .to_owned();
    Ok((!value.is_empty()).then_some(value))
}

fn open_following_redirects(
    session: &Internet,
    initial_url: &str,
    cancellation: &CancellationToken,
) -> DomainResult<(Internet, Internet, Option<u64>)> {
    let mut current_url = initial_url.to_owned();
    for _ in 0..=MAX_REDIRECTS {
        check_cancelled(cancellation)?;
        let parsed = parse_allowed_download_url(&current_url)?;
        let host_w = wide_str(&parsed.host);
        let path_w = wide_str(&parsed.path_and_query);
        let connection = Internet::new(unsafe {
            WinHttpConnect(session.0, PCWSTR(host_w.as_ptr()), parsed.port, 0)
        })?;
        let response = Internet::new(unsafe {
            WinHttpOpenRequest(
                connection.0,
                w!("GET"),
                PCWSTR(path_w.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            )
        })?;
        configure_request(response.0)?;
        unsafe { WinHttpSendRequest(response.0, None, None, 0, 0, 0) }.map_err(failure)?;
        unsafe { WinHttpReceiveResponse(response.0, std::ptr::null_mut()) }.map_err(failure)?;
        let status = query_status_code(response.0)?;
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let Some(location) = query_header_string(response.0, WINHTTP_QUERY_LOCATION)? else {
                return Err(DomainError::new(ErrorKind::CommandFailed));
            };
            current_url = location;
            continue;
        }
        if status != 200 {
            return Err(DomainError::new(ErrorKind::CommandFailed));
        }
        let content_length = query_header_string(response.0, WINHTTP_QUERY_CONTENT_LENGTH)?
            .and_then(|v| v.trim().parse::<u64>().ok());
        return Ok((connection, response, content_length));
    }
    Err(DomainError::new(ErrorKind::CommandFailed))
}

fn fetch_https_bytes(
    session: &Internet,
    url: &str,
    limit: usize,
    cancellation: &CancellationToken,
) -> DomainResult<Vec<u8>> {
    let (_connection, response, content_length) =
        open_following_redirects(session, url, cancellation)?;
    if content_length.is_some_and(|len| len > limit as u64) {
        return Err(DomainError::new(ErrorKind::SerializationFailed));
    }
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        check_cancelled(cancellation)?;
        let mut read = 0u32;
        let available = buffer.len().min(limit + 1 - bytes.len());
        unsafe {
            WinHttpReadData(
                response.0,
                buffer.as_mut_ptr().cast(),
                available as u32,
                &mut read,
            )
        }
        .map_err(failure)?;
        if read == 0 {
            return Ok(bytes);
        }
        bytes.extend_from_slice(&buffer[..read as usize]);
        if bytes.len() > limit {
            return Err(DomainError::new(ErrorKind::SerializationFailed));
        }
    }
}

fn download_https_to_file(
    session: &Internet,
    url: &str,
    destination: &Path,
    expected_sha256: &str,
    cancellation: &CancellationToken,
    progress: &dyn UpdateProgressSink,
) -> DomainResult<()> {
    let (_connection, response, total) = open_following_redirects(session, url, cancellation)?;
    if total.is_some_and(|len| len == 0 || len > MAX_ASSET_BYTES) {
        return Err(DomainError::new(ErrorKind::SerializationFailed));
    }
    let mut part = TemporaryPartFile::new(destination, "update", true)?;
    let mut file = OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(&part.path)
        .map_err(|error| write_io(&part.path, error))?;
    let mut buffer = vec![0u8; 64 * 1024];
    let mut hash = Sha256::new();
    let mut transferred = 0u64;
    progress.progress(0, total);
    loop {
        check_cancelled(cancellation)?;
        let mut read = 0u32;
        unsafe {
            WinHttpReadData(
                response.0,
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
                &mut read,
            )
        }
        .map_err(|error| {
            if cancellation.is_cancelled() {
                DomainError::new(ErrorKind::Cancelled)
            } else {
                failure(error)
            }
        })?;
        if read == 0 {
            break;
        }
        let chunk = &buffer[..read as usize];
        transferred = transferred
            .checked_add(read as u64)
            .filter(|&n| n <= MAX_ASSET_BYTES)
            .ok_or_else(|| DomainError::new(ErrorKind::SerializationFailed))?;
        file.write_all(chunk)
            .map_err(|error| write_io(&part.path, error))?;
        hash.update(chunk);
        progress.progress(transferred, total);
    }
    check_cancelled(cancellation)?;
    if transferred == 0 || total.is_some_and(|len| len != transferred) {
        return Err(DomainError::new(ErrorKind::SerializationFailed));
    }
    let actual_sha256 = format!("{:x}", hash.finalize());
    if actual_sha256 != expected_sha256 {
        return Err(DomainError::new(ErrorKind::SerializationFailed));
    }
    file.sync_all()
        .map_err(|error| write_io(&part.path, error))?;
    drop(file);
    part.commit(destination, true)?;
    Ok(())
}

pub(super) fn fetch(request: &UpdateRequest) -> DomainResult<Vec<u8>> {
    let session = open_session(&request.current_version, 5000)?;
    let connection =
        Internet::new(unsafe { WinHttpConnect(session.0, w!("api.github.com"), 443, 0) })?;
    let path = if request.include_prerelease {
        w!("/repos/huanghanye0/wsldesktop/releases?per_page=100")
    } else {
        w!("/repos/huanghanye0/wsldesktop/releases/latest")
    };
    let response = Internet::new(unsafe {
        WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            path,
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        )
    })?;
    configure_request(response.0)?;
    let headers: Vec<_> =
        "Accept: application/vnd.github+json\r\nX-GitHub-Api-Version: 2022-11-28\r\n"
            .encode_utf16()
            .collect();
    unsafe { WinHttpSendRequest(response.0, Some(&headers), None, 0, 0, 0) }.map_err(failure)?;
    unsafe { WinHttpReceiveResponse(response.0, std::ptr::null_mut()) }.map_err(failure)?;
    let status = query_status_code(response.0)?;
    if status == 404 {
        return Ok(b"[]".to_vec());
    }
    if status != 200 {
        return Err(DomainError::new(ErrorKind::CommandFailed));
    }
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        if Instant::now() >= deadline {
            return Err(DomainError::new(ErrorKind::CommandTimeout));
        }
        let mut read = 0;
        let available = buffer.len().min(RESPONSE_LIMIT + 1 - bytes.len());
        unsafe {
            WinHttpReadData(
                response.0,
                buffer.as_mut_ptr().cast(),
                available as u32,
                &mut read,
            )
        }
        .map_err(failure)?;
        if read == 0 {
            return Ok(bytes);
        }
        bytes.extend_from_slice(&buffer[..read as usize]);
        if bytes.len() > RESPONSE_LIMIT {
            return Err(DomainError::new(ErrorKind::SerializationFailed));
        }
    }
}

pub(super) fn download_and_install(
    request: &UpdateDownloadRequest,
    cancellation: &CancellationToken,
    progress: &dyn UpdateProgressSink,
) -> DomainResult<UpdateDownloadOutcome> {
    check_cancelled(cancellation)?;
    let asset = match request.mode {
        UpdateInstallMode::Installer => request.release.installer_asset.as_ref(),
        UpdateInstallMode::Portable => request.release.portable_asset.as_ref(),
    }
    .ok_or_else(|| DomainError::new(ErrorKind::UnsupportedCapability))?;

    let _ = parse_allowed_download_url(&asset.url)?;
    let session = open_session(env!("CARGO_PKG_VERSION"), 30_000)?;
    let expected_sha256 = match asset.sha256.as_deref().and_then(normalize_sha256_hex) {
        Some(hash) => hash,
        None => {
            let checksums_url = request
                .release
                .checksums_url
                .as_deref()
                .ok_or_else(|| DomainError::new(ErrorKind::SerializationFailed))?;
            let bytes =
                fetch_https_bytes(&session, checksums_url, MAX_CHECKSUMS_BYTES, cancellation)?;
            parse_sha256sums(&bytes, &asset.name)
                .ok_or_else(|| DomainError::new(ErrorKind::SerializationFailed))?
        }
    };

    let updates_dir = request.data_dir.join("updates");
    crate::wsl::validate_host_path(&updates_dir)?;
    fs::create_dir_all(&updates_dir).map_err(|error| write_io(&updates_dir, error))?;
    let _pinned = PinnedDirectory::open(&updates_dir, false)?;

    let destination = updates_dir.join(&asset.name);
    if file_matches_sha256(&destination, &expected_sha256) {
        if let Ok(meta) = fs::metadata(&destination) {
            progress.progress(meta.len(), Some(meta.len()));
        }
    } else {
        download_https_to_file(
            &session,
            &asset.url,
            &destination,
            &expected_sha256,
            cancellation,
            progress,
        )?;
    }

    match request.mode {
        UpdateInstallMode::Installer => {
            let program_files: Vec<PathBuf> = ["ProgramFiles", "ProgramW6432"]
                .into_iter()
                .filter_map(std::env::var_os)
                .map(PathBuf::from)
                .collect();
            let all_users = std::env::current_exe()
                .ok()
                .is_some_and(|exe| is_path_under_program_files(&exe, &program_files));
            let args = installer_update_args(&request.locale_tag, all_users);
            spawn_detached(&destination, &args)?;
            Ok(UpdateDownloadOutcome::InstallerLaunched)
        }
        UpdateInstallMode::Portable => {
            let current_exe = std::env::current_exe().map_err(|error| {
                crate::io_failure(IoOperation::Read, Path::new("wsldesktop.exe"), error)
            })?;
            let exe_dir = crate::parent_path(&current_exe)?;
            crate::wsl::validate_host_path(exe_dir)?;
            let staging = StagingDirGuard(unique_staging_dir(exe_dir, "portable-update")?);
            let (staged_exe, staged_license) = extract_portable_archive(&destination, &staging.0)?;
            apply_portable_swap(&current_exe, &staged_exe, staged_license.as_deref())?;
            let _ = fs::remove_file(&destination);
            Ok(UpdateDownloadOutcome::PortableReadyToRestart)
        }
    }
}

pub(super) fn spawn_detached(executable: &Path, args: &[&str]) -> DomainResult<()> {
    Command::new(executable)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(DETACHED_PROCESS.0 | CREATE_NEW_PROCESS_GROUP.0)
        .spawn()
        .map(|_| ())
        .map_err(|_| DomainError::new(ErrorKind::CommandFailed))
}

fn failure(error: windows::core::Error) -> DomainError {
    DomainError::new(if is_win32_error(&error, ERROR_WINHTTP_TIMEOUT) {
        ErrorKind::CommandTimeout
    } else {
        ErrorKind::CommandFailed
    })
}
