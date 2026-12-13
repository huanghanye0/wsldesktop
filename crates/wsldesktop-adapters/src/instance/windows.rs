use super::{ShutdownCall, SingleInstance};
use crate::{
    command::windows::{
        LocalMemory, current_user_sid_string, io_error, is_win32_error, owned, raw,
        sddl_to_security_descriptor, wide_str,
    },
    invalid_id, io_failure,
};
use std::{
    io,
    mem::size_of,
    os::windows::io::OwnedHandle,
    path::Path,
    thread::JoinHandle,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{
            ERROR_ALREADY_EXISTS, ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING,
            ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED,
            GENERIC_READ, GENERIC_WRITE, GetLastError, WAIT_OBJECT_0, WAIT_TIMEOUT,
        },
        Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES},
        Storage::FileSystem::{
            CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_SHARE_MODE,
            OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
        },
        System::{
            IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
            Pipes::{
                ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe,
                GetNamedPipeClientSessionId, GetNamedPipeServerProcessId,
                GetNamedPipeServerSessionId, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_TYPE_BYTE, PIPE_WAIT, WaitNamedPipeW,
            },
            RemoteDesktop::ProcessIdToSessionId,
            Threading::{
                CreateEventW, CreateMutexW, GetExitCodeProcess, OpenMutexW, OpenProcess,
                PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
                SYNCHRONIZATION_SYNCHRONIZE, WaitForSingleObject,
            },
        },
        UI::WindowsAndMessaging::AllowSetForegroundWindow,
    },
    core::PCWSTR,
};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind, IoOperation},
    instance::{ActivationRequest, ShutdownOutcome, ShutdownRequest},
    ports::CancellationToken,
};

const MAX_MESSAGE_BYTES: usize = 64 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) struct Lease {
    _mutex: OwnedHandle,
    cancellation: CancellationToken,
    worker: Option<JoinHandle<()>>,
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.cancellation.cancel();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct Identity {
    session_id: u32,
    sid: String,
    pipe_name: String,
    mutex_name: Vec<u16>,
}
impl Identity {
    fn current(namespace: &str) -> DomainResult<Self> {
        if namespace.is_empty()
            || namespace.len() > 128
            || !namespace
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
        {
            return Err(invalid_id(namespace));
        }
        let sid = current_sid()?;
        let session_id = session_id(std::process::id())
            .map_err(|_| DomainError::new(ErrorKind::PermissionDenied))?;
        Ok(Self {
            pipe_name: format!(r"\\.\pipe\{namespace}.{session_id}.{sid}"),
            mutex_name: wide_str(&format!(r"Local\{namespace}")),
            session_id,
            sid,
        })
    }
}

struct SecurityDescriptor {
    descriptor: PSECURITY_DESCRIPTOR,
    _memory: LocalMemory,
}
impl SecurityDescriptor {
    fn new(sid: &str) -> DomainResult<Self> {
        let (descriptor, memory) = sddl_to_security_descriptor(&format!("D:P(A;;GA;;;{sid})"))?;
        Ok(Self {
            descriptor,
            _memory: memory,
        })
    }
    fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.descriptor.0,
            bInheritHandle: false.into(),
        }
    }
}

pub(super) fn acquire(namespace: &str) -> DomainResult<Option<SingleInstance>> {
    let identity = Identity::current(namespace)?;
    let security = SecurityDescriptor::new(&identity.sid)?;
    let attributes = security.attributes();
    let mutex = unsafe {
        CreateMutexW(
            Some(&attributes),
            false,
            PCWSTR(identity.mutex_name.as_ptr()),
        )
    }
    .map_err(|_| DomainError::new(ErrorKind::PermissionDenied))?;
    let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let mutex = owned(mutex);
    if existed {
        return Ok(None);
    }
    let name = wide_str(&identity.pipe_name);
    let pipe = unsafe {
        CreateNamedPipeW(
            PCWSTR(name.as_ptr()),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            4096,
            4096,
            0,
            Some(&attributes),
        )
    };
    if pipe.is_invalid() {
        return Err(failure(
            IoOperation::Write,
            &identity.pipe_name,
            io::Error::last_os_error(),
        ));
    }
    let pipe = owned(pipe);
    let cancellation = CancellationToken::default();
    let stop = cancellation.clone();
    let (sender, requests) = async_channel::bounded(16);
    let (shutdown_sender, shutdowns) = async_channel::bounded(2);
    let worker = std::thread::Builder::new()
        .name("wsldesktop-instance-ipc".into())
        .spawn(move || serve(pipe, identity.session_id, stop, sender, shutdown_sender))
        .map_err(|_| DomainError::new(ErrorKind::CommandFailed))?;
    Ok(Some(SingleInstance {
        requests,
        shutdowns,
        pipe_name: identity.pipe_name,
        _lease: Lease {
            _mutex: mutex,
            cancellation,
            worker: Some(worker),
        },
    }))
}

fn verify_server_pipe(pipe: &OwnedHandle, identity: &Identity) -> DomainResult<u32> {
    let mut server_pid = 0;
    unsafe { GetNamedPipeServerProcessId(raw(pipe), &mut server_pid) }
        .map_err(|error| failure(IoOperation::Read, &identity.pipe_name, io_error(error)))?;
    let mut server_session = 0;
    unsafe { GetNamedPipeServerSessionId(raw(pipe), &mut server_session) }
        .map_err(|error| failure(IoOperation::Read, &identity.pipe_name, io_error(error)))?;
    if server_session != identity.session_id {
        return Err(DomainError::new(ErrorKind::PermissionDenied));
    }
    Ok(server_pid)
}

fn exchange_request(
    pipe: &OwnedHandle,
    pipe_name: &str,
    bytes: &[u8],
    stop: &CancellationToken,
    deadline: Instant,
) -> DomainResult<u8> {
    write_all(pipe, &(bytes.len() as u32).to_le_bytes(), stop, deadline)
        .and_then(|_| write_all(pipe, bytes, stop, deadline))
        .map_err(|error| failure(IoOperation::Write, pipe_name, error))?;
    let mut response = [0];
    read_exact(pipe, &mut response, stop, deadline)
        .map_err(|error| failure(IoOperation::Read, pipe_name, error))?;
    Ok(response[0])
}

fn send_receipt(
    pipe: &OwnedHandle,
    pipe_name: &str,
    stop: &CancellationToken,
    deadline: Instant,
) -> DomainResult<()> {
    write_all(pipe, &[1], stop, deadline)
        .map_err(|error| failure(IoOperation::Write, pipe_name, error))
}

pub(super) fn activate(namespace: &str, request: &ActivationRequest) -> DomainResult<()> {
    request.validate()?;
    let identity = Identity::current(namespace)?;
    let bytes = serde_json::to_vec(request)
        .map_err(|_| DomainError::new(ErrorKind::SerializationFailed))?;
    if bytes.len() > MAX_MESSAGE_BYTES {
        return Err(DomainError::new(ErrorKind::SerializationFailed));
    }
    let deadline = Instant::now() + IO_TIMEOUT;
    let pipe = open_client(&identity.pipe_name, deadline)
        .map_err(|error| failure(IoOperation::Read, &identity.pipe_name, error))?;
    let server_pid = verify_server_pipe(&pipe, &identity)?;
    unsafe {
        let _ = AllowSetForegroundWindow(server_pid);
    }
    let stop = CancellationToken::default();
    if exchange_request(&pipe, &identity.pipe_name, &bytes, &stop, deadline)? != 1 {
        return Err(DomainError::new(ErrorKind::CommandFailed));
    }
    send_receipt(&pipe, &identity.pipe_name, &stop, deadline)
}

pub(super) fn shutdown_running(namespace: &str) -> DomainResult<ShutdownOutcome> {
    let identity = Identity::current(namespace)?;
    if !primary_exists(&identity)? {
        return Ok(ShutdownOutcome::NotRunning);
    }
    let deadline = Instant::now() + IO_TIMEOUT;
    let pipe = match open_client(&identity.pipe_name, deadline) {
        Ok(pipe) => pipe,
        Err(_) if !primary_exists(&identity)? => return Ok(ShutdownOutcome::NotRunning),
        Err(error) => return Err(failure(IoOperation::Read, &identity.pipe_name, error)),
    };
    let server_pid = verify_server_pipe(&pipe, &identity)?;
    let process = (server_pid != std::process::id())
        .then(|| {
            unsafe {
                OpenProcess(
                    PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                    false,
                    server_pid,
                )
            }
            .map(owned)
            .map_err(|_| DomainError::new(ErrorKind::PermissionDenied))
        })
        .transpose()?;
    unsafe {
        let _ = AllowSetForegroundWindow(server_pid);
    }
    let bytes = serde_json::to_vec(&ShutdownRequest::default())
        .map_err(|_| DomainError::new(ErrorKind::SerializationFailed))?;
    let stop = CancellationToken::default();
    let response = exchange_request(&pipe, &identity.pipe_name, &bytes, &stop, deadline)?;
    let outcome = ShutdownOutcome::from_wire(response)?;
    send_receipt(&pipe, &identity.pipe_name, &stop, deadline)?;
    if outcome == ShutdownOutcome::Completed
        && let Some(process) = process
    {
        if unsafe { WaitForSingleObject(raw(&process), IO_TIMEOUT.as_millis() as u32) }
            != WAIT_OBJECT_0
        {
            return Err(DomainError::new(ErrorKind::CommandTimeout));
        }
        let mut code = 0;
        unsafe { GetExitCodeProcess(raw(&process), &mut code) }
            .map_err(|_| DomainError::new(ErrorKind::CommandFailed))?;
        if code != 0 {
            return Ok(ShutdownOutcome::Failed);
        }
    }
    Ok(outcome)
}

fn primary_exists(identity: &Identity) -> DomainResult<bool> {
    match unsafe {
        OpenMutexW(
            SYNCHRONIZATION_SYNCHRONIZE,
            false,
            PCWSTR(identity.mutex_name.as_ptr()),
        )
    } {
        Ok(handle) => {
            drop(owned(handle));
            Ok(true)
        }
        Err(error) if is_win32_error(&error, ERROR_FILE_NOT_FOUND.0) => Ok(false),
        Err(_) => Err(DomainError::new(ErrorKind::PermissionDenied)),
    }
}

fn serve(
    pipe: OwnedHandle,
    session: u32,
    stop: CancellationToken,
    sender: async_channel::Sender<ActivationRequest>,
    shutdowns: async_channel::Sender<ShutdownCall>,
) {
    while !stop.is_cancelled() {
        if let Err(error) = connect(&pipe, &stop) {
            let disconnected = error.raw_os_error().is_some_and(|code| {
                [
                    ERROR_NO_DATA.0,
                    ERROR_PIPE_NOT_CONNECTED.0,
                    ERROR_BROKEN_PIPE.0,
                ]
                .contains(&(code as u32))
            });
            if stop.is_cancelled() || !disconnected {
                break;
            }
            unsafe {
                let _ = DisconnectNamedPipe(raw(&pipe));
            }
            continue;
        }
        let deadline = Instant::now() + IO_TIMEOUT;
        let mut delivery = None;
        let response = (|| -> io::Result<u8> {
            let mut client_session = 0;
            unsafe { GetNamedPipeClientSessionId(raw(&pipe), &mut client_session) }
                .map_err(io_error)?;
            if client_session != session {
                return Ok(0);
            }
            let mut length = [0; 4];
            read_exact(&pipe, &mut length, &stop, deadline)?;
            let length = u32::from_le_bytes(length) as usize;
            if length == 0 || length > MAX_MESSAGE_BYTES {
                return Ok(0);
            }
            let mut bytes = vec![0; length];
            read_exact(&pipe, &mut bytes, &stop, deadline)?;
            if let Ok(request) = serde_json::from_slice::<ActivationRequest>(&bytes) {
                return Ok(u8::from(
                    request.validate().is_ok() && sender.try_send(request).is_ok(),
                ));
            }
            let request: ShutdownRequest =
                serde_json::from_slice(&bytes).map_err(io::Error::other)?;
            if request.validate().is_err() {
                return Ok(ShutdownOutcome::Failed.wire_code());
            }
            let (reply, replies) = std::sync::mpsc::sync_channel(1);
            let (delivered, receipt) = async_channel::bounded(1);
            if shutdowns
                .try_send(ShutdownCall {
                    reply,
                    delivery: receipt,
                    deadline,
                })
                .is_err()
            {
                return Ok(ShutdownOutcome::Failed.wire_code());
            }
            delivery = Some(delivered);
            Ok(replies
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap_or(ShutdownOutcome::Failed)
                .wire_code())
        })()
        .unwrap_or(0);
        let receipt = write_all(&pipe, &[response], &stop, deadline).and_then(|_| {
            let mut receipt = [0];
            read_exact(&pipe, &mut receipt, &stop, deadline)?;
            (receipt[0] == 1)
                .then_some(())
                .ok_or_else(|| io::Error::other("invalid IPC receipt"))
        });
        if let Some(delivery) = delivery {
            let _ = delivery.try_send(
                receipt.map_err(|error| failure(IoOperation::Read, "instance IPC", error)),
            );
        }
        unsafe {
            let _ = DisconnectNamedPipe(raw(&pipe));
        }
    }
}

fn new_overlapped() -> io::Result<(OwnedHandle, OVERLAPPED)> {
    let event = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
        .map(owned)
        .map_err(io_error)?;
    let operation = OVERLAPPED {
        hEvent: raw(&event),
        ..Default::default()
    };
    Ok((event, operation))
}

fn connect(pipe: &OwnedHandle, stop: &CancellationToken) -> io::Result<()> {
    let (event, mut operation) = new_overlapped()?;
    let result = unsafe { ConnectNamedPipe(raw(pipe), Some(&mut operation)) };
    if result
        .as_ref()
        .is_err_and(|error| is_win32_error(error, ERROR_PIPE_CONNECTED.0))
    {
        return Ok(());
    }
    complete(pipe, &event, &mut operation, result, stop, None).map(|_| ())
}

fn remaining_or_timeout(deadline: Instant) -> io::Result<Duration> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        Err(io::Error::from(io::ErrorKind::TimedOut))
    } else {
        Ok(remaining)
    }
}

fn open_client(name: &str, deadline: Instant) -> io::Result<OwnedHandle> {
    let name = wide_str(name);
    loop {
        match unsafe {
            CreateFileW(
                PCWSTR(name.as_ptr()),
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_MODE(0),
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                None,
            )
        } {
            Ok(handle) => return Ok(owned(handle)),
            Err(error) if is_win32_error(&error, ERROR_PIPE_BUSY.0) => {
                let remaining = remaining_or_timeout(deadline)?;
                if !unsafe {
                    WaitNamedPipeW(
                        PCWSTR(name.as_ptr()),
                        remaining.as_millis().min(u32::MAX as u128) as u32,
                    )
                }
                .as_bool()
                {
                    return Err(io::Error::last_os_error());
                }
            }
            Err(error) if is_win32_error(&error, ERROR_FILE_NOT_FOUND.0) => {
                std::thread::sleep(remaining_or_timeout(deadline)?.min(Duration::from_millis(10)));
            }
            Err(error) => return Err(io_error(error)),
        }
    }
}

fn overlapped_io(
    pipe: &OwnedHandle,
    stop: &CancellationToken,
    deadline: Instant,
    start: impl FnOnce(&mut OVERLAPPED) -> windows::core::Result<()>,
) -> io::Result<usize> {
    let (event, mut operation) = new_overlapped()?;
    let result = start(&mut operation);
    Ok(complete(pipe, &event, &mut operation, result, stop, Some(deadline))? as usize)
}

fn read_exact(
    pipe: &OwnedHandle,
    mut bytes: &mut [u8],
    stop: &CancellationToken,
    deadline: Instant,
) -> io::Result<()> {
    while !bytes.is_empty() {
        let count = overlapped_io(pipe, stop, deadline, |op| unsafe {
            ReadFile(raw(pipe), Some(bytes), None, Some(op))
        })?;
        if count == 0 {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        bytes = &mut bytes[count..];
    }
    Ok(())
}

fn write_all(
    pipe: &OwnedHandle,
    mut bytes: &[u8],
    stop: &CancellationToken,
    deadline: Instant,
) -> io::Result<()> {
    while !bytes.is_empty() {
        let count = overlapped_io(pipe, stop, deadline, |op| unsafe {
            WriteFile(raw(pipe), Some(bytes), None, Some(op))
        })?;
        if count == 0 {
            return Err(io::Error::from(io::ErrorKind::WriteZero));
        }
        bytes = &bytes[count..];
    }
    Ok(())
}

fn complete(
    pipe: &OwnedHandle,
    event: &OwnedHandle,
    operation: &mut OVERLAPPED,
    result: windows::core::Result<()>,
    stop: &CancellationToken,
    deadline: Option<Instant>,
) -> io::Result<u32> {
    if let Err(error) = result {
        if !is_win32_error(&error, ERROR_IO_PENDING.0) {
            return Err(io_error(error));
        }
        loop {
            let aborted = if stop.is_cancelled() {
                Some(io::ErrorKind::Interrupted)
            } else if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                Some(io::ErrorKind::TimedOut)
            } else {
                None
            };
            if let Some(kind) = aborted {
                cancel_operation(pipe, operation);
                return Err(io::Error::from(kind));
            }
            match unsafe { WaitForSingleObject(raw(event), 100) } {
                WAIT_OBJECT_0 => break,
                WAIT_TIMEOUT => continue,
                _ => {
                    let error = io::Error::last_os_error();
                    cancel_operation(pipe, operation);
                    return Err(error);
                }
            }
        }
    }
    let mut count = 0;
    unsafe { GetOverlappedResult(raw(pipe), operation, &mut count, false) }.map_err(io_error)?;
    Ok(count)
}

fn cancel_operation(pipe: &OwnedHandle, operation: &OVERLAPPED) {
    unsafe {
        let _ = CancelIoEx(raw(pipe), Some(operation));
        let mut ignored = 0;
        let _ = GetOverlappedResult(raw(pipe), operation, &mut ignored, true);
    }
}

fn session_id(pid: u32) -> io::Result<u32> {
    let mut session = 0;
    unsafe { ProcessIdToSessionId(pid, &mut session) }.map_err(io_error)?;
    Ok(session)
}

pub(super) fn current_sid() -> DomainResult<String> {
    current_user_sid_string()
}

fn failure(operation: IoOperation, path: &str, error: io::Error) -> DomainError {
    match error.kind() {
        io::ErrorKind::TimedOut => DomainError::new(ErrorKind::CommandTimeout),
        io::ErrorKind::Interrupted => DomainError::new(ErrorKind::Cancelled),
        io::ErrorKind::PermissionDenied => DomainError::new(ErrorKind::PermissionDenied),
        _ => io_failure(operation, Path::new(path), error),
    }
}
