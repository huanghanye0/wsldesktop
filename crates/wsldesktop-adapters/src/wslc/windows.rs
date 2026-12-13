use crate::command::windows::{
    owned, process_token, query_win32_name, raw, token_is_elevated, token_user_sid,
};
use windows::Win32::{
    Security::TOKEN_QUERY,
    System::{
        Threading::{GetCurrentProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
        WindowsProgramming::GetUserNameW,
    },
};
use wsldesktop_core::error::{DomainError, DomainResult, ErrorKind};

fn denied<E>(_: E) -> DomainError {
    DomainError::new(ErrorKind::PermissionDenied)
}

pub(super) fn current_user() -> DomainResult<String> {
    let user = query_win32_name(GetUserNameW)?;
    let token = process_token(unsafe { GetCurrentProcess() }, TOKEN_QUERY).map_err(denied)?;
    if user.is_empty() || token_is_elevated(&token).map_err(denied)? {
        return Err(DomainError::new(ErrorKind::PermissionDenied));
    }
    Ok(user)
}

pub(super) fn creator_has_access(pid: u32) -> bool {
    creator_access(pid).unwrap_or(false)
}

fn creator_access(pid: u32) -> DomainResult<bool> {
    let process = owned(
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.map_err(denied)?,
    );
    let creator = process_token(raw(&process), TOKEN_QUERY).map_err(denied)?;
    let current = process_token(unsafe { GetCurrentProcess() }, TOKEN_QUERY).map_err(denied)?;
    Ok(!token_is_elevated(&creator).map_err(denied)?
        && token_user_sid(&creator).map_err(denied)? == token_user_sid(&current).map_err(denied)?)
}
