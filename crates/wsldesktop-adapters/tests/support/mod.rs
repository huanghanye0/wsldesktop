use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};
use wsldesktop_adapters::{wsl::NativeWslGateway, wslc::NativeWslcGateway};
use wsldesktop_core::{
    ports::{CancellationToken, CommandOutput, CommandRunner, CommandSpec, RegistryDistro},
    test_support::{FakeCommandRunner, FakeDiskMetadataPort, FakeRegistryPort},
};

pub const WSLC_VERSION: &[u8] =
    include_bytes!("../../../wsldesktop-core/fixtures/wslc/version.json");
pub const WSLC_SESSIONS: &[u8] =
    include_bytes!("../../../wsldesktop-core/fixtures/wslc/info-sessions.json");
pub const WSLC_STANDBY: &[u8] =
    include_bytes!("../../../wsldesktop-core/fixtures/wslc/info-standby.json");

pub struct TestDir(PathBuf);

impl TestDir {
    pub fn new(prefix: &str) -> Self {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "wsldesktop-{prefix}-{}-{stamp}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn join(&self, rel: impl AsRef<Path>) -> PathBuf {
        self.0.join(rel)
    }

    pub fn write(&self, rel: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        if self.0.starts_with(std::env::temp_dir()) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

pub fn ok_out(stdout: impl Into<Vec<u8>>) -> CommandOutput {
    CommandOutput::new(Some(0), stdout, Vec::new())
}

pub fn cmd_out(code: i32, stdout: impl Into<Vec<u8>>, stderr: impl Into<Vec<u8>>) -> CommandOutput {
    CommandOutput::new(Some(code), stdout, stderr)
}

pub fn push_ok(runner: &FakeCommandRunner, bodies: &[&[u8]]) {
    for body in bodies {
        runner.push_response(Ok(ok_out(*body)));
    }
}

pub fn args_of(command: &CommandSpec) -> Vec<String> {
    command
        .args()
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect()
}

pub fn cancelled() -> CancellationToken {
    let token = CancellationToken::default();
    token.cancel();
    token
}

pub fn wsl_gateway(
    runner: Arc<dyn CommandRunner>,
    registry: Vec<RegistryDistro>,
) -> NativeWslGateway {
    NativeWslGateway::new(
        runner,
        Arc::new(FakeRegistryPort::new(registry)),
        Arc::new(FakeDiskMetadataPort::default()),
        "wsl.exe",
    )
}

pub fn wslc_gateway(runner: Arc<dyn CommandRunner>) -> NativeWslcGateway {
    NativeWslcGateway::new(runner, Some("wslc.exe".into()), "<USER>")
}

pub fn wslc_runner(info: &[u8], stderr: &[u8]) -> Arc<FakeCommandRunner> {
    let runner = Arc::new(FakeCommandRunner::default());
    runner.push_response(Ok(ok_out(WSLC_VERSION)));
    runner.push_response(Ok(cmd_out(0, info, stderr)));
    runner
}

#[cfg(windows)]
pub fn create_sparse_file(path: &Path, len: u64) -> fs::File {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::HANDLE,
        System::{IO::DeviceIoControl, Ioctl::FSCTL_SET_SPARSE},
    };
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(path)
        .unwrap();
    let mut returned = 0;
    unsafe {
        DeviceIoControl(
            HANDLE(file.as_raw_handle()),
            FSCTL_SET_SPARSE,
            None,
            0,
            None,
            0,
            Some(&mut returned),
            None,
        )
    }
    .unwrap();
    file.set_len(len).unwrap();
    file.sync_all().unwrap();
    file
}

#[cfg(windows)]
pub fn create_reparse_junction(path: &Path, substitute: &[u16], print: &[u16]) {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT},
        System::{IO::DeviceIoControl, Ioctl::FSCTL_SET_REPARSE_POINT},
    };
    fs::create_dir(path).unwrap();
    let file = fs::OpenOptions::new()
        .write(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
        .unwrap();
    let (sub_len, prt_len) = (substitute.len() as u16 * 2, print.len() as u16 * 2);
    let mut buf = Vec::new();
    buf.extend_from_slice(&0xa0000003u32.to_le_bytes());
    buf.extend_from_slice(&(8 + sub_len + prt_len + 4).to_le_bytes());
    for word in [0u16, 0, sub_len, sub_len + 2, prt_len] {
        buf.extend_from_slice(&word.to_le_bytes());
    }
    for &word in substitute.iter().chain(&[0]).chain(print).chain(&[0]) {
        buf.extend_from_slice(&word.to_le_bytes());
    }
    let mut returned = 0;
    unsafe {
        DeviceIoControl(
            HANDLE(file.as_raw_handle()),
            FSCTL_SET_REPARSE_POINT,
            Some(buf.as_ptr().cast()),
            buf.len() as u32,
            None,
            0,
            Some(&mut returned),
            None,
        )
    }
    .unwrap();
}

#[cfg(windows)]
pub fn create_dir_junction(path: &Path, target: &Path) {
    use std::os::windows::ffi::OsStrExt;
    let print: Vec<_> = target.as_os_str().encode_wide().collect();
    let sub: Vec<_> = r"\??\"
        .encode_utf16()
        .chain(print.iter().copied())
        .collect();
    create_reparse_junction(path, &sub, &print);
}

#[cfg(windows)]
pub fn assert_protected_dacl(
    handle: windows::Win32::Foundation::HANDLE,
    is_file: bool,
    verify_single_user: bool,
) {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows::Win32::{
        Foundation::{HANDLE, HLOCAL, LocalFree},
        Security::{
            ACCESS_ALLOWED_ACE,
            Authorization::{GetSecurityInfo, SE_FILE_OBJECT, SE_KERNEL_OBJECT},
            DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetSecurityDescriptorControl,
            GetTokenInformation, PSECURITY_DESCRIPTOR, PSID, SE_DACL_PROTECTED, TOKEN_QUERY,
            TOKEN_USER, TokenUser,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    struct Guard(PSECURITY_DESCRIPTOR);
    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe {
                let _ = LocalFree(Some(HLOCAL(self.0.0)));
            }
        }
    }
    let (mut acl, mut descriptor) = (std::ptr::null_mut(), PSECURITY_DESCRIPTOR::default());
    let kind = if is_file {
        SE_FILE_OBJECT
    } else {
        SE_KERNEL_OBJECT
    };
    unsafe {
        GetSecurityInfo(
            handle,
            kind,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&mut acl),
            None,
            Some(&mut descriptor),
        )
        .ok()
        .unwrap();
    }
    let guard = Guard(descriptor);
    let (mut control, mut revision) = (0, 0);
    unsafe { GetSecurityDescriptorControl(guard.0, &mut control, &mut revision) }.unwrap();
    assert_ne!(control & SE_DACL_PROTECTED.0, 0);
    if !verify_single_user {
        return;
    }
    assert!(!acl.is_null());
    assert_eq!(unsafe { (*acl).AceCount }, 1);
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.unwrap();
    let token = unsafe { OwnedHandle::from_raw_handle(token.0) };
    let mut length = 0;
    unsafe {
        let _ = GetTokenInformation(
            HANDLE(token.as_raw_handle()),
            TokenUser,
            None,
            0,
            &mut length,
        );
    }
    assert!(length >= size_of::<TOKEN_USER>() as u32 && length <= 65536);
    let mut buf = vec![0usize; (length as usize).div_ceil(size_of::<usize>())];
    unsafe {
        GetTokenInformation(
            HANDLE(token.as_raw_handle()),
            TokenUser,
            Some(buf.as_mut_ptr().cast()),
            length,
            &mut length,
        )
    }
    .unwrap();
    let user = unsafe { &*buf.as_ptr().cast::<TOKEN_USER>() };
    let mut ace = std::ptr::null_mut();
    unsafe { GetAce(acl, 0, &mut ace) }.unwrap();
    let ace = ace.cast::<ACCESS_ALLOWED_ACE>();
    unsafe {
        EqualSid(
            PSID(std::ptr::addr_of!((*ace).SidStart).cast_mut().cast()),
            user.User.Sid,
        )
    }
    .unwrap();
}
