use crate::{
    command::windows::{
        RegistryKey, compressed_file_size, decode_utf16_nul, eq_utf16_ascii_lower, wide, wide_str,
        win32_err,
    },
    invalid_id, invalid_path, read_io,
};
use std::{
    fs::OpenOptions,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::{
            ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER, ERROR_NO_MORE_ITEMS,
            ERROR_PATH_NOT_FOUND, GetLastError, WIN32_ERROR,
        },
        Storage::FileSystem::{
            FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SPARSE_FILE,
            FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileAttributesW,
            INVALID_FILE_ATTRIBUTES, QueryDosDeviceW,
        },
        System::{
            Registry::{
                HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_DWORD, REG_ROUTINE_FLAGS,
                REG_SAM_FLAGS, RRF_RT_REG_DWORD, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
                RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
            },
            SystemInformation::GetSystemDirectoryW,
        },
    },
    core::{PCWSTR, PWSTR, w},
};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind, IoOperation},
    ports::{DiskMetadataPort, RegistryDistro, RegistryPort},
    virtual_disk::{DiskAllocation, parse_virtual_disk},
    wsl::DiskObservation,
};

pub struct NativeLxssRegistry;
impl RegistryPort for NativeLxssRegistry {
    fn restore_clone_metadata(&self, name: &str, default_uid: u32, flags: u32) -> DomainResult<()> {
        if flags & !7 != 0 {
            return Err(invalid_id("clone flags"));
        }
        let distro = self
            .list_wsl_distros()?
            .into_iter()
            .find(|distro| distro.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| invalid_id(name))?;
        self.restore_migration_metadata(&distro, Some(default_uid), flags)
    }
    fn restore_migration_metadata(
        &self,
        expected: &RegistryDistro,
        default_uid: Option<u32>,
        flags: u32,
    ) -> DomainResult<()> {
        if flags & !7 != 0 {
            return Err(invalid_id("migration flags"));
        }
        let distro = self
            .list_wsl_distros()?
            .into_iter()
            .find(|distro| {
                distro.id == expected.id
                    && distro.name.eq_ignore_ascii_case(&expected.name)
                    && distro.base_path == expected.base_path
            })
            .ok_or_else(|| invalid_id(&expected.name))?;
        let path = wide_str(&format!(
            r"Software\Microsoft\Windows\CurrentVersion\Lxss\{}",
            distro.id
        ));
        let key = open_key(
            HKEY_CURRENT_USER,
            PCWSTR(path.as_ptr()),
            KEY_READ | KEY_SET_VALUE,
            false,
        )?
        .ok_or_else(|| DomainError::new(ErrorKind::CommandFailed))?;
        if let Some(default_uid) = default_uid {
            set_dword(key.0, w!("DefaultUid"), default_uid)?;
        }
        set_dword(key.0, w!("Flags"), (distro.flags & !7) | flags)
    }
    fn list_wsl_distros(&self) -> DomainResult<Vec<RegistryDistro>> {
        let Some(root) = open_key(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Lxss"),
            KEY_READ,
            true,
        )?
        else {
            return Ok(Vec::new());
        };
        let default_id = string_value(root.0, "DefaultDistribution")?;
        let mut rows = Vec::new();
        for ix in 0.. {
            let mut name = [0u16; 256];
            let mut length = name.len() as u32;
            let status = unsafe {
                RegEnumKeyExW(
                    root.0,
                    ix,
                    Some(PWSTR(name.as_mut_ptr())),
                    &mut length,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if status == ERROR_NO_MORE_ITEMS {
                break;
            }
            status.ok().map_err(registry_error)?;
            let id = String::from_utf16(&name[..length as usize])
                .map_err(|_| DomainError::new(ErrorKind::SerializationFailed))?;
            if !id.starts_with('{') || !id.ends_with('}') {
                continue;
            }
            let key_name = wide_str(&id);
            let Some(key) = open_key(root.0, PCWSTR(key_name.as_ptr()), KEY_READ, true)? else {
                continue;
            };
            let (Some(name), Some(base)) = (
                string_value(key.0, "DistributionName")?,
                string_value(key.0, "BasePath")?,
            ) else {
                continue;
            };
            let mut row = RegistryDistro::new(&id, name, base);
            row.flags = dword_value(key.0, "Flags")?.unwrap_or(0);
            row.default_uid = dword_value(key.0, "DefaultUid")?.unwrap_or(0);
            row.vhd_file_name = string_value(key.0, "VhdFileName")?;
            row.flavor = string_value(key.0, "Flavor")?;
            row.os_version = string_value(key.0, "OsVersion")?;
            row.is_default = default_id
                .as_ref()
                .is_some_and(|default| default.eq_ignore_ascii_case(&id));
            rows.push(row);
        }
        Ok(rows)
    }
}

fn open_key(
    parent: HKEY,
    subkey: PCWSTR,
    access: REG_SAM_FLAGS,
    allow_missing: bool,
) -> DomainResult<Option<RegistryKey>> {
    let mut handle = HKEY::default();
    let status = unsafe { RegOpenKeyExW(parent, subkey, None, access, &mut handle) };
    if allow_missing && status == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    status.ok().map_err(registry_error)?;
    Ok(Some(RegistryKey(handle)))
}

fn set_dword(key: HKEY, name: PCWSTR, value: u32) -> DomainResult<()> {
    unsafe { RegSetValueExW(key, name, None, REG_DWORD, Some(&value.to_le_bytes())) }
        .ok()
        .map_err(registry_error)
}

fn value(key: HKEY, name: &str, flags: REG_ROUTINE_FLAGS) -> DomainResult<Option<Vec<u16>>> {
    let name = wide_str(name);
    let mut size = 0;
    let query = |buf: Option<*mut std::ffi::c_void>, size: &mut u32| unsafe {
        RegGetValueW(
            key,
            PCWSTR::null(),
            PCWSTR(name.as_ptr()),
            flags,
            None,
            buf,
            Some(size),
        )
    };
    let status = query(None, &mut size);
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    status.ok().map_err(registry_error)?;
    if size > 65_536 {
        return Err(DomainError::new(ErrorKind::SerializationFailed));
    }
    let mut words = vec![0u16; (size as usize).div_ceil(2)];
    query(Some(words.as_mut_ptr().cast()), &mut size)
        .ok()
        .map_err(registry_error)?;
    words.truncate((size as usize).div_ceil(2));
    Ok(Some(words))
}

fn string_value(key: HKEY, name: &str) -> DomainResult<Option<String>> {
    value(key, name, RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ)?
        .map(|words| {
            String::from_utf16(decode_utf16_nul(&words))
                .map_err(|_| DomainError::new(ErrorKind::SerializationFailed))
        })
        .transpose()
}

fn dword_value(key: HKEY, name: &str) -> DomainResult<Option<u32>> {
    value(key, name, RRF_RT_REG_DWORD)?
        .map(|words| {
            if words.len() != 2 {
                return Err(DomainError::new(ErrorKind::SerializationFailed));
            }
            Ok(u32::from(words[0]) | (u32::from(words[1]) << 16))
        })
        .transpose()
}

fn registry_error(error: windows::core::Error) -> DomainError {
    DomainError::new(ErrorKind::IoFailure {
        operation: IoOperation::Read,
        path: PathBuf::from(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Lxss"),
        code: Some(win32_err(error)),
    })
}

pub struct NativeDiskMetadata;
impl DiskMetadataPort for NativeDiskMetadata {
    fn inspect(&self, path: &Path) -> DiskObservation {
        let mut observation = DiskObservation::default();
        observation.error = inspect_disk(path, &mut observation).err();
        observation
    }
}

fn inspect_disk(path: &Path, observation: &mut DiskObservation) -> DomainResult<()> {
    validate_host_path(path)?;
    let name = wide(path.as_os_str()).map_err(|_| invalid_path(path))?;
    let attributes = unsafe { GetFileAttributesW(PCWSTR(name.as_ptr())) };
    if attributes == INVALID_FILE_ATTRIBUTES {
        let error = unsafe { GetLastError() };
        observation.path_exists = [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND]
            .contains(&error)
            .then_some(false);
        return Err(file_error(path, error));
    }
    observation.path_exists = Some(true);
    if attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0 {
        return Ok(());
    }
    observation.is_sparse = attributes & FILE_ATTRIBUTE_SPARSE_FILE.0 != 0;
    observation.allocated_bytes =
        Some(compressed_file_size(&name).map_err(|error| file_error(path, error))?);
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0)
        .open(path)
        .map_err(|e| read_io(path, e))?;
    observation.logical_bytes = Some(file.metadata().map_err(|e| read_io(path, e))?.len());
    let info = parse_virtual_disk(&mut file).map_err(|e| read_io(path, e))?;
    observation.capacity_bytes = Some(info.capacity_bytes());
    observation.is_fixed = info.allocation() == DiskAllocation::Fixed;
    Ok(())
}

pub(crate) fn validate_host_path(path: &Path) -> DomainResult<()> {
    use std::path::{Component, Prefix};
    let invalid = || invalid_path(path);
    if !path.has_root() {
        return Err(invalid());
    }
    let drive = match path.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => drive,
            _ => return Err(invalid()),
        },
        _ => return Err(invalid()),
    };
    let device_name = [u16::from(drive), u16::from(b':'), 0u16];
    let mut stack_target = [0u16; 256];
    let mut heap_target = Vec::new();
    let target_slice: &[u16] = {
        let length =
            unsafe { QueryDosDeviceW(PCWSTR(device_name.as_ptr()), Some(&mut stack_target)) };
        if length != 0 {
            decode_utf16_nul(&stack_target[..length as usize])
        } else {
            let error = unsafe { GetLastError() };
            if error != ERROR_INSUFFICIENT_BUFFER {
                return Err(file_error(path, error));
            }
            heap_target.resize(32_768, 0u16);
            let length =
                unsafe { QueryDosDeviceW(PCWSTR(device_name.as_ptr()), Some(&mut heap_target)) };
            if length == 0 {
                return Err(file_error(path, unsafe { GetLastError() }));
            }
            decode_utf16_nul(&heap_target[..length as usize])
        }
    };
    const HARDDISK_PREFIX: &[u8] = br"\device\harddiskvolume";
    if target_slice.len() < HARDDISK_PREFIX.len()
        || !eq_utf16_ascii_lower(&target_slice[..HARDDISK_PREFIX.len()], HARDDISK_PREFIX)
    {
        return Err(invalid());
    }
    let mut wide_prefix = Vec::with_capacity(path.as_os_str().len() + 2);
    for (component_index, component) in path.components().enumerate() {
        if matches!(component, Component::ParentDir) {
            return Err(invalid());
        }
        let needs_sep = !wide_prefix.is_empty()
            && !matches!(component, Component::Prefix(_) | Component::RootDir)
            && !matches!(wide_prefix.last().copied(), Some(0x5c | 0x2f));
        if needs_sep {
            wide_prefix.push(u16::from(b'\\'));
        }
        for unit in component.as_os_str().encode_wide() {
            if unit == 0 {
                return Err(invalid());
            }
            wide_prefix.push(unit);
        }
        if matches!(component, Component::Prefix(_)) {
            continue;
        }
        wide_prefix.push(0);
        let attributes = unsafe { GetFileAttributesW(PCWSTR(wide_prefix.as_ptr())) };
        wide_prefix.pop();
        if attributes == INVALID_FILE_ATTRIBUTES {
            let error = unsafe { GetLastError() };
            if [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND].contains(&error) {
                return Ok(());
            }
            let prefix: PathBuf = path.components().take(component_index + 1).collect();
            return Err(file_error(&prefix, error));
        }
        if attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err(invalid());
        }
    }
    Ok(())
}

fn file_error(path: &Path, error: WIN32_ERROR) -> DomainError {
    read_io(path, std::io::Error::from_raw_os_error(error.0 as i32))
}

pub(super) fn wsl_executable() -> DomainResult<PathBuf> {
    Ok(system_directory()?.join("wsl.exe"))
}

pub(crate) fn system_directory() -> DomainResult<PathBuf> {
    let mut buffer = vec![0u16; 32_768];
    let length = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
    if length == 0 || length >= buffer.len() {
        return Err(file_error(Path::new("System32"), unsafe { GetLastError() }));
    }
    let directory = String::from_utf16(&buffer[..length])
        .map_err(|_| DomainError::new(ErrorKind::SerializationFailed))?;
    Ok(PathBuf::from(directory))
}
