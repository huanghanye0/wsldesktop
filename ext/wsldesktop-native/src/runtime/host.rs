//! Host environment status, HKCU Run auto-start registration, and workload auto-start orchestration.

use std::path::Path;

use crate::api::HostStatus;
use crate::platform::{current_exe_path, current_user, is_elevated, windows_build};
use crate::runtime::diagnostics::scan_crash_logs;

/// Maximum allowed Windows Run startup command length.
pub const MAX_AUTOSTART_COMMAND_LEN: usize = 260;
const RUN_VALUE_NAME: &str = "WSLDesktop";

/// Computes the expected startup registration command line.
pub fn autostart_command(exe_path: &str) -> String {
    format!("\"{exe_path}\" --autostart")
}

/// Reads host environment status including Windows startup registration state.
pub fn host_status(data_dir: &Path, run_mode: &str) -> HostStatus {
    let exe_path = current_exe_path();
    let expected_cmd = autostart_command(&exe_path);
    let supported = expected_cmd.chars().count() <= MAX_AUTOSTART_COMMAND_LEN;
    let (status, registered_cmd) = read_autostart_state();

    HostStatus {
        autostart_status: status,
        autostart_supported: supported,
        autostart_command: registered_cmd,
        exe_path,
        data_dir: data_dir.display().to_string(),
        run_mode: run_mode.to_owned(),
        crash_logs: scan_crash_logs(data_dir),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        user_label: current_user(),
        windows_build: windows_build(),
        is_elevated: is_elevated(),
    }
}

#[cfg(windows)]
fn read_autostart_state() -> (String, Option<String>) {
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegGetValueW,
    };
    use windows::core::w;

    let mut size = 0u32;
    let st = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            w!("WSLDesktop"),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    if st.0 != 0 || size == 0 {
        return ("notRegistered".to_owned(), None);
    }
    let mut buf = vec![0u16; (size as usize).div_ceil(2)];
    let st = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            w!("WSLDesktop"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
    };
    if st.0 != 0 {
        return ("unknown".to_owned(), None);
    }
    let len = (size as usize / 2).saturating_sub(1);
    let cmd = String::from_utf16_lossy(&buf[..len]);

    // Check StartupApproved\Run binary flag (first byte 0x02 = enabled, 0x03 = disabled).
    let mut approved = [0u8; 16];
    let mut ab_size = approved.len() as u32;
    let ab_st = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run"),
            w!("WSLDesktop"),
            RRF_RT_REG_BINARY,
            None,
            Some(approved.as_mut_ptr() as *mut _),
            Some(&mut ab_size),
        )
    };
    let status = if ab_st.0 == 0 && ab_size >= 1 {
        match approved[0] {
            0x02 | 0x06 => "enabled",
            0x03 | 0x07 => "disabled",
            _ => "unknown",
        }
    } else {
        "enabled"
    };
    (status.to_owned(), Some(cmd))
}

#[cfg(not(windows))]
fn read_autostart_state() -> (String, Option<String>) {
    ("notRegistered".to_owned(), None)
}

/// Enables or disables `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\WSLDesktop`.
#[cfg(windows)]
pub fn set_autostart(data_dir: &Path, run_mode: &str, enabled: bool) -> Result<HostStatus, String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW,
        RegOpenKeyExW, RegSetValueExW,
    };
    use windows::core::{PCWSTR, w};

    let exe_path = current_exe_path();
    let cmd = autostart_command(&exe_path);
    if enabled && cmd.chars().count() > MAX_AUTOSTART_COMMAND_LEN {
        return Err(
            "ERR_AUTOSTART_TOO_LONG: startup command exceeds Windows 260-character limit"
                .to_owned(),
        );
    }

    let mut hkey = HKEY::default();
    let open = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            Some(0),
            KEY_SET_VALUE,
            &mut hkey,
        )
    };
    if open.0 != 0 {
        return Err(format!(
            "ERR_IO: failed to open Run registry key (code {})",
            open.0
        ));
    }

    let name_w: Vec<u16> = std::ffi::OsStr::new(RUN_VALUE_NAME)
        .encode_wide()
        .chain(Some(0))
        .collect();
    let op_res = if enabled {
        let val_w: Vec<u16> = std::ffi::OsStr::new(&cmd)
            .encode_wide()
            .chain(Some(0))
            .collect();
        let bytes =
            unsafe { std::slice::from_raw_parts(val_w.as_ptr() as *const u8, val_w.len() * 2) };
        unsafe { RegSetValueExW(hkey, PCWSTR(name_w.as_ptr()), Some(0), REG_SZ, Some(bytes)) }
    } else {
        unsafe { RegDeleteValueW(hkey, PCWSTR(name_w.as_ptr())) }
    };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    // ERROR_FILE_NOT_FOUND (2) when deleting an absent entry is a clean no-op.
    if op_res.0 != 0 && !(op_res.0 == 2 && !enabled) {
        return Err(format!(
            "ERR_IO: failed to update Run registry key (code {})",
            op_res.0
        ));
    }
    Ok(host_status(data_dir, run_mode))
}

#[cfg(not(windows))]
pub fn set_autostart(
    _data_dir: &Path,
    _run_mode: &str,
    _enabled: bool,
) -> Result<HostStatus, String> {
    Err("ERR_UNSUPPORTED_PLATFORM: Windows startup registration requires Windows".to_owned())
}
