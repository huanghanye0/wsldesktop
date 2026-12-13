#![cfg(windows)]

use std::{
    fs::{self, File},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{
            HANDLE, HANDLE_FLAG_INHERIT, HLOCAL, LocalFree, SetHandleInformation, WAIT_OBJECT_0,
        },
        Security::{
            Authorization::ConvertStringSidToSidW, CreateRestrictedToken, DISABLE_MAX_PRIVILEGE,
            GetLengthSid, GetTokenInformation, LUA_TOKEN, PSID, SID_AND_ATTRIBUTES,
            SetTokenInformation, TOKEN_ADJUST_DEFAULT, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE,
            TOKEN_ELEVATION, TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenElevation,
            TokenIntegrityLevel,
        },
        System::{
            SystemServices::SE_GROUP_INTEGRITY,
            Threading::{
                CREATE_NO_WINDOW, CreateProcessAsUserW, GetCurrentProcess, GetExitCodeProcess,
                OpenProcessToken, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOW,
                WaitForSingleObject,
            },
        },
    },
    core::{PCWSTR, PWSTR, w},
};
use wsldesktop_adapters::instance::SingleInstance;
use wsldesktop_core::instance::{SINGLE_INSTANCE_NAMESPACE, ShutdownOutcome};

struct Sid(PSID);
impl Sid {
    fn new(value: PCWSTR) -> Self {
        let mut sid = PSID::default();
        unsafe { ConvertStringSidToSidW(value, &mut sid) }.unwrap();
        Self(sid)
    }
}
impl Drop for Sid {
    fn drop(&mut self) {
        unsafe {
            let _ = LocalFree(Some(HLOCAL(self.0.0)));
        }
    }
}

fn raw(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}
fn owned(handle: HANDLE) -> OwnedHandle {
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}

fn launch(executable: &Path, args: &[String], stderr_path: &Path) -> (u32, OwnedHandle) {
    let stderr_file = File::create(stderr_path).unwrap();
    if wsldesktop_adapters::elevated::ensure_non_elevated_main().is_ok() {
        let stdout_file = stderr_file.try_clone().unwrap();
        let child = Command::new(executable)
            .args(args)
            .env_remove("WSLDESKTOP_DATA_DIR")
            .stdout(Stdio::from(stdout_file))
            .stderr(Stdio::from(stderr_file))
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()
            .unwrap();
        let pid = child.id();
        return (pid, child.into());
    }
    assert!(
        std::env::var_os("WSLDESKTOP_DATA_DIR").is_none(),
        "WSLDESKTOP_DATA_DIR must be unset before launching the isolated sandbox app"
    );
    let stderr_handle = HANDLE(stderr_file.as_raw_handle());
    unsafe { SetHandleInformation(stderr_handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }
        .unwrap();
    let mut handle = HANDLE::default();
    let access = TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY | TOKEN_ADJUST_DEFAULT;
    unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut handle) }.unwrap();
    let original = owned(handle);
    let admin = Sid::new(w!("S-1-5-32-544"));
    unsafe {
        CreateRestrictedToken(
            raw(&original),
            DISABLE_MAX_PRIVILEGE | LUA_TOKEN,
            Some(&[SID_AND_ATTRIBUTES {
                Sid: admin.0,
                Attributes: 0,
            }]),
            None,
            None,
            &mut handle,
        )
    }
    .unwrap();
    let token = owned(handle);
    let medium = Sid::new(w!("S-1-16-8192"));
    let label = TOKEN_MANDATORY_LABEL {
        Label: SID_AND_ATTRIBUTES {
            Sid: medium.0,
            Attributes: SE_GROUP_INTEGRITY as u32,
        },
    };
    unsafe {
        SetTokenInformation(
            raw(&token),
            TokenIntegrityLevel,
            std::ptr::from_ref(&label).cast(),
            size_of::<TOKEN_MANDATORY_LABEL>() as u32 + GetLengthSid(medium.0),
        )
    }
    .unwrap();
    let (mut elevation, mut length) = (TOKEN_ELEVATION::default(), 0);
    unsafe {
        GetTokenInformation(
            raw(&token),
            TokenElevation,
            Some(std::ptr::from_mut(&mut elevation).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut length,
        )
    }
    .unwrap();
    assert_eq!(
        elevation.TokenIsElevated, 0,
        "The sandbox launcher must keep the GUI process non-elevated"
    );
    let exe_wide: Vec<_> = executable.as_os_str().encode_wide().chain([0]).collect();
    let command = format!(
        "\"{}\" {}",
        executable.display(),
        args.iter()
            .map(|arg| format!("\"{arg}\""))
            .collect::<Vec<_>>()
            .join(" ")
    );
    let mut cmd_wide: Vec<_> = command.encode_utf16().chain([0]).collect();
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        dwFlags: STARTF_USESTDHANDLES,
        hStdOutput: stderr_handle,
        hStdError: stderr_handle,
        ..Default::default()
    };
    let mut info = PROCESS_INFORMATION::default();
    unsafe {
        CreateProcessAsUserW(
            Some(raw(&token)),
            PCWSTR(exe_wide.as_ptr()),
            Some(PWSTR(cmd_wide.as_mut_ptr())),
            None,
            None,
            true,
            CREATE_NO_WINDOW,
            None,
            PCWSTR::null(),
            &startup,
            &mut info,
        )
    }
    .unwrap();
    drop(owned(info.hThread));
    (info.dwProcessId, owned(info.hProcess))
}

#[test]
#[ignore = "isolated packaging subprocess helper; invoked by the release sandbox"]
fn packaging_host() {
    if std::env::var("WSLDESKTOP_PACKAGING_SANDBOX").as_deref() != Ok("1") {
        return;
    }
    let root = PathBuf::from(std::env::var_os("WSLDESKTOP_PACKAGING_ROOT").unwrap())
        .canonicalize()
        .unwrap();
    assert_eq!(
        root.parent(),
        Some(std::env::temp_dir().canonicalize().unwrap().as_path())
    );
    assert!(
        root.file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("wsldesktop-packaging-")
    );
    let mode = std::env::var("WSLDESKTOP_PACKAGING_MODE").unwrap();
    if mode.starts_with("launch-") {
        let exe = PathBuf::from(std::env::var_os("WSLDESKTOP_PACKAGING_EXECUTABLE").unwrap())
            .canonicalize()
            .unwrap();
        assert!(exe.starts_with(&root));
        assert_eq!(
            exe.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .to_ascii_lowercase(),
            "wsldesktop.exe"
        );
        let mut args = vec!["--autostart".into()];
        if mode == "launch-standard" {
            args.extend(["--data-dir".into(), root.join("data").display().to_string()]);
        } else {
            assert_eq!(mode, "launch-portable");
        }
        let (pid, child_process) = launch(&exe, &args, &root.join("app.stderr"));
        fs::write(root.join("ready.pid"), pid.to_string()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(60);
        while Instant::now() < deadline && !root.join("stop").exists() {
            if unsafe { WaitForSingleObject(raw(&child_process), 50) } == WAIT_OBJECT_0 {
                let mut exit_code = 0;
                if unsafe { GetExitCodeProcess(raw(&child_process), &mut exit_code) }.is_ok() {
                    let _ = fs::write(root.join("app.exit"), format!("0x{exit_code:08x}"));
                }
                break;
            }
        }
        return;
    }
    let outcome = match mode.as_str() {
        "noninterruptible" => ShutdownOutcome::NonInterruptible,
        "dirty-draft" => ShutdownOutcome::DirtyDraft,
        "completed" => ShutdownOutcome::Completed,
        _ => panic!("Unknown packaging helper mode"),
    };
    let primary = SingleInstance::acquire(SINGLE_INSTANCE_NAMESPACE)
        .unwrap()
        .expect("The sandbox must never replace a running user instance");
    fs::write(root.join("ready.pid"), std::process::id().to_string()).unwrap();
    let requests = primary.shutdown_requests();
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline && !root.join("stop").exists() {
        if let Ok(request) = requests.try_recv() {
            fs::write(
                root.join("shutdown.outcome"),
                outcome.exit_code().to_string(),
            )
            .unwrap();
            request.respond(outcome).recv_blocking().unwrap().unwrap();
            if outcome == ShutdownOutcome::Completed {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(primary);
}
