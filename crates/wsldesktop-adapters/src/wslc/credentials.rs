use crate::{read_bounded, read_io};
use std::{fs::File, path::Path};
use wsldesktop_core::{
    error::DomainResult,
    wslc::credentials::{
        CredentialStore, RegistryCredential, credential_store, parse_credential_index,
    },
};

pub(super) fn read_index(
    local: &Path,
    settings_file: Option<&Path>,
) -> DomainResult<Vec<RegistryCredential>> {
    let default_settings = local.join("wslc/settings.yaml");
    let settings = read_optional(settings_file.unwrap_or(&default_settings))?;
    match credential_store(&settings)? {
        CredentialStore::File => parse_credential_index(&read_optional(
            &local.join("wslc/registry-credentials.json"),
        )?),
        CredentialStore::WinCred => wincred(),
    }
}

fn read_optional(path: &Path) -> DomainResult<Vec<u8>> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(read_io(path, error)),
    };
    read_bounded(&mut file, 1024 * 1024, path)
}

#[cfg(not(windows))]
fn wincred() -> DomainResult<Vec<RegistryCredential>> {
    crate::unsupported()
}

#[cfg(windows)]
fn wincred() -> DomainResult<Vec<RegistryCredential>> {
    use windows::{
        Win32::{
            Foundation::ERROR_NOT_FOUND,
            Security::Credentials::{CREDENTIALW, CredEnumerateW, CredFree},
        },
        core::w,
    };
    use wsldesktop_core::error::{DomainError, ErrorKind};
    struct Credentials(*mut *mut CREDENTIALW);
    impl Drop for Credentials {
        fn drop(&mut self) {
            unsafe {
                CredFree(self.0.cast());
            }
        }
    }
    let (mut count, mut pointer) = (0, std::ptr::null_mut());
    if let Err(error) =
        unsafe { CredEnumerateW(w!("wslc-credential/*"), None, &mut count, &mut pointer) }
    {
        if crate::command::windows::win32_err(error) as u32 == ERROR_NOT_FOUND.0 {
            return Ok(Vec::new());
        }
        return Err(DomainError::new(ErrorKind::PermissionDenied));
    }
    if pointer.is_null() {
        return if count == 0 {
            Ok(Vec::new())
        } else {
            Err(DomainError::new(ErrorKind::SerializationFailed))
        };
    }
    let credentials = Credentials(pointer);
    let mut index = Vec::new();
    for pointer in unsafe { std::slice::from_raw_parts(credentials.0, count as usize) } {
        if pointer.is_null() {
            return Err(DomainError::new(ErrorKind::SerializationFailed));
        }
        if let Some(entry) = unsafe { metadata(&**pointer) }? {
            index.push(entry);
        }
    }
    index.sort_by(|left, right| left.server().cmp(right.server()));
    Ok(index)
}

#[cfg(windows)]
unsafe fn metadata(
    credential: &windows::Win32::Security::Credentials::CREDENTIALW,
) -> DomainResult<Option<RegistryCredential>> {
    use wsldesktop_core::error::{DomainError, ErrorKind};
    if credential.TargetName.is_null() {
        return Err(DomainError::new(ErrorKind::SerializationFailed));
    }
    let target = unsafe { credential.TargetName.to_string() }
        .map_err(|_| DomainError::new(ErrorKind::SerializationFailed))?;
    let Some(server) = target.strip_prefix("wslc-credential/") else {
        return Ok(None);
    };
    let username = if credential.UserName.is_null() {
        String::new()
    } else {
        unsafe { credential.UserName.to_string() }
            .map_err(|_| DomainError::new(ErrorKind::SerializationFailed))?
    };
    Ok(Some(RegistryCredential::new(server, username)))
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn wincred_metadata_never_reads_the_credential_blob() {
        use windows::{Win32::Security::Credentials::CREDENTIALW, core::PWSTR};
        let mut target: Vec<u16> = "wslc-credential/registry.example.test\0"
            .encode_utf16()
            .collect();
        let mut username: Vec<u16> = "developer\0".encode_utf16().collect();
        let credential = CREDENTIALW {
            TargetName: PWSTR(target.as_mut_ptr()),
            UserName: PWSTR(username.as_mut_ptr()),
            CredentialBlob: std::ptr::dangling_mut(),
            CredentialBlobSize: 1024,
            ..Default::default()
        };
        let entry = unsafe { super::metadata(&credential) }.unwrap().unwrap();
        assert_eq!(entry.server(), "registry.example.test");
        assert_eq!(entry.username(), "developer");
    }
}
