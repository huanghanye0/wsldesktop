//! Windows Lxss registry metadata reading and updates.

/// Registry entry under `HKCU\Software\Microsoft\Windows\CurrentVersion\Lxss`.
#[derive(Debug, Clone, Default)]
pub struct LxssRegistryEntry {
    /// Subkey GUID name.
    pub registry_id: String,
    /// `DistributionName` value.
    pub name: String,
    /// `BasePath` value.
    pub base_path: Option<String>,
    /// `VhdFileName` value (defaults to `ext4.vhdx` when version 2).
    pub vhd_file_name: Option<String>,
    /// `DefaultUid` value.
    pub default_uid: Option<u32>,
    /// `Flags` value.
    pub flags: Option<u32>,
    /// `Flavor` value.
    pub flavor: Option<String>,
    /// `OsVersion` value.
    pub os_version: Option<String>,
    /// `Version` value.
    pub version: Option<u32>,
}

pub fn read_lxss_registry() -> Vec<LxssRegistryEntry> {
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegCloseKey,
        RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
    };
    use windows::core::{PCWSTR, PWSTR, w};

    fn read_sz(hkey: HKEY, name: &str) -> Option<String> {
        use std::os::windows::ffi::OsStrExt;
        let name_w: Vec<u16> = std::ffi::OsStr::new(name)
            .encode_wide()
            .chain(Some(0))
            .collect();
        let mut size = 0u32;
        let status = unsafe {
            RegGetValueW(
                hkey,
                None,
                PCWSTR(name_w.as_ptr()),
                RRF_RT_REG_SZ,
                None,
                None,
                Some(&mut size),
            )
        };
        if status.0 != 0 || size == 0 {
            return None;
        }
        let mut buf = vec![0u16; (size as usize).div_ceil(2)];
        let status = unsafe {
            RegGetValueW(
                hkey,
                None,
                PCWSTR(name_w.as_ptr()),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr() as *mut _),
                Some(&mut size),
            )
        };
        if status.0 != 0 {
            return None;
        }
        let chars = (size as usize / 2).saturating_sub(1);
        Some(String::from_utf16_lossy(&buf[..chars]))
    }

    fn read_dword(hkey: HKEY, name: &str) -> Option<u32> {
        use std::os::windows::ffi::OsStrExt;
        let name_w: Vec<u16> = std::ffi::OsStr::new(name)
            .encode_wide()
            .chain(Some(0))
            .collect();
        let mut val = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        let status = unsafe {
            RegGetValueW(
                hkey,
                None,
                PCWSTR(name_w.as_ptr()),
                RRF_RT_REG_DWORD,
                None,
                Some(&mut val as *mut _ as *mut _),
                Some(&mut size),
            )
        };
        (status.0 == 0).then_some(val)
    }

    let mut root = HKEY::default();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Lxss"),
            Some(0),
            KEY_READ,
            &mut root,
        )
    };
    if status.0 != 0 {
        return Vec::new();
    }

    let mut entries = Vec::new();
    let mut idx = 0u32;
    loop {
        let mut name_buf = [0u16; 256];
        let mut name_len = name_buf.len() as u32;
        let enum_status = unsafe {
            RegEnumKeyExW(
                root,
                idx,
                Some(PWSTR(name_buf.as_mut_ptr())),
                &mut name_len,
                None,
                None,
                None,
                None,
            )
        };
        idx += 1;
        if enum_status.0 != 0 {
            break;
        }
        let subkey = String::from_utf16_lossy(&name_buf[..name_len as usize]);
        let mut sub_hkey = HKEY::default();
        let mut sub_w: Vec<u16> = subkey.encode_utf16().chain(Some(0)).collect();
        if unsafe {
            RegOpenKeyExW(
                root,
                PCWSTR(sub_w.as_mut_ptr()),
                Some(0),
                KEY_READ,
                &mut sub_hkey,
            )
        }
        .0 != 0
        {
            continue;
        }
        let name = read_sz(sub_hkey, "DistributionName").unwrap_or_default();
        let entry = LxssRegistryEntry {
            registry_id: subkey,
            name,
            base_path: read_sz(sub_hkey, "BasePath")
                .map(|s| s.strip_prefix(r"\\?\").unwrap_or(&s).to_owned()),
            vhd_file_name: read_sz(sub_hkey, "VhdFileName"),
            default_uid: read_dword(sub_hkey, "DefaultUid"),
            flags: read_dword(sub_hkey, "Flags"),
            flavor: read_sz(sub_hkey, "Flavor"),
            os_version: read_sz(sub_hkey, "OsVersion"),
            version: read_dword(sub_hkey, "Version"),
        };
        unsafe {
            let _ = RegCloseKey(sub_hkey);
        }
        if !entry.name.is_empty() {
            entries.push(entry);
        }
    }
    unsafe {
        let _ = RegCloseKey(root);
    }
    entries
}

/// Non-Windows empty registry stub.
#[cfg(not(windows))]
pub fn read_lxss_registry() -> Vec<LxssRegistryEntry> {
    Vec::new()
}

/// Updates `DefaultUid` and `Flags` on a cloned or migrated distro in registry.
#[cfg(windows)]
pub(super) fn write_lxss_metadata(
    name: &str,
    default_uid: Option<u32>,
    flags: Option<u32>,
) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_DWORD, RegCloseKey, RegOpenKeyExW,
        RegSetValueExW,
    };
    use windows::core::PCWSTR;

    let Some(entry) = read_lxss_registry()
        .into_iter()
        .find(|e| e.name.eq_ignore_ascii_case(name))
    else {
        return Err(format!(
            "ERR_NOT_FOUND: distro `{name}` is not registered while restoring metadata"
        ));
    };
    let path = format!(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Lxss\\{}",
        entry.registry_id
    );
    let path_w: Vec<u16> = std::ffi::OsStr::new(&path)
        .encode_wide()
        .chain(Some(0))
        .collect();
    let mut hkey = HKEY::default();
    let open = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(path_w.as_ptr()),
            Some(0),
            KEY_SET_VALUE,
            &mut hkey,
        )
    };
    if open.0 != 0 {
        return Err(format!(
            "ERR_IO: failed to open Lxss registry key for `{name}` (code {})",
            open.0
        ));
    }
    let mut result = Ok(());
    if let Some(uid) = default_uid {
        let k: Vec<u16> = std::ffi::OsStr::new("DefaultUid")
            .encode_wide()
            .chain(Some(0))
            .collect();
        let bytes = uid.to_le_bytes();
        let status =
            unsafe { RegSetValueExW(hkey, PCWSTR(k.as_ptr()), Some(0), REG_DWORD, Some(&bytes)) };
        if status.0 != 0 {
            result = Err(format!(
                "ERR_IO: failed to write DefaultUid for `{name}` (code {})",
                status.0
            ));
        }
    }
    if result.is_ok()
        && let Some(fl) = flags
    {
        let k: Vec<u16> = std::ffi::OsStr::new("Flags")
            .encode_wide()
            .chain(Some(0))
            .collect();
        let bytes = fl.to_le_bytes();
        let status =
            unsafe { RegSetValueExW(hkey, PCWSTR(k.as_ptr()), Some(0), REG_DWORD, Some(&bytes)) };
        if status.0 != 0 {
            result = Err(format!(
                "ERR_IO: failed to write Flags for `{name}` (code {})",
                status.0
            ));
        }
    }
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    result
}

#[cfg(not(windows))]
pub(super) fn write_lxss_metadata(
    _name: &str,
    _default_uid: Option<u32>,
    _flags: Option<u32>,
) -> Result<(), String> {
    Err("ERR_UNSUPPORTED_PLATFORM: registry metadata requires Windows".to_owned())
}
