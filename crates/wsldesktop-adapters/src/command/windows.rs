use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fs::File,
    io,
    mem::{size_of, size_of_val},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::PathBuf,
    time::Instant,
};
use windows::{
    Win32::{
        Foundation::{
            ERROR_SUCCESS, GetLastError, HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAGS, HLOCAL,
            LocalFree, SetHandleInformation, SetLastError, WAIT_OBJECT_0, WAIT_TIMEOUT,
            WIN32_ERROR,
        },
        Security::{
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                SDDL_REVISION_1,
            },
            GetLengthSid, GetTokenInformation, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
            TOKEN_ACCESS_MASK, TOKEN_ELEVATION, TOKEN_OWNER, TOKEN_QUERY, TOKEN_USER,
            TokenElevation, TokenOwner, TokenUser,
        },
        Storage::FileSystem::GetCompressedFileSizeW,
        System::{
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_BASIC_LIMIT_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
                JobObjectExtendedLimitInformation, SetInformationJobObject,
            },
            Pipes::CreatePipe,
            Registry::{HKEY, RegCloseKey},
            Threading::*,
        },
    },
    core::{HRESULT, PCWSTR, PWSTR},
};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    ports::CommandSpec,
};

pub(super) struct ChildProcess {
    process: OwnedHandle,
    job: Option<OwnedHandle>,
}

impl ChildProcess {
    pub fn poll(&self) -> io::Result<Option<i32>> {
        self.wait_timeout(std::time::Duration::ZERO)
    }

    pub fn wait_timeout(&self, timeout: std::time::Duration) -> io::Result<Option<i32>> {
        let millis = timeout.as_millis().min(u32::MAX as u128) as u32;
        match unsafe { WaitForSingleObject(raw(&self.process), millis) } {
            WAIT_OBJECT_0 => {
                let mut code = 0;
                unsafe { GetExitCodeProcess(raw(&self.process), &mut code) }.map_err(io_error)?;
                Ok(Some(code as i32))
            }
            WAIT_TIMEOUT => Ok(None),
            _ => Err(io::Error::last_os_error()),
        }
    }

    pub fn stop(&mut self) {
        self.job.take();
    }
}

impl Drop for ChildProcess {
    fn drop(&mut self) {
        self.stop();
    }
}

pub(super) fn spawn(command: &CommandSpec) -> io::Result<(ChildProcess, File, File, File)> {
    let (stdin_read, stdin_write) = create_pipe(true)?;
    let (stdout_read, stdout_write) = create_pipe(true)?;
    let (stderr_read, stderr_write) = create_pipe(true)?;
    for handle in [&stdin_write, &stdout_read, &stderr_read] {
        unsafe { SetHandleInformation(raw(handle), HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0)) }
            .map_err(io_error)?;
    }
    let inherited = [raw(&stdin_read), raw(&stdout_write), raw(&stderr_write)];
    let attributes = HandleAttributes::new(&inherited)?;
    let startup = STARTUPINFOEXW {
        StartupInfo: STARTUPINFOW {
            cb: size_of::<STARTUPINFOEXW>() as u32,
            dwFlags: STARTF_USESTDHANDLES,
            hStdInput: inherited[0],
            hStdOutput: inherited[1],
            hStdError: inherited[2],
            ..Default::default()
        },
        lpAttributeList: attributes.pointer(),
    };
    let mut line = command_line(command.program().as_os_str(), command.args())?;
    let program = resolve_program(command.program().as_os_str())?;
    let application = wide(program.as_os_str())?;
    let environment = environment(command)?;
    let job = create_kill_on_close_job()?;
    let mut information = PROCESS_INFORMATION::default();
    unsafe {
        CreateProcessW(
            PCWSTR(application.as_ptr()),
            Some(PWSTR(line.as_mut_ptr())),
            None,
            None,
            true,
            CREATE_NO_WINDOW
                | CREATE_SUSPENDED
                | CREATE_UNICODE_ENVIRONMENT
                | EXTENDED_STARTUPINFO_PRESENT,
            Some(environment.as_ptr() as _),
            PCWSTR::null(),
            &startup.StartupInfo,
            &mut information,
        )
    }
    .map_err(io_error)?;
    let process = owned(information.hProcess);
    let thread = owned(information.hThread);
    if let Err(error) = unsafe { AssignProcessToJobObject(raw(&job), raw(&process)) } {
        unsafe {
            let _ = TerminateProcess(raw(&process), 1);
        }
        return Err(io_error(error));
    }
    let child = ChildProcess {
        process,
        job: Some(job),
    };
    if unsafe { ResumeThread(raw(&thread)) } == u32::MAX {
        return Err(io::Error::last_os_error());
    }
    Ok((
        child,
        File::from(stdout_read),
        File::from(stderr_read),
        File::from(stdin_write),
    ))
}

pub(crate) fn create_pipe(inheritable: bool) -> io::Result<(OwnedHandle, OwnedHandle)> {
    let mut read = HANDLE::default();
    let mut write = HANDLE::default();
    let security = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        bInheritHandle: true.into(),
        ..Default::default()
    };
    unsafe { CreatePipe(&mut read, &mut write, inheritable.then_some(&security), 0) }
        .map_err(io_error)?;
    Ok((owned(read), owned(write)))
}

pub(crate) fn create_kill_on_close_job() -> io::Result<OwnedHandle> {
    let job = owned(unsafe { CreateJobObjectW(None, PCWSTR::null()) }.map_err(io_error)?);
    let limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
        BasicLimitInformation: JOBOBJECT_BASIC_LIMIT_INFORMATION {
            LimitFlags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        SetInformationJobObject(
            raw(&job),
            JobObjectExtendedLimitInformation,
            &limits as *const _ as _,
            size_of_val(&limits) as u32,
        )
    }
    .map_err(io_error)?;
    Ok(job)
}

pub(crate) struct HandleAttributes {
    storage: Vec<usize>,
}
impl HandleAttributes {
    pub(crate) fn new(handles: &[HANDLE]) -> io::Result<Self> {
        Self::with_attribute(
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            handles.as_ptr().cast(),
            size_of_val(handles),
        )
    }
    pub(crate) fn with_attribute(
        attribute: usize,
        value: *const std::ffi::c_void,
        size: usize,
    ) -> io::Result<Self> {
        let mut bytes = 0;
        unsafe {
            let _ = InitializeProcThreadAttributeList(None, 1, None, &mut bytes);
        }
        let storage = vec![0; bytes.div_ceil(size_of::<usize>())];
        let pointer = LPPROC_THREAD_ATTRIBUTE_LIST(storage.as_ptr() as _);
        unsafe { InitializeProcThreadAttributeList(Some(pointer), 1, None, &mut bytes) }
            .map_err(io_error)?;
        let attributes = Self { storage };
        unsafe {
            UpdateProcThreadAttribute(
                attributes.pointer(),
                0,
                attribute,
                Some(value),
                size,
                None,
                None,
            )
        }
        .map_err(io_error)?;
        Ok(attributes)
    }
    pub(crate) fn pointer(&self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        LPPROC_THREAD_ATTRIBUTE_LIST(self.storage.as_ptr() as _)
    }
}
impl Drop for HandleAttributes {
    fn drop(&mut self) {
        unsafe {
            DeleteProcThreadAttributeList(self.pointer());
        }
    }
}

pub(crate) fn owned(handle: HANDLE) -> OwnedHandle {
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}
pub(crate) fn raw(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}
pub(crate) fn win32_err(error: windows::core::Error) -> i32 {
    (error.code().0 as u32 & 0xffff) as i32
}
pub(crate) fn io_error(error: windows::core::Error) -> io::Error {
    io::Error::from_raw_os_error(win32_err(error))
}
pub(crate) fn is_win32_error(error: &windows::core::Error, code: u32) -> bool {
    error.code() == HRESULT::from_win32(code)
}
pub(crate) fn wide(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut words: Vec<_> = value.encode_wide().collect();
    if words.contains(&0) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "embedded NUL"));
    }
    words.push(0);
    Ok(words)
}
pub(crate) fn wide_str(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}
pub(crate) fn wide_os(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain([0]).collect()
}
pub(crate) fn decode_utf16_nul(units: &[u16]) -> &[u16] {
    &units[..units.iter().position(|&c| c == 0).unwrap_or(units.len())]
}
pub(crate) fn eq_utf16_ascii_lower(units: &[u16], ascii_lower: &[u8]) -> bool {
    units.len() == ascii_lower.len()
        && units.iter().zip(ascii_lower).all(|(&unit, &expected)| {
            u8::try_from(unit).is_ok_and(|byte| byte.to_ascii_lowercase() == expected)
        })
}
pub(crate) fn duration_ms(started: Instant) -> u64 {
    started.elapsed().as_millis().min(u64::MAX as u128) as u64
}

pub(crate) struct LocalMemory(pub(crate) *mut std::ffi::c_void);
impl Drop for LocalMemory {
    fn drop(&mut self) {
        unsafe {
            let _ = LocalFree(Some(HLOCAL(self.0)));
        }
    }
}

pub(crate) struct RegistryKey(pub(crate) HKEY);
impl Drop for RegistryKey {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

pub(crate) fn process_token(process: HANDLE, access: TOKEN_ACCESS_MASK) -> io::Result<OwnedHandle> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(process, access, &mut token) }.map_err(io_error)?;
    Ok(owned(token))
}

pub(crate) fn token_is_elevated(token: &OwnedHandle) -> io::Result<bool> {
    let mut elevation = TOKEN_ELEVATION::default();
    let mut returned = 0;
    unsafe {
        GetTokenInformation(
            raw(token),
            TokenElevation,
            Some(&mut elevation as *mut _ as _),
            size_of_val(&elevation) as u32,
            &mut returned,
        )
    }
    .map_err(io_error)?;
    Ok(elevation.TokenIsElevated != 0)
}

pub(crate) fn token_user_sid(token: &OwnedHandle) -> io::Result<Vec<u8>> {
    let mut size = 0;
    unsafe {
        let _ = GetTokenInformation(raw(token), TokenUser, None, 0, &mut size);
    }
    if size < size_of::<TOKEN_USER>() as u32 || size > 65_536 {
        return Err(io::Error::from_raw_os_error(5));
    }
    let mut storage = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
    unsafe {
        GetTokenInformation(
            raw(token),
            TokenUser,
            Some(storage.as_mut_ptr().cast()),
            size,
            &mut size,
        )
    }
    .map_err(io_error)?;
    let user = unsafe { &*(storage.as_ptr().cast::<TOKEN_USER>()) };
    let length = unsafe { GetLengthSid(user.User.Sid) };
    Ok(
        unsafe { std::slice::from_raw_parts(user.User.Sid.0.cast::<u8>(), length as usize) }
            .to_vec(),
    )
}

pub(crate) fn token_owner_sid(token: &OwnedHandle) -> io::Result<Vec<u8>> {
    let mut size = 0;
    unsafe {
        let _ = GetTokenInformation(raw(token), TokenOwner, None, 0, &mut size);
    }
    if size < size_of::<TOKEN_OWNER>() as u32 || size > 65_536 {
        return Err(io::Error::from_raw_os_error(5));
    }
    let mut storage = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
    unsafe {
        GetTokenInformation(
            raw(token),
            TokenOwner,
            Some(storage.as_mut_ptr().cast()),
            size,
            &mut size,
        )
    }
    .map_err(io_error)?;
    let owner = unsafe { &*(storage.as_ptr().cast::<TOKEN_OWNER>()) };
    let length = unsafe { GetLengthSid(owner.Owner) };
    Ok(unsafe { std::slice::from_raw_parts(owner.Owner.0.cast::<u8>(), length as usize) }.to_vec())
}

pub(crate) fn sid_to_string(sid: PSID) -> io::Result<String> {
    let mut text = PWSTR::null();
    unsafe { ConvertSidToStringSidW(sid, &mut text) }.map_err(io_error)?;
    let _memory = LocalMemory(text.0.cast());
    unsafe { text.to_string() }.map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "SID"))
}

pub(crate) fn current_user_sid_string() -> DomainResult<String> {
    let denied = |_| DomainError::new(ErrorKind::PermissionDenied);
    let token = process_token(unsafe { GetCurrentProcess() }, TOKEN_QUERY).map_err(denied)?;
    let sid = token_user_sid(&token).map_err(denied)?;
    sid_to_string(PSID(sid.as_ptr().cast_mut().cast())).map_err(denied)
}

pub(crate) fn sddl_to_security_descriptor(
    sddl: &str,
) -> DomainResult<(PSECURITY_DESCRIPTOR, LocalMemory)> {
    let text = wide_str(sddl);
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(text.as_ptr()),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
    }
    .map_err(|_| DomainError::new(ErrorKind::PermissionDenied))?;
    Ok((descriptor, LocalMemory(descriptor.0)))
}

pub(crate) fn compressed_file_size(path_wide: &[u16]) -> Result<u64, WIN32_ERROR> {
    let mut high = 0;
    unsafe { SetLastError(ERROR_SUCCESS) };
    let low = unsafe { GetCompressedFileSizeW(PCWSTR(path_wide.as_ptr()), Some(&mut high)) };
    if low == u32::MAX {
        let error = unsafe { GetLastError() };
        if error != ERROR_SUCCESS {
            return Err(error);
        }
    }
    Ok((u64::from(high) << 32) | u64::from(low))
}

pub(crate) fn query_win32_name(
    query: unsafe fn(Option<PWSTR>, *mut u32) -> windows::core::Result<()>,
) -> DomainResult<String> {
    let mut buffer = [0u16; 257];
    let mut length = buffer.len() as u32;
    unsafe { query(Some(PWSTR(buffer.as_mut_ptr())), &mut length) }
        .map_err(|_| DomainError::new(ErrorKind::PermissionDenied))?;
    String::from_utf16(decode_utf16_nul(&buffer))
        .map_err(|_| DomainError::new(ErrorKind::SerializationFailed))
}

pub(crate) fn command_line(program: &OsStr, args: &[OsString]) -> io::Result<Vec<u16>> {
    let mut line = Vec::new();
    for (index, arg) in std::iter::once(program)
        .chain(args.iter().map(OsString::as_os_str))
        .enumerate()
    {
        if !line.is_empty() {
            line.push(b' ' as u16);
        }
        if index > 0
            && !arg.is_empty()
            && !arg
                .encode_wide()
                .any(|ch| matches!(ch, 9 | 10 | 13 | 32 | 34))
        {
            let words = wide(arg)?;
            line.extend_from_slice(&words[..words.len() - 1]);
            continue;
        }
        line.push(b'"' as u16);
        let mut slashes = 0;
        for ch in arg.encode_wide() {
            if ch == 0 {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "embedded NUL"));
            }
            if ch == b'\\' as u16 {
                slashes += 1;
                continue;
            }
            line.extend(std::iter::repeat_n(
                b'\\' as u16,
                slashes * if ch == b'"' as u16 { 2 } else { 1 },
            ));
            if ch == b'"' as u16 {
                line.push(b'\\' as u16);
            }
            slashes = 0;
            line.push(ch);
        }
        line.extend(std::iter::repeat_n(b'\\' as u16, slashes * 2));
        line.push(b'"' as u16);
    }
    line.push(0);
    Ok(line)
}

fn resolve_program(program: &OsStr) -> io::Result<PathBuf> {
    let path = PathBuf::from(program);
    if path.components().count() > 1 {
        return Ok(path);
    }
    let paths = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&paths)
        .map(|directory| directory.join(&path))
        .find(|path| path.is_file())
        .ok_or_else(|| io::Error::from_raw_os_error(2))
}

fn environment(command: &CommandSpec) -> io::Result<Vec<u16>> {
    let mut variables = BTreeMap::new();
    for (key, value) in std::env::vars_os().chain(
        command
            .env()
            .iter()
            .map(|(key, value)| (key.clone(), value.clone())),
    ) {
        variables.insert(key.to_string_lossy().to_uppercase(), (key, value));
    }
    variables.insert("WSL_UTF8".into(), ("WSL_UTF8".into(), "1".into()));
    variables.insert("NO_COLOR".into(), ("NO_COLOR".into(), "1".into()));
    let push_no_nul = |block: &mut Vec<u16>, text: &OsStr| -> io::Result<()> {
        for unit in text.encode_wide() {
            if unit == 0 {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "embedded NUL"));
            }
            block.push(unit);
        }
        Ok(())
    };
    let mut block = Vec::with_capacity(4096);
    for (_, (key, value)) in variables {
        push_no_nul(&mut block, &key)?;
        block.push(u16::from(b'='));
        push_no_nul(&mut block, &value)?;
        block.push(0);
    }
    block.push(0);
    Ok(block)
}
