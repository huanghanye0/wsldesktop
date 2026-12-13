use crate::support::TestDir;
use std::fs;
use wsldesktop_adapters::startup::prepare_data_dir;
use wsldesktop_core::app_data_dir::{AppDataDir, AppDataDirOptions, AppDataSource};

fn portable_dir(dir: &TestDir) -> AppDataDir {
    AppDataDir::resolve(
        &AppDataDirOptions::new(dir.path(), dir.join("local")).with_portable_flag(true),
    )
    .unwrap()
}

#[test]
fn portable_preparation_proves_writability_and_leaves_no_probe_or_standard_data() {
    let dir = TestDir::new("startup");
    let root = portable_dir(&dir);
    prepare_data_dir(&root).unwrap();
    assert_eq!(root.source(), AppDataSource::Portable);
    assert_eq!(root.path(), dir.join("data"));
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    assert!(!dir.join("local").exists());
}

#[test]
fn a_portable_data_path_that_is_a_file_never_falls_back() {
    let dir = TestDir::new("startup");
    dir.write("data", "keep");
    let root = portable_dir(&dir);
    assert!(prepare_data_dir(&root).is_err());
    assert_eq!(fs::read(root.path()).unwrap(), b"keep");
    assert!(!dir.join("local").exists());
}

#[cfg(windows)]
mod win {
    use super::portable_dir;
    use crate::support::{TestDir, assert_protected_dacl, create_dir_junction};
    use std::{
        fs,
        os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
        path::{Path, PathBuf},
    };
    use windows::{
        Win32::{
            Foundation::{HANDLE, HLOCAL, LocalFree},
            Security::{
                Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW,
                DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION,
                PSECURITY_DESCRIPTOR, SetFileSecurityW,
            },
            Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, READ_CONTROL},
        },
        core::PCWSTR,
    };
    use wsldesktop_adapters::{
        elevated::{
            ElevatedAction, dispatch_elevated_helper, prepare_elevated_ipc, validate_elevated_ipc,
        },
        startup::prepare_data_dir,
    };
    use wsldesktop_core::{app_data_dir::ElevatedIpcDir, error::ErrorKind};

    fn set_access(path: &Path, sddl: &str) {
        let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        let sddl: Vec<_> = sddl.encode_utf16().chain([0]).collect();
        let mut desc = PSECURITY_DESCRIPTOR::default();
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl.as_ptr()),
                1,
                &mut desc,
                None,
            )
            .unwrap();
            let res = SetFileSecurityW(
                PCWSTR(path.as_ptr()),
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                desc,
            )
            .ok();
            let _ = LocalFree(Some(HLOCAL(desc.0)));
            res.unwrap();
        }
    }

    fn new_ipc() -> (TestDir, ElevatedIpcDir) {
        let dir = TestDir::new("ipc");
        let ipc = ElevatedIpcDir::new(dir.path()).unwrap();
        (dir, ipc)
    }

    struct DenyWrites(PathBuf);
    impl Drop for DenyWrites {
        fn drop(&mut self) {
            set_access(&self.0, "D:P(A;;FA;;;OW)");
        }
    }

    #[test]
    fn an_existing_portable_directory_with_a_write_denial_is_rejected_without_fallback() {
        let dir = TestDir::new("startup");
        let root = portable_dir(&dir);
        fs::create_dir(root.path()).unwrap();
        let denial = DenyWrites(root.path().to_owned());
        set_access(root.path(), "D:P(D;;GW;;;WD)(A;;FA;;;OW)");
        assert!(fs::write(root.path().join("ordinary-write"), b"blocked").is_err());
        assert!(prepare_data_dir(&root).is_err());
        assert!(!dir.join("local").exists());
        drop(denial);
    }

    #[test]
    fn elevated_protocol_accepts_only_typed_actions_and_rejects_extra_arguments() {
        for bad in [
            r#"{"RunCommand":{"command":"cmd.exe"}}"#,
            r#"{"OptimizeVhdCompact":{"vhdx_path":"C:\\disk.vhdx","command":"cmd.exe"}}"#,
        ] {
            assert!(serde_json::from_str::<ElevatedAction>(bad).is_err());
        }
        assert_eq!(
            serde_json::from_str::<ElevatedAction>(r#""WslUpdate""#).unwrap(),
            ElevatedAction::WslUpdate
        );
        for args in [
            ["--elevated-helper", "--ipc-id", "../request"].as_slice(),
            [
                "--elevated-helper",
                "--ipc-id",
                "00000000000000000000000000000000",
                "cmd.exe",
            ]
            .as_slice(),
        ] {
            let owned: Vec<std::ffi::OsString> = args.iter().map(Into::into).collect();
            assert!(dispatch_elevated_helper(&owned).is_err());
        }
    }

    #[test]
    fn ipc_validation_accepts_real_directories_and_rejects_junctions() {
        let (dir, ipc) = new_ipc();
        fs::create_dir_all(ipc.path()).unwrap();
        validate_elevated_ipc(&ipc).unwrap();
        fs::remove_dir(ipc.path()).unwrap();
        let target = dir.join("target");
        fs::create_dir(&target).unwrap();
        create_dir_junction(ipc.path(), &target);
        assert!(matches!(
            validate_elevated_ipc(&ipc).unwrap_err().kind(),
            ErrorKind::InvalidPath { .. }
        ));
        fs::remove_dir(ipc.path()).unwrap();
    }

    #[test]
    fn ipc_validation_rejects_a_reparse_point_at_a_request_file_path() {
        let (dir, ipc) = new_ipc();
        fs::create_dir_all(ipc.path()).unwrap();
        let target = dir.join("target");
        fs::create_dir(&target).unwrap();
        let request = ipc.path().join("blocked.request.json");
        create_dir_junction(&request, &target);
        assert!(validate_elevated_ipc(&ipc).is_err());
        fs::remove_dir(request).unwrap();
    }

    #[test]
    fn ipc_preparation_creates_a_protected_user_directory() {
        let (_dir, ipc) = new_ipc();
        prepare_elevated_ipc(&ipc).unwrap();
        validate_elevated_ipc(&ipc).unwrap();
        let file = fs::OpenOptions::new()
            .read(true)
            .access_mode(READ_CONTROL.0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
            .open(ipc.path())
            .unwrap();
        assert_protected_dacl(HANDLE(file.as_raw_handle()), true, false);
    }
}
