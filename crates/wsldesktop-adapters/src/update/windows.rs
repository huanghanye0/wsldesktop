use super::RESPONSE_LIMIT;
use crate::command::windows::{is_win32_error, wide_str};
use std::{
    ffi::c_void,
    time::{Duration, Instant},
};
use windows::{
    Win32::Networking::WinHttp::*,
    core::{PCWSTR, w},
};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    ports::UpdateRequest,
};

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

pub(super) fn fetch(request: &UpdateRequest) -> DomainResult<Vec<u8>> {
    let agent = wide_str(&format!("WSLDesktop/{}", request.current_version));
    let session = Internet::new(unsafe {
        WinHttpOpen(
            PCWSTR(agent.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        )
    })?;
    unsafe { WinHttpSetTimeouts(session.0, 5000, 5000, 5000, 5000) }.map_err(failure)?;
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
        unsafe { WinHttpSetOption(Some(response.0), option, Some(&value.to_ne_bytes())) }
            .map_err(failure)?;
    }
    let headers: Vec<_> =
        "Accept: application/vnd.github+json\r\nX-GitHub-Api-Version: 2022-11-28\r\n"
            .encode_utf16()
            .collect();
    unsafe { WinHttpSendRequest(response.0, Some(&headers), None, 0, 0, 0) }.map_err(failure)?;
    unsafe { WinHttpReceiveResponse(response.0, std::ptr::null_mut()) }.map_err(failure)?;
    let mut status = 0u32;
    let mut length = size_of::<u32>() as u32;
    unsafe {
        WinHttpQueryHeaders(
            response.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(std::ptr::addr_of_mut!(status).cast()),
            &mut length,
            std::ptr::null_mut(),
        )
    }
    .map_err(failure)?;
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

fn failure(error: windows::core::Error) -> DomainError {
    DomainError::new(if is_win32_error(&error, ERROR_WINHTTP_TIMEOUT) {
        ErrorKind::CommandTimeout
    } else {
        ErrorKind::CommandFailed
    })
}
