use super::{ElevatedAction, ElevationOutcome, Request, Response};
use crate::{
    command::{
        Win32CommandRunner, decode_output,
        windows::{
            LocalMemory, is_win32_error, owned, process_token, raw, sddl_to_security_descriptor,
            sid_to_string, token_is_elevated, token_owner_sid, token_user_sid, wide,
        },
    },
    invalid_id, invalid_path, io_failure, parent_path, read_bounded, read_io, write_io,
    wsl_config::{is_reparse, move_file},
};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, Write},
    mem::size_of,
    os::windows::{
        ffi::OsStringExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::{
            ERROR_CANCELLED, ERROR_NOT_ALL_ASSIGNED, ERROR_SUCCESS_REBOOT_REQUIRED, GetLastError,
            HANDLE, LUID, WAIT_OBJECT_0,
        },
        Security::{
            AdjustTokenPrivileges,
            Authorization::{GetSecurityInfo, SE_FILE_OBJECT, SetSecurityInfo},
            DACL_SECURITY_INFORMATION, EqualSid, GetSecurityDescriptorDacl, LUID_AND_ATTRIBUTES,
            LookupPrivilegeValueW, OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION,
            PSECURITY_DESCRIPTOR, PSID, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES,
            TOKEN_IMPERSONATE, TOKEN_PRIVILEGES, TOKEN_QUERY,
        },
        Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ, FILE_SHARE_WRITE, READ_CONTROL, WRITE_DAC,
        },
        System::{
            Com::{
                COINIT_APARTMENTTHREADED, CoCreateGuid, CoInitializeEx, CoTaskMemFree,
                CoUninitialize,
            },
            Threading::{
                GetCurrentProcess, GetExitCodeProcess, INFINITE, OpenProcess, PROCESS_NAME_WIN32,
                PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, WaitForSingleObject,
            },
        },
        UI::{
            Shell::{
                FOLDERID_LocalAppData, KF_FLAG_DEFAULT, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS,
                SHELLEXECUTEINFOW, SHGetKnownFolderPath, ShellExecuteExW,
            },
            WindowsAndMessaging::SW_HIDE,
        },
    },
    core::{BOOL, PCWSTR, PWSTR, w},
};
use wsldesktop_core::{
    app_data_dir::ElevatedIpcDir,
    diagnostic::{CommandEngine, CommandId},
    error::{DomainError, DomainResult, ErrorKind, IoOperation},
    ports::{CancellationToken, CommandRunner, CommandSpec},
};

const MAX_IPC_BYTES: usize = 1024 * 1024;

fn denied<E>(_: E) -> DomainError {
    DomainError::new(ErrorKind::PermissionDenied)
}
fn cmd_failed<E>(_: E) -> DomainError {
    DomainError::new(ErrorKind::CommandFailed)
}
fn serialize_err<E>(_: E) -> DomainError {
    DomainError::new(ErrorKind::SerializationFailed)
}

pub(crate) struct PinnedDirectory {
    path: PathBuf,
    _handles: Vec<File>,
}
impl PinnedDirectory {
    pub fn open(path: &Path, create: bool) -> DomainResult<Self> {
        if !path.is_absolute() {
            return Err(invalid_path(path));
        }
        let mut handles = Vec::new();
        for ancestor in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
            let file = match open_directory(ancestor) {
                Ok(file) => file,
                Err(error) if create && error.kind() == io::ErrorKind::NotFound => {
                    fs::create_dir(ancestor)
                        .map_err(|e| io_failure(IoOperation::CreateDirectory, ancestor, e))?;
                    open_directory(ancestor).map_err(|e| read_io(ancestor, e))?
                }
                Err(error) => return Err(read_io(ancestor, error)),
            };
            let metadata = file.metadata().map_err(|e| read_io(ancestor, e))?;
            if !metadata.is_dir() || is_reparse(&metadata) {
                return Err(invalid_path(ancestor));
            }
            handles.push(file);
        }
        Ok(Self {
            path: path.to_owned(),
            _handles: handles,
        })
    }

    fn fixed(caller: &CallerProcess, create: bool) -> DomainResult<Self> {
        let directory = ElevatedIpcDir::new(local_app_data(raw(&caller.token))?)?;
        let pinned = Self::open(directory.path(), create)?;
        pinned.secure_for(&caller.token)?;
        pinned.validate_files()?;
        Ok(pinned)
    }

    pub(crate) fn secure(&self) -> DomainResult<()> {
        self.secure_for(&CallerProcess::open(std::process::id())?.token)
    }

    fn secure_for(&self, token: &OwnedHandle) -> DomainResult<()> {
        let sid = token_user_sid(token).map_err(|e| read_io(&self.path, e))?;
        let sid_pointer = PSID(sid.as_ptr() as _);
        let default_owner = token_owner_sid(token).map_err(|e| read_io(&self.path, e))?;
        let default_owner_pointer = PSID(default_owner.as_ptr() as _);
        let security_file = OpenOptions::new()
            .read(true)
            .access_mode(FILE_READ_ATTRIBUTES.0 | READ_CONTROL.0 | WRITE_DAC.0)
            .share_mode(FILE_SHARE_READ.0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(&self.path)
            .map_err(|e| read_io(&self.path, e))?;
        let handle = HANDLE(security_file.as_raw_handle());
        let (mut owner, mut descriptor) = (PSID::default(), PSECURITY_DESCRIPTOR::default());
        unsafe {
            GetSecurityInfo(
                handle,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                Some(&mut owner),
                None,
                None,
                None,
                Some(&mut descriptor),
            )
        }
        .ok()
        .map_err(denied)?;
        let _owner_mem = LocalMemory(descriptor.0);
        let owned_by_caller = unsafe { EqualSid(owner, sid_pointer) }.is_ok()
            || unsafe { EqualSid(owner, default_owner_pointer) }.is_ok();
        if !owned_by_caller {
            return Err(DomainError::new(ErrorKind::PermissionDenied));
        }
        let sid_text = sid_to_string(sid_pointer).map_err(denied)?;
        let (descriptor, _descriptor_mem) = sddl_to_security_descriptor(&format!(
            "D:P(A;OICI;FA;;;{sid_text})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"
        ))?;
        let (mut present, mut defaulted) = (BOOL::default(), BOOL::default());
        let mut acl = std::ptr::null_mut();
        unsafe { GetSecurityDescriptorDacl(descriptor, &mut present, &mut acl, &mut defaulted) }
            .map_err(denied)?;
        if !present.as_bool() || acl.is_null() {
            return Err(DomainError::new(ErrorKind::PermissionDenied));
        }
        unsafe {
            SetSecurityInfo(
                handle,
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(acl),
                None,
            )
        }
        .ok()
        .map_err(denied)
    }

    pub(super) fn validate_files(&self) -> DomainResult<()> {
        for entry in fs::read_dir(&self.path).map_err(|e| read_io(&self.path, e))? {
            open_ipc_file(&entry.map_err(|e| read_io(&self.path, e))?.path())?;
        }
        Ok(())
    }

    fn file(&self, id: &str, suffix: &str) -> PathBuf {
        self.path.join(format!("{id}.{suffix}.json"))
    }
    fn write_new(&self, path: &Path, bytes: &[u8]) -> DomainResult<File> {
        if bytes.len() > MAX_IPC_BYTES {
            return Err(DomainError::new(ErrorKind::SerializationFailed));
        }
        let temporary = path.with_extension("json.tmp");
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(FILE_SHARE_READ.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(&temporary)
            .map_err(|e| write_io(path, e))?;
        if let Err(error) = file.write_all(bytes).and_then(|_| file.sync_all()) {
            drop(file);
            let _ = fs::remove_file(&temporary);
            return Err(io_failure(IoOperation::Flush, path, error));
        }
        drop(file);
        if let Err(error) = move_file(&temporary, path, false) {
            let _ = fs::remove_file(&temporary);
            return Err(error);
        }
        OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(path)
            .map_err(|e| {
                let _ = fs::remove_file(path);
                read_io(path, e)
            })
    }
    fn read(&self, path: &Path) -> DomainResult<Vec<u8>> {
        let mut file = open_ipc_file(path)?;
        read_bounded(&mut file, MAX_IPC_BYTES, path)
    }
}

pub(super) fn request(action: ElevatedAction) -> DomainResult<ElevationOutcome> {
    let _apartment = Apartment::new()?;
    validate_action(&action)?;
    let caller = CallerProcess::open(std::process::id())?;
    let directory = PinnedDirectory::fixed(&caller, true)?;
    let id = format!(
        "{:08x}{:024x}",
        std::process::id(),
        unsafe { CoCreateGuid() }.map_err(cmd_failed)?.to_u128() & ((1u128 << 96) - 1)
    );
    let request_path = directory.file(&id, "request");
    let response_path = directory.file(&id, "response");
    let mut cleanup = IpcCleanup {
        paths: Vec::new(),
        files: Vec::new(),
    };
    let bytes = serde_json::to_vec(&Request {
        schema_version: 1,
        ipc_id: id.clone(),
        action,
    })
    .map_err(serialize_err)?;
    cleanup
        .files
        .push(directory.write_new(&request_path, &bytes)?);
    cleanup.paths.push(request_path.clone());
    let executable = std::env::current_exe()
        .and_then(|exe| wide(exe.as_os_str()))
        .map_err(|e| read_io(&request_path, e))?;
    let parameters = wide(OsStr::new(&format!("--elevated-helper --ipc-id {id}")))
        .map_err(|e| read_io(&request_path, e))?;
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(executable.as_ptr()),
        lpParameters: PCWSTR(parameters.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }.map_err(|error| {
        DomainError::new(if is_win32_error(&error, ERROR_CANCELLED.0) {
            ErrorKind::UacCancelled
        } else {
            ErrorKind::CommandFailed
        })
    })?;
    if info.hProcess.is_invalid() {
        return Err(DomainError::new(ErrorKind::CommandFailed));
    }
    let process = owned(info.hProcess);
    let mut exit = 0;
    if unsafe { WaitForSingleObject(raw(&process), INFINITE) } != WAIT_OBJECT_0
        || unsafe { GetExitCodeProcess(raw(&process), &mut exit) }.is_err()
        || exit != 0
    {
        return Err(DomainError::new(ErrorKind::CommandFailed));
    }
    cleanup.paths.push(response_path.clone());
    let response: Response =
        serde_json::from_slice(&directory.read(&response_path)?).map_err(serialize_err)?;
    if response.schema_version != 1 || response.ipc_id != id {
        return Err(DomainError::new(ErrorKind::SerializationFailed));
    }
    Ok(ElevationOutcome::new(response.result, response.logs))
}

pub(super) fn run_helper(id: &str) -> DomainResult<()> {
    if !is_process_elevated()? {
        return Err(DomainError::new(ErrorKind::PermissionDenied));
    }
    let pid = u32::from_str_radix(&id[..8], 16).map_err(|_| invalid_id("ipc-id"))?;
    let caller = CallerProcess::open(pid)?;
    let directory = PinnedDirectory::fixed(&caller, false)?;
    let request_path = directory.file(id, "request");
    let request_file = open_ipc_file(&request_path)?;
    let request: Request =
        serde_json::from_slice(&directory.read(&request_path)?).map_err(serialize_err)?;
    if request.schema_version != 1 || request.ipc_id != id {
        return Err(DomainError::new(ErrorKind::SerializationFailed));
    }
    let mut logs = Vec::new();
    let result =
        validate_action(&request.action).and_then(|_| execute_action(request.action, &mut logs));
    let bytes = serde_json::to_vec(&Response {
        schema_version: 1,
        ipc_id: id.to_owned(),
        result,
        logs,
    })
    .map_err(serialize_err)?;
    directory.write_new(&directory.file(id, "response"), &bytes)?;
    drop(request_file);
    Ok(())
}

fn execute_action(
    action: ElevatedAction,
    logs: &mut Vec<wsldesktop_core::diagnostic::DiagnosticContext>,
) -> DomainResult<()> {
    let system = crate::wsl::system_directory().map_err(cmd_failed)?;
    let commands = match action {
        ElevatedAction::EnableWslFeatures => [
            "Microsoft-Windows-Subsystem-Linux",
            "VirtualMachinePlatform",
        ]
        .into_iter()
        .map(|feature| {
            CommandSpec::new(system.join("dism.exe"))
                .with_args([
                    "/Online".to_owned(),
                    "/Enable-Feature".into(),
                    format!("/FeatureName:{feature}"),
                    "/All".into(),
                    "/NoRestart".into(),
                ])
                .with_timeout(None)
        })
        .collect(),
        ElevatedAction::WslUpdate => vec![
            CommandSpec::new(system.join("wsl.exe"))
                .with_args(["--update"])
                .with_timeout(None),
        ],
        ElevatedAction::OptimizeVhdCompact { vhdx_path } => vec![
            CommandSpec::new(system.join("WindowsPowerShell/v1.0/powershell.exe"))
                .with_args([
                    "-NoLogo",
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "Optimize-VHD -Path $env:WSLDESKTOP_VHDX_PATH -Mode Full -ErrorAction Stop",
                ])
                .with_env("WSLDESKTOP_VHDX_PATH", vhdx_path)
                .with_timeout(None),
        ],
    };
    let mut reboot = false;
    for command in commands {
        let output = match Win32CommandRunner.run(&command, &CancellationToken::default()) {
            Ok(output) => output,
            Err(error) => {
                if let Some(context) = error.diagnostic() {
                    logs.push(context.clone());
                }
                return Err(error);
            }
        };
        let engine = if command.program().file_name() == Some(OsStr::new("wsl.exe")) {
            CommandEngine::Wsl
        } else {
            CommandEngine::Other
        };
        let mut context = command
            .diagnostic_context(CommandId::new(logs.len() as u64 + 1), engine)
            .with_output(
                &decode_output(output.stdout()),
                &decode_output(output.stderr()),
            )
            .with_duration_ms(output.duration_ms());
        if let Some(code) = output.exit_code() {
            context = context.with_exit_code(code);
        }
        logs.push(context.clone());
        match output.exit_code() {
            Some(0) => {}
            Some(code) if code as u32 == ERROR_SUCCESS_REBOOT_REQUIRED.0 => reboot = true,
            _ => return Err(DomainError::new(ErrorKind::CommandFailed).with_diagnostic(context)),
        }
    }
    if reboot {
        Err(DomainError::new(ErrorKind::RebootRequired))
    } else {
        Ok(())
    }
}

fn validate_action(action: &ElevatedAction) -> DomainResult<()> {
    if let ElevatedAction::OptimizeVhdCompact { vhdx_path } = action {
        if !vhdx_path.is_absolute()
            || vhdx_path
                .extension()
                .is_none_or(|extension| !extension.eq_ignore_ascii_case("vhdx"))
        {
            return Err(invalid_path(vhdx_path));
        }
        let _directory = PinnedDirectory::open(parent_path(vhdx_path)?, false)?;
        let file = open_ipc_file(vhdx_path)?;
        if !file
            .metadata()
            .map_err(|e| read_io(vhdx_path, e))?
            .is_file()
        {
            return Err(invalid_path(vhdx_path));
        }
    }
    Ok(())
}

pub(crate) fn is_process_elevated() -> DomainResult<bool> {
    let token = process_token(unsafe { GetCurrentProcess() }, TOKEN_QUERY).map_err(denied)?;
    token_is_elevated(&token).map_err(denied)
}

fn local_app_data(token: HANDLE) -> DomainResult<PathBuf> {
    let path =
        unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, Some(token)) }
            .map_err(denied)?;
    let value = unsafe { OsString::from_wide(path.as_wide()) };
    unsafe {
        CoTaskMemFree(Some(path.0 as _));
    }
    Ok(PathBuf::from(value))
}

struct CallerProcess {
    _process: OwnedHandle,
    token: OwnedHandle,
}

impl CallerProcess {
    fn open(pid: u32) -> DomainResult<Self> {
        let _debug = if pid != std::process::id() && is_process_elevated()? {
            Some(DebugPrivilege::new()?)
        } else {
            None
        };
        let process = owned(
            unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
                .map_err(denied)?,
        );
        let mut path = [0; 32768];
        let mut count = path.len() as u32;
        unsafe {
            QueryFullProcessImageNameW(
                raw(&process),
                PROCESS_NAME_WIN32,
                PWSTR(path.as_mut_ptr()),
                &mut count,
            )
        }
        .map_err(denied)?;
        let caller_exe = PathBuf::from(OsString::from_wide(&path[..count as usize]));
        if caller_exe != std::env::current_exe().map_err(denied)? {
            return Err(DomainError::new(ErrorKind::PermissionDenied));
        }
        let token =
            process_token(raw(&process), TOKEN_QUERY | TOKEN_IMPERSONATE).map_err(denied)?;
        Ok(Self {
            _process: process,
            token,
        })
    }
}

struct DebugPrivilege {
    token: OwnedHandle,
    previous: TOKEN_PRIVILEGES,
}
impl DebugPrivilege {
    fn new() -> DomainResult<Self> {
        let token = process_token(
            unsafe { GetCurrentProcess() },
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
        )
        .map_err(denied)?;
        let mut luid = LUID::default();
        unsafe { LookupPrivilegeValueW(PCWSTR::null(), w!("SeDebugPrivilege"), &mut luid) }
            .map_err(denied)?;
        let privileges = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES {
                Luid: luid,
                Attributes: SE_PRIVILEGE_ENABLED,
            }],
        };
        let (mut previous, mut returned) = (TOKEN_PRIVILEGES::default(), 0);
        unsafe {
            AdjustTokenPrivileges(
                raw(&token),
                false,
                Some(&privileges),
                size_of::<TOKEN_PRIVILEGES>() as u32,
                Some(&mut previous),
                Some(&mut returned),
            )
        }
        .map_err(denied)?;
        let guard = Self { token, previous };
        if unsafe { GetLastError() } == ERROR_NOT_ALL_ASSIGNED {
            return Err(DomainError::new(ErrorKind::PermissionDenied));
        }
        Ok(guard)
    }
}
impl Drop for DebugPrivilege {
    fn drop(&mut self) {
        unsafe {
            let _ =
                AdjustTokenPrivileges(raw(&self.token), false, Some(&self.previous), 0, None, None);
        }
    }
}

fn open_ipc_file(path: &Path) -> DomainResult<File> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(path)
        .map_err(|e| read_io(path, e))?;
    let metadata = file.metadata().map_err(|e| read_io(path, e))?;
    if !metadata.is_file() || is_reparse(&metadata) {
        return Err(invalid_path(path));
    }
    Ok(file)
}

struct Apartment;
impl Apartment {
    fn new() -> DomainResult<Self> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .map_err(cmd_failed)?;
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

struct IpcCleanup {
    paths: Vec<PathBuf>,
    files: Vec<File>,
}
impl Drop for IpcCleanup {
    fn drop(&mut self) {
        self.files.clear();
        for path in &self.paths {
            let _ = fs::remove_file(path);
        }
    }
}

fn open_directory(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
}
