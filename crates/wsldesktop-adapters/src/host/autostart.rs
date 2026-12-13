use crate::{
    command::windows::{RegistryKey, wide_str},
    invalid_path, read_io,
};
use std::{
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR},
        System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_ROUTINE_FLAGS,
            REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegCreateKeyExW, RegDeleteValueW,
            RegGetValueW, RegOpenKeyExW, RegSetValueExW,
        },
    },
    core::{PCWSTR, w},
};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind, IoOperation},
    telemetry::{AppAutostartRegistration, AppAutostartStatus},
};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

pub(super) fn status() -> DomainResult<AppAutostartStatus> {
    status_at(RUN, APPROVED)
}

pub(super) fn registration(repair: bool) -> DomainResult<AppAutostartRegistration> {
    let executable =
        std::env::current_exe().map_err(|_| DomainError::new(ErrorKind::CommandFailed))?;
    registration_at(&executable, RUN, APPROVED, repair)
}

fn registration_at(
    executable: &Path,
    run: &str,
    approved: &str,
    repair: bool,
) -> DomainResult<AppAutostartRegistration> {
    let status = status_at(run, approved)?;
    let Some(bytes) = read(run, RRF_RT_REG_SZ)? else {
        return Ok(AppAutostartRegistration::new(status));
    };
    let Some(registered) = executable_from_command(&bytes) else {
        return Ok(AppAutostartRegistration::new(AppAutostartStatus::Unknown));
    };
    let same = registered == executable
        || std::fs::canonicalize(&registered)
            .ok()
            .zip(std::fs::canonicalize(executable).ok())
            .is_some_and(|(a, b)| a == b);
    if same {
        return Ok(AppAutostartRegistration::new(status));
    }
    let missing = match std::fs::metadata(&registered) {
        Ok(_) => false,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
        Err(error) => return Err(read_io(&registered, error)),
    };
    if repair && missing && status == AppAutostartStatus::Enabled {
        if read(run, RRF_RT_REG_SZ)?.as_ref() != Some(&bytes)
            || status_at(run, approved)? != AppAutostartStatus::Enabled
        {
            return registration_at(executable, run, approved, false);
        }
        set_at(true, executable, run, approved)?;
        return Ok(AppAutostartRegistration::new(status));
    }
    Ok(AppAutostartRegistration::new(status).with_other_executable(registered))
}

fn executable_from_command(bytes: &[u8]) -> Option<PathBuf> {
    if !bytes.len().is_multiple_of(2) || bytes.len() > 522 {
        return None;
    }
    let units: Vec<_> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    let suffix: Vec<_> = "\" --autostart\0".encode_utf16().collect();
    let path = units
        .strip_prefix(&[b'"' as u16])?
        .strip_suffix(suffix.as_slice())?;
    if path.is_empty() || path.contains(&0) || path.contains(&(b'"' as u16)) {
        return None;
    }
    let path = PathBuf::from(std::ffi::OsString::from_wide(path));
    path.is_absolute().then_some(path)
}

pub(super) fn set(enabled: bool) -> DomainResult<()> {
    let executable =
        std::env::current_exe().map_err(|error| read_io(Path::new("WSLDesktop"), error))?;
    set_at(enabled, &executable, RUN, APPROVED)
}

fn set_at(enabled: bool, executable: &Path, run: &str, approved: &str) -> DomainResult<()> {
    let path = wide_str(run);
    let mut handle = HKEY::default();
    if enabled {
        let command = command(executable)?;
        let result = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(path.as_ptr()),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut handle,
                None,
            )
        };
        check(result, run, IoOperation::Write)?;
        let key = RegistryKey(handle);
        check(
            unsafe { RegSetValueExW(key.0, w!("WSLDesktop"), None, REG_SZ, Some(&command)) },
            run,
            IoOperation::Write,
        )?;
    } else {
        let result = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(path.as_ptr()),
                None,
                KEY_SET_VALUE,
                &mut handle,
            )
        };
        if missing(result) {
            return Ok(());
        }
        check(result, run, IoOperation::Write)?;
        let key = RegistryKey(handle);
        let result = unsafe { RegDeleteValueW(key.0, w!("WSLDesktop")) };
        if !missing(result) {
            check(result, run, IoOperation::Write)?;
        }
    }
    status_at(run, approved).map(|_| ())
}

fn status_at(run: &str, approved: &str) -> DomainResult<AppAutostartStatus> {
    let Some(command) = read(run, RRF_RT_REG_SZ)? else {
        return Ok(AppAutostartStatus::NotRegistered);
    };
    if command.len() < 4 || command.len() % 2 != 0 {
        return Ok(AppAutostartStatus::Unknown);
    }
    let Some(bytes) = read(approved, RRF_RT_REG_BINARY)? else {
        return Ok(AppAutostartStatus::Enabled);
    };
    if bytes.len() < 4 {
        return Ok(AppAutostartStatus::Unknown);
    }
    Ok(match u32::from_le_bytes(bytes[..4].try_into().unwrap()) {
        0 | 2 => AppAutostartStatus::Enabled,
        3 => AppAutostartStatus::Disabled,
        _ => AppAutostartStatus::Unknown,
    })
}

fn read(path: &str, kind: REG_ROUTINE_FLAGS) -> DomainResult<Option<Vec<u8>>> {
    let path_wide = wide_str(path);
    let mut length = 0;
    let query = |buf: Option<*mut std::ffi::c_void>, len: &mut u32| unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(path_wide.as_ptr()),
            w!("WSLDesktop"),
            kind,
            None,
            buf,
            Some(len),
        )
    };
    let result = query(None, &mut length);
    if missing(result) {
        return Ok(None);
    }
    check(result, path, IoOperation::Read)?;
    if length > 4096 {
        return Err(DomainError::new(ErrorKind::SerializationFailed));
    }
    let mut bytes = vec![0u8; length as usize];
    let result = query(Some(bytes.as_mut_ptr().cast()), &mut length);
    if missing(result) {
        return Ok(None);
    }
    check(result, path, IoOperation::Read)?;
    bytes.truncate(length as usize);
    Ok(Some(bytes))
}

fn command(executable: &Path) -> DomainResult<Vec<u8>> {
    crate::wsl::validate_host_path(executable)?;
    let path: Vec<_> = executable.as_os_str().encode_wide().collect();
    if path.contains(&0) || path.contains(&(b'"' as u16)) {
        return Err(invalid_path(executable));
    }
    let wide: Vec<_> = std::iter::once(b'"' as u16)
        .chain(path)
        .chain("\" --autostart".encode_utf16())
        .chain(std::iter::once(0))
        .collect();
    if wide.len() > 261 {
        return Err(DomainError::new(ErrorKind::AppAutostartCommandTooLong));
    }
    Ok(wide.into_iter().flat_map(u16::to_le_bytes).collect())
}

fn missing(result: WIN32_ERROR) -> bool {
    result == ERROR_FILE_NOT_FOUND || result == ERROR_PATH_NOT_FOUND
}

fn check(result: WIN32_ERROR, path: &str, operation: IoOperation) -> DomainResult<()> {
    if result == ERROR_SUCCESS {
        return Ok(());
    }
    Err(DomainError::new(ErrorKind::IoFailure {
        operation,
        path: PathBuf::from(format!(r"HKCU\{path}\WSLDesktop")),
        code: Some(result.0 as i32),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Registry::{REG_BINARY, REG_VALUE_TYPE, RegDeleteTreeW};

    struct TestKeys {
        root: String,
        run: String,
        approved: String,
    }
    impl TestKeys {
        fn new() -> Self {
            static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let root = format!(
                r"Software\WSLDesktop.Tests\AutoStart\{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            );
            Self {
                run: format!(r"{root}\Run"),
                approved: format!(r"{root}\Approved"),
                root,
            }
        }
        fn set(&self, enabled: bool, executable: &Path) -> DomainResult<()> {
            set_at(enabled, executable, &self.run, &self.approved)
        }
        fn status(&self) -> AppAutostartStatus {
            status_at(&self.run, &self.approved).unwrap()
        }
        fn registration(&self, executable: &Path, repair: bool) -> AppAutostartRegistration {
            registration_at(executable, &self.run, &self.approved, repair).unwrap()
        }
        fn read_run(&self) -> Vec<u8> {
            read(&self.run, RRF_RT_REG_SZ).unwrap().unwrap()
        }
    }
    impl Drop for TestKeys {
        fn drop(&mut self) {
            assert!(self.root.starts_with(&format!(
                r"Software\WSLDesktop.Tests\AutoStart\{}-",
                std::process::id()
            )));
            let root = wide_str(&self.root);
            let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(root.as_ptr())) };
        }
    }

    fn write(path: &str, name: &str, kind: REG_VALUE_TYPE, bytes: &[u8]) {
        let (path, name) = (wide_str(path), wide_str(name));
        let mut handle = HKEY::default();
        assert_eq!(
            unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    PCWSTR(path.as_ptr()),
                    None,
                    PCWSTR::null(),
                    REG_OPTION_NON_VOLATILE,
                    KEY_SET_VALUE,
                    None,
                    &mut handle,
                    None,
                )
            },
            ERROR_SUCCESS
        );
        let key = RegistryKey(handle);
        assert_eq!(
            unsafe { RegSetValueExW(key.0, PCWSTR(name.as_ptr()), None, kind, Some(bytes)) },
            ERROR_SUCCESS
        );
    }

    #[test]
    fn startup_reconciles_only_an_enabled_missing_executable_and_preserves_an_existing_owner() {
        let keys = TestKeys::new();
        let current = std::env::current_exe().unwrap();
        let old = std::env::temp_dir().join(format!(
            "wsldesktop-autostart-owner-{}-{}.exe",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        keys.set(true, &old).unwrap();
        assert_eq!(
            keys.registration(&current, false).other_executable(),
            Some(old.as_path())
        );
        assert_eq!(keys.read_run(), command(&old).unwrap());
        assert!(
            keys.registration(&current, true)
                .other_executable()
                .is_none()
        );
        assert_eq!(keys.read_run(), command(&current).unwrap());
        keys.set(true, &old).unwrap();
        std::fs::write(&old, b"old executable placeholder").unwrap();
        assert_eq!(
            keys.registration(&current, true).other_executable(),
            Some(old.as_path())
        );
        assert_eq!(keys.read_run(), command(&old).unwrap());
        std::fs::remove_file(&old).unwrap();
        write(&keys.approved, "WSLDesktop", REG_BINARY, &[3, 0, 0, 0]);
        assert_eq!(
            keys.registration(&current, true).status(),
            AppAutostartStatus::Disabled
        );
        assert_eq!(keys.read_run(), command(&old).unwrap());
    }

    #[test]
    fn registration_quotes_unicode_paths_and_removes_only_its_own_value() {
        let keys = TestKeys::new();
        let neighbor: Vec<_> = "keep\0".encode_utf16().flat_map(u16::to_le_bytes).collect();
        write(&keys.run, "Neighbor", REG_SZ, &neighbor);
        assert_eq!(keys.status(), AppAutostartStatus::NotRegistered);
        keys.set(true, Path::new(r"C:\应用 folder\WSLDesktop.exe"))
            .unwrap();
        let expected: Vec<_> = "\"C:\\应用 folder\\WSLDesktop.exe\" --autostart\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(keys.read_run(), expected);
        assert_eq!(keys.status(), AppAutostartStatus::Enabled);
        keys.set(false, Path::new(r"C:\ignored.exe")).unwrap();
        assert_eq!(keys.status(), AppAutostartStatus::NotRegistered);
        let path = wide_str(&keys.run);
        let mut bytes = [0u8; 10];
        let mut length = bytes.len() as u32;
        assert_eq!(
            unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    PCWSTR(path.as_ptr()),
                    w!("Neighbor"),
                    RRF_RT_REG_SZ,
                    None,
                    Some(bytes.as_mut_ptr().cast()),
                    Some(&mut length),
                )
            },
            ERROR_SUCCESS
        );
        assert_eq!(bytes.as_slice(), neighbor);
        keys.set(false, Path::new(r"C:\ignored.exe")).unwrap();
    }

    #[test]
    fn registration_preserves_and_reports_the_system_disabled_state() {
        let keys = TestKeys::new();
        let disabled = [3u8, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8];
        write(&keys.approved, "WSLDesktop", REG_BINARY, &disabled);
        keys.set(true, Path::new(r"C:\WSLDesktop.exe")).unwrap();
        assert_eq!(keys.status(), AppAutostartStatus::Disabled);
        assert_eq!(
            read(&keys.approved, RRF_RT_REG_BINARY).unwrap().unwrap(),
            disabled
        );
    }

    #[test]
    fn malformed_and_unrecognized_approval_values_are_not_reported_as_enabled() {
        let keys = TestKeys::new();
        keys.set(true, Path::new(r"C:\WSLDesktop.exe")).unwrap();
        for bytes in [vec![3, 0], vec![9, 0, 0, 0]] {
            write(&keys.approved, "WSLDesktop", REG_BINARY, &bytes);
            assert_eq!(keys.status(), AppAutostartStatus::Unknown);
        }
        write(&keys.run, "WSLDesktop", REG_SZ, &[0, 0]);
        assert_eq!(keys.status(), AppAutostartStatus::Unknown);
    }

    #[test]
    fn invalid_commands_never_register_and_missing_keys_can_be_disabled() {
        let keys = TestKeys::new();
        for path in [r"relative.exe", r#"C:\bad"name.exe"#] {
            assert!(keys.set(true, Path::new(path)).is_err());
            assert_eq!(keys.status(), AppAutostartStatus::NotRegistered);
        }
        let long_path = format!("C:\\{}.exe", "a".repeat(260));
        assert_eq!(
            keys.set(true, Path::new(&long_path)).unwrap_err().kind(),
            &ErrorKind::AppAutostartCommandTooLong
        );
        assert_eq!(keys.status(), AppAutostartStatus::NotRegistered);
        keys.set(false, Path::new(r"C:\ignored.exe")).unwrap();
    }
}
