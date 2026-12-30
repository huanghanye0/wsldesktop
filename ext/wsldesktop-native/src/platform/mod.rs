//! Platform helpers, hidden process execution with Job Objects, and UAC elevation.

pub mod fonts;
pub mod telemetry;
pub mod virtual_disk;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::runtime::command::{CommandLogRing, CommandOrigin, current_origin};
use crate::runtime::settings::unix_now_ms;

static TOKEN_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Output captured from an external CLI command.
#[derive(Debug, Clone, Default)]
pub struct CommandOutput {
    /// Exit code returned by the child process.
    pub exit_code: i32,
    /// Decoded stdout text.
    pub stdout: String,
    /// Decoded stderr text.
    pub stderr: String,
    /// Elapsed wall duration in milliseconds.
    pub duration_ms: u64,
    /// True when terminated due to timeout.
    pub timed_out: bool,
    /// True when terminated due to cancellation token.
    pub cancelled: bool,
}

impl CommandOutput {
    /// Returns true if the process exited cleanly with status code 0.
    pub fn success(&self) -> bool {
        self.exit_code == 0 && !self.timed_out && !self.cancelled
    }
}

/// Generates a unique monotonic hex identifier for temp files and migration journals.
pub fn unique_id() -> String {
    let seq = TOKEN_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{:016x}-{:06x}", unix_now_ms(), seq)
}

/// Resolves the app data directory and runtime mode (`"custom"`, `"portable"`, or `"standard"`).
pub fn resolve_data_dir(fallback: Option<PathBuf>) -> (PathBuf, String) {
    if let Ok(custom) = std::env::var("WSLDESKTOP_DATA_DIR") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            let path = PathBuf::from(trimmed);
            let path = if path.is_absolute() {
                path
            } else {
                std::env::current_dir()
                    .map(|cwd| cwd.join(&path))
                    .unwrap_or(path)
            };
            return (path, "custom".to_owned());
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
        && dir.join("portable.flag").exists()
    {
        return (dir.join("data"), "portable".to_owned());
    }
    if let Some(dir) = fallback {
        return (dir, "standard".to_owned());
    }
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        return (
            PathBuf::from(home).join(".wsldesktop"),
            "standard".to_owned(),
        );
    }
    (
        std::env::temp_dir().join("wsldesktop"),
        "standard".to_owned(),
    )
}

/// Returns the current executable path string.
pub fn current_exe_path() -> String {
    std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_default()
}

/// Returns the current OS username.
pub fn current_user() -> String {
    std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "unknown".to_owned())
}

/// Returns the current OS hostname.
pub fn current_hostname() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "localhost".to_owned())
}

/// Resolves a binary inside Windows `System32` (falling back to bare name).
pub fn system32_path(name: &str) -> PathBuf {
    if let Some(root) = std::env::var_os("SystemRoot") {
        let candidate = PathBuf::from(root).join("System32").join(name);
        if candidate.exists() {
            return candidate;
        }
    }
    PathBuf::from(name)
}

/// Decodes raw process output handling UTF-16LE (with or without BOM) and UTF-8.
pub fn decode_windows_output(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    // Heuristic: wsl.exe often emits un-BOMmed UTF-16LE where odd bytes are mostly 0.
    if bytes.len() >= 4 && bytes.len() % 2 == 0 {
        let sample_pairs = (bytes.len() / 2).min(64);
        let zero_high = (0..sample_pairs).filter(|i| bytes[i * 2 + 1] == 0).count();
        let zero_low = (0..sample_pairs).filter(|i| bytes[i * 2] == 0).count();
        let odd_zeros = zero_high * 4 >= sample_pairs * 3;
        let even_zeros = zero_low * 4 >= sample_pairs * 3;
        // Also require that the other byte position is not all zeros (not plain ASCII NUL padding).
        if odd_zeros && zero_low == 0 {
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .collect();
            return String::from_utf16_lossy(&units);
        }
        if even_zeros && zero_high == 0 {
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_be_bytes(*c))
                .collect();
            return String::from_utf16_lossy(&units);
        }
    }
    let utf8_lossy = String::from_utf8_lossy(bytes).into_owned();
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_owned();
    }
    // Not valid UTF-8: wsl.exe commonly emits UTF-16LE (often CJK without a BOM).
    // Pick the UTF-16 decoding only when it produces fewer replacement/control characters.
    let bad_score = |text: &str| -> usize {
        text.chars()
            .filter(|c| *c == '\u{FFFD}' || (c.is_control() && !matches!(c, '\n' | '\r' | '\t')))
            .count()
    };
    let mut best = utf8_lossy;
    let mut best_score = bad_score(&best);
    if bytes.len() >= 2 && bytes.len() % 2 == 0 {
        for be in [false, true] {
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| {
                    if be {
                        u16::from_be_bytes(*c)
                    } else {
                        u16::from_le_bytes(*c)
                    }
                })
                .collect();
            let candidate = String::from_utf16_lossy(&units);
            let score = bad_score(&candidate);
            if score < best_score {
                best = candidate;
                best_score = score;
            }
        }
    }
    best
}

/// Escapes a single argument according to Windows `CommandLineToArgvW` rules.
pub fn quote_windows_arg(arg: &str) -> String {
    if !arg.is_empty()
        && !arg
            .chars()
            .any(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '"'))
    {
        return arg.to_owned();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                for _ in 0..(backslashes * 2 + 1) {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            }
            _ => {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                backslashes = 0;
                out.push(ch);
            }
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

/// Builds a Windows command line string from program and args.
pub fn build_command_line(program: &str, args: &[String]) -> String {
    let mut cmd = quote_windows_arg(program);
    for arg in args {
        cmd.push(' ');
        cmd.push_str(&quote_windows_arg(arg));
    }
    cmd
}

/// Returns whether the process holds an elevated administrator token.
#[cfg(windows)]
pub fn is_elevated() -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elev = TOKEN_ELEVATION::default();
        let mut ret_len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elev as *mut _ as *mut _),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elev.TokenIsElevated != 0
    }
}

/// Non-Windows elevation stub.
#[cfg(not(windows))]
pub fn is_elevated() -> bool {
    false
}

/// Queries the Windows build number from registry (`CurrentBuildNumber`).
#[cfg(windows)]
pub fn windows_build() -> Option<u32> {
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::w;

    let mut buf = [0u16; 64];
    let mut size = (buf.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"),
            w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
    };
    if status.0 != 0 {
        return None;
    }
    let len = (size as usize / 2).saturating_sub(1);
    String::from_utf16_lossy(&buf[..len]).trim().parse().ok()
}

/// Non-Windows build number stub.
#[cfg(not(windows))]
pub fn windows_build() -> Option<u32> {
    None
}

/// Returns available free bytes on the volume hosting `path`.
#[cfg(windows)]
pub fn free_disk_bytes(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows::core::PCWSTR;

    let mut probe = path;
    while !probe.exists() {
        probe = probe.parent()?;
    }
    let wide: Vec<u16> = probe.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free_caller = 0u64;
    let ok = unsafe {
        GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut free_caller), None, None).is_ok()
    };
    ok.then_some(free_caller)
}

/// Non-Windows free disk space stub.
#[cfg(not(windows))]
pub fn free_disk_bytes(_path: &Path) -> Option<u64> {
    None
}

/// Opens a local file or folder in its default Windows shell handler.
#[cfg(windows)]
pub fn open_in_file_manager(path: &str) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::PCWSTR;

    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("ERR_INVALID_ARGUMENT: path is required".to_owned());
    }
    if !Path::new(trimmed).is_absolute() {
        return Err(format!(
            "ERR_INVALID_ARGUMENT: path must be absolute: {trimmed}"
        ));
    }
    let mut text = trimmed.replace('/', "\\");
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        text = format!(r"\\{rest}");
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        text = rest.to_owned();
    }
    let file_w: Vec<u16> = std::ffi::OsStr::new(&text)
        .encode_wide()
        .chain(Some(0))
        .collect();
    let op_w: Vec<u16> = "open\0".encode_utf16().collect();
    let result = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(op_w.as_ptr()),
            PCWSTR(file_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    let code = result.0 as isize;
    if code > 32 {
        return Ok(());
    }
    // Directory opens must not depend on the shell association; fall back to launching Explorer directly.
    if Path::new(&text).is_dir() || text.starts_with(r"\\") {
        let launched = std::process::Command::new("explorer.exe")
            .arg(&text)
            .spawn();
        if launched.is_ok() {
            return Ok(());
        }
    }
    let detail = match code {
        0 => "out of memory",
        2 => "file not found",
        3 => "path not found",
        5 => "access denied",
        26 => "sharing violation",
        31 => "no application is associated with this path",
        32 => "shell library not found",
        _ => "shell launch failed",
    };
    Err(format!(
        "ERR_IO: failed to open `{trimmed}`: {detail} (code {code})"
    ))
}

/// Non-Windows stub for opening local paths.
#[cfg(not(windows))]
pub fn open_in_file_manager(_path: &str) -> Result<(), String> {
    Err("ERR_UNSUPPORTED_PLATFORM: opening paths requires Windows".to_owned())
}

/// Runs a command hidden with `CREATE_NO_WINDOW`, a kill-on-close Job Object, and pipes.
#[cfg(windows)]
pub fn run_hidden_command_raw(
    program: &str,
    args: &[String],
    env_overrides: Option<&HashMap<String, String>>,
    stdin_bytes: Option<&[u8]>,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<CommandOutput, String> {
    run_hidden_command_raw_impl(
        program,
        args,
        env_overrides,
        stdin_bytes,
        timeout,
        cancel,
        None,
    )
}

/// Windows implementation shared by raw and streaming command execution.
#[cfg(windows)]
fn run_hidden_command_raw_impl(
    program: &str,
    args: &[String],
    env_overrides: Option<&HashMap<String, String>>,
    stdin_bytes: Option<&[u8]>,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
    mut on_line: Option<&mut dyn FnMut(&str)>,
) -> Result<CommandOutput, String> {
    use std::io::Write;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::FromRawHandle;
    use windows::Win32::Foundation::{
        CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0,
    };
    use windows::Win32::Security::SECURITY_ATTRIBUTES;
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject,
    };
    use windows::Win32::System::Pipes::CreatePipe;
    use windows::Win32::System::Threading::{
        CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, GetExitCodeProcess,
        PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOW, WaitForSingleObject,
    };
    use windows::core::PWSTR;

    struct OwnedHandle(HANDLE);
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    let started = Instant::now();
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: true.into(),
    };

    let mut stdout_r = HANDLE::default();
    let mut stdout_w = HANDLE::default();
    unsafe {
        CreatePipe(&mut stdout_r, &mut stdout_w, Some(&sa), 64 * 1024)
            .map_err(|e| format!("ERR_IO: stdout pipe failed: {e}"))?;
        let _ = SetHandleInformation(stdout_r, HANDLE_FLAG_INHERIT.0, Default::default());
    }
    let stdout_r = OwnedHandle(stdout_r);
    let stdout_w = OwnedHandle(stdout_w);

    let mut stderr_r = HANDLE::default();
    let mut stderr_w = HANDLE::default();
    unsafe {
        CreatePipe(&mut stderr_r, &mut stderr_w, Some(&sa), 64 * 1024)
            .map_err(|e| format!("ERR_IO: stderr pipe failed: {e}"))?;
        let _ = SetHandleInformation(stderr_r, HANDLE_FLAG_INHERIT.0, Default::default());
    }
    let stderr_r = OwnedHandle(stderr_r);
    let stderr_w = OwnedHandle(stderr_w);

    let mut stdin_r = HANDLE::default();
    let mut stdin_w = HANDLE::default();
    unsafe {
        CreatePipe(&mut stdin_r, &mut stdin_w, Some(&sa), 16 * 1024)
            .map_err(|e| format!("ERR_IO: stdin pipe failed: {e}"))?;
        let _ = SetHandleInformation(stdin_w, HANDLE_FLAG_INHERIT.0, Default::default());
    }
    let stdin_r = OwnedHandle(stdin_r);
    let stdin_w_raw = stdin_w;

    // Create a Job Object configured to kill all descendants when closed or terminated.
    let job = unsafe {
        CreateJobObjectW(None, None).map_err(|e| format!("ERR_IO: CreateJobObjectW failed: {e}"))?
    };
    let job = OwnedHandle(job);
    let mut job_info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    job_info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    unsafe {
        if let Err(e) = SetInformationJobObject(
            job.0,
            JobObjectExtendedLimitInformation,
            &job_info as *const _ as *const _,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        ) {
            return Err(format!("ERR_IO: failed to configure job object: {e}"));
        }
    }

    let env_block: Option<Vec<u16>> = env_overrides.map(|overrides| {
        let mut merged: HashMap<String, String> = std::env::vars().collect();
        for (k, v) in overrides {
            merged.insert(k.clone(), v.clone());
        }
        let mut block = Vec::new();
        for (k, v) in merged {
            let line = format!("{k}={v}");
            block.extend(std::ffi::OsStr::new(&line).encode_wide());
            block.push(0);
        }
        block.push(0);
        block
    });

    let mut cmd_wide: Vec<u16> = std::ffi::OsStr::new(&build_command_line(program, args))
        .encode_wide()
        .chain(Some(0))
        .collect();

    let si = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        dwFlags: STARTF_USESTDHANDLES,
        hStdInput: stdin_r.0,
        hStdOutput: stdout_w.0,
        hStdError: stderr_w.0,
        ..Default::default()
    };

    let mut pi = PROCESS_INFORMATION::default();
    let mut flags = CREATE_NO_WINDOW;
    if env_block.is_some() {
        flags |= CREATE_UNICODE_ENVIRONMENT;
    }

    let spawn_res = unsafe {
        CreateProcessW(
            None,
            Some(PWSTR(cmd_wide.as_mut_ptr())),
            None,
            None,
            true,
            flags,
            env_block.as_ref().map(|b| b.as_ptr() as *const _),
            None,
            &si,
            &mut pi,
        )
    };
    if let Err(e) = spawn_res {
        unsafe {
            let _ = CloseHandle(stdin_w_raw);
        }
        return Err(format!(
            "ERR_COMMAND_FAILED: failed to launch {program}: {e}"
        ));
    }
    let process = OwnedHandle(pi.hProcess);
    let _thread = OwnedHandle(pi.hThread);
    let assigned = unsafe { AssignProcessToJobObject(job.0, process.0) };
    if let Err(e) = assigned {
        unsafe {
            let _ = TerminateJobObject(job.0, 1);
            let _ = WaitForSingleObject(process.0, 2000);
        }
        return Err(format!(
            "ERR_IO: failed to attach child process to job object: {e}"
        ));
    }
    // Close child-side pipe ends in parent so reader threads observe EOF cleanly.
    drop(stdin_r);
    drop(stdout_w);
    drop(stderr_w);

    // Feed stdin if requested, then close write end immediately.
    let mut stdin_error: Option<String> = None;
    if let Some(bytes) = stdin_bytes {
        let mut stdin_file = unsafe { std::fs::File::from_raw_handle(stdin_w_raw.0) };
        if let Err(e) = stdin_file.write_all(bytes) {
            stdin_error = Some(e.to_string());
        } else if let Err(e) = stdin_file.flush() {
            stdin_error = Some(e.to_string());
        }
        drop(stdin_file);
    } else {
        unsafe {
            let _ = CloseHandle(stdin_w_raw);
        }
    }

    // Drain stdout and stderr concurrently to avoid pipe deadlocks.
    let out_raw = stdout_r.0.0 as usize;
    let err_raw = stderr_r.0.0 as usize;
    std::mem::forget(stdout_r);
    std::mem::forget(stderr_r);
    let (line_tx, line_rx) = if on_line.is_some() {
        let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
        (Some(tx), Some(rx))
    } else {
        (None, None)
    };
    fn drain_pipe(
        raw: usize,
        tx: Option<std::sync::mpsc::Sender<Vec<u8>>>,
        capacity: usize,
    ) -> Vec<u8> {
        use std::io::{BufRead, BufReader};
        let file = unsafe { std::fs::File::from_raw_handle(raw as *mut _) };
        let mut reader = BufReader::new(file);
        let mut full = Vec::with_capacity(capacity);
        let mut line = Vec::new();
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) => break,
                Ok(_) => {
                    full.extend_from_slice(&line);
                    if let Some(sender) = &tx {
                        let _ = sender.send(line.clone());
                    }
                }
                Err(_) => break,
            }
        }
        full
    }
    let stdout_tx = line_tx.clone();
    let stderr_tx = line_tx;
    let stdout_thread = std::thread::spawn(move || drain_pipe(out_raw, stdout_tx, 4096));
    let stderr_thread = std::thread::spawn(move || drain_pipe(err_raw, stderr_tx, 1024));

    let mut timed_out = false;
    let mut cancelled = false;
    loop {
        if let (Some(rx), Some(cb)) = (&line_rx, on_line.as_mut()) {
            while let Ok(chunk) = rx.try_recv() {
                let text = decode_windows_output(&chunk);
                for line in text.lines() {
                    (**cb)(line);
                }
            }
        }
        let wait = unsafe { WaitForSingleObject(process.0, 50) };
        if wait == WAIT_OBJECT_0 {
            break;
        }
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            cancelled = true;
            unsafe {
                let _ = TerminateJobObject(job.0, 1);
            }
            break;
        }
        if started.elapsed() >= timeout {
            timed_out = true;
            unsafe {
                let _ = TerminateJobObject(job.0, 1);
            }
            break;
        }
    }
    if timed_out || cancelled {
        unsafe {
            let _ = WaitForSingleObject(process.0, 2000);
        }
    }

    let mut exit_code = 1u32;
    unsafe {
        let _ = GetExitCodeProcess(process.0, &mut exit_code);
    }
    let out_bytes = stdout_thread.join().unwrap_or_default();
    let err_bytes = stderr_thread.join().unwrap_or_default();
    if let (Some(rx), Some(cb)) = (&line_rx, on_line.as_mut()) {
        while let Ok(chunk) = rx.try_recv() {
            let text = decode_windows_output(&chunk);
            for line in text.lines() {
                (**cb)(line);
            }
        }
    }
    if let Some(e) = stdin_error {
        return Err(format!("ERR_IO: failed to write command stdin: {e}"));
    }

    Ok(CommandOutput {
        exit_code: exit_code as i32,
        stdout: decode_windows_output(&out_bytes),
        stderr: decode_windows_output(&err_bytes),
        duration_ms: started.elapsed().as_millis() as u64,
        timed_out,
        cancelled,
    })
}

/// Non-Windows stub returning `ERR_UNSUPPORTED_PLATFORM`.
#[cfg(not(windows))]
pub fn run_hidden_command_raw(
    _program: &str,
    _args: &[String],
    _env_overrides: Option<&HashMap<String, String>>,
    _stdin_bytes: Option<&[u8]>,
    _timeout: Duration,
    _cancel: Option<&AtomicBool>,
) -> Result<CommandOutput, String> {
    Err(
        "ERR_UNSUPPORTED_PLATFORM: hidden command execution is only supported on Windows"
            .to_owned(),
    )
}

/// Records a hidden command result in the command log ring.
#[allow(clippy::too_many_arguments)]
fn record_hidden_command_result(
    log_ring: &CommandLogRing,
    engine: &str,
    origin: CommandOrigin,
    program: &str,
    args: &[String],
    stdin_bytes: Option<&[u8]>,
    task_id: Option<u64>,
    res: &Result<CommandOutput, String>,
) {
    let stdin_len = stdin_bytes.map(|b| b.len() as u64).unwrap_or(0);
    match res {
        Ok(out) => {
            log_ring.record(
                engine,
                origin,
                !out.success(),
                program,
                args,
                Some(out.exit_code),
                out.duration_ms,
                &out.stdout,
                &out.stderr,
                stdin_len,
                task_id,
                unix_now_ms(),
            );
        }
        Err(err) => {
            log_ring.record(
                engine,
                origin,
                true,
                program,
                args,
                None,
                0,
                "",
                err,
                stdin_len,
                task_id,
                unix_now_ms(),
            );
        }
    }
}

/// Executes a hidden command and records its redacted result in `log_ring`.
#[allow(clippy::too_many_arguments)]
pub fn run_hidden_command(
    log_ring: &CommandLogRing,
    engine: &str,
    program: &str,
    args: &[String],
    env_overrides: Option<&HashMap<String, String>>,
    stdin_bytes: Option<&[u8]>,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
    task_id: Option<u64>,
) -> Result<CommandOutput, String> {
    let origin = current_origin();
    let res = run_hidden_command_raw(program, args, env_overrides, stdin_bytes, timeout, cancel);
    record_hidden_command_result(
        log_ring,
        engine,
        origin,
        program,
        args,
        stdin_bytes,
        task_id,
        &res,
    );
    res
}

/// Executes a hidden command and invokes `on_line` for each stdout/stderr line as it arrives.
#[allow(clippy::too_many_arguments)]
pub fn run_hidden_command_streaming(
    log_ring: &CommandLogRing,
    engine: &str,
    program: &str,
    args: &[String],
    env_overrides: Option<&HashMap<String, String>>,
    stdin_bytes: Option<&[u8]>,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
    task_id: Option<u64>,
    on_line: &mut dyn FnMut(&str),
) -> Result<CommandOutput, String> {
    let origin = current_origin();
    #[cfg(windows)]
    let res = run_hidden_command_raw_impl(
        program,
        args,
        env_overrides,
        stdin_bytes,
        timeout,
        cancel,
        Some(on_line),
    );
    #[cfg(not(windows))]
    let res: Result<CommandOutput, String> = {
        let _ = (
            program,
            args,
            env_overrides,
            stdin_bytes,
            timeout,
            cancel,
            on_line,
        );
        Err(
            "ERR_UNSUPPORTED_PLATFORM: hidden command execution is only supported on Windows"
                .to_owned(),
        )
    };
    record_hidden_command_result(
        log_ring,
        engine,
        origin,
        program,
        args,
        stdin_bytes,
        task_id,
        &res,
    );
    res
}

/// Fixed elevated action variants executed via a generated PowerShell script with `runas`.
pub enum ElevatedAction {
    /// Enable WSL and VirtualMachinePlatform via DISM.
    EnableWslFeatures,
    /// Run `wsl.exe --update`.
    UpdateWsl,
    /// Run legacy `Optimize-VHD -Path <vhdx> -Mode Full`.
    OptimizeVhdx(PathBuf),
    /// Install a legacy Appx package via `Add-AppxPackage`.
    AddAppxPackage(PathBuf),
}

/// Runs an elevated Windows operation using a fixed PowerShell script and `ShellExecuteExW("runas")`.
#[cfg(windows)]
pub fn run_elevated(
    data_dir: &Path,
    log_ring: &CommandLogRing,
    action: ElevatedAction,
    task_id: Option<u64>,
) -> Result<CommandOutput, String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::{
        CloseHandle, GetLastError, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    use windows::core::PCWSTR;

    let started = Instant::now();
    let elevated_dir = data_dir.join("elevated");
    std::fs::create_dir_all(&elevated_dir)
        .map_err(|e| format!("ERR_IO: failed to create elevated dir: {e}"))?;
    let id = unique_id();
    let script_path = elevated_dir.join(format!("{id}.ps1"));
    let out_path = elevated_dir.join(format!("{id}.out.log"));
    let err_path = elevated_dir.join(format!("{id}.err.log"));
    let code_path = elevated_dir.join(format!("{id}.code"));

    let ps_escape = |s: &str| s.replace('\'', "''");
    let out_esc = ps_escape(&out_path.display().to_string());
    let err_esc = ps_escape(&err_path.display().to_string());
    let code_esc = ps_escape(&code_path.display().to_string());

    let body = match &action {
        ElevatedAction::EnableWslFeatures => format!(
            "$p1 = Start-Process -FilePath 'dism.exe' -ArgumentList '/Online','/Enable-Feature','/FeatureName:Microsoft-Windows-Subsystem-Linux','/All','/NoRestart' -Wait -PassThru -RedirectStandardOutput '{out_esc}' -RedirectStandardError '{err_esc}'\n\
             $p2 = Start-Process -FilePath 'dism.exe' -ArgumentList '/Online','/Enable-Feature','/FeatureName:VirtualMachinePlatform','/All','/NoRestart' -Wait -PassThru -RedirectStandardOutput '{out_esc}.2' -RedirectStandardError '{err_esc}.2'\n\
             $code = 0\n\
             foreach ($c in @($p1.ExitCode, $p2.ExitCode)) {{\n\
               if ($c -ne 0 -and $c -ne 3010) {{ $code = $c; break }}\n\
               if ($c -eq 3010) {{ $code = 3010 }}\n\
             }}\n\
             Set-Content -Path '{code_esc}' -Value $code -NoNewline\n"
        ),
        ElevatedAction::UpdateWsl => format!(
            "$p = Start-Process -FilePath 'wsl.exe' -ArgumentList '--update' -Wait -PassThru -RedirectStandardOutput '{out_esc}' -RedirectStandardError '{err_esc}'\n\
             Set-Content -Path '{code_esc}' -Value $p.ExitCode -NoNewline\n"
        ),
        ElevatedAction::OptimizeVhdx(path) => {
            let p_esc = ps_escape(&path.display().to_string());
            format!(
                "try {{\n\
                   Optimize-VHD -Path '{p_esc}' -Mode Full -ErrorAction Stop *>> '{out_esc}'\n\
                   Set-Content -Path '{code_esc}' -Value 0 -NoNewline\n\
                 }} catch {{\n\
                   $_.Exception.Message | Out-File -FilePath '{err_esc}' -Encoding utf8\n\
                   Set-Content -Path '{code_esc}' -Value 1 -NoNewline\n\
                 }}\n"
            )
        }
        ElevatedAction::AddAppxPackage(path) => {
            let p_esc = ps_escape(&path.display().to_string());
            format!(
                "try {{\n\
                   Add-AppxPackage -Path '{p_esc}' -ErrorAction Stop *>> '{out_esc}'\n\
                   Set-Content -Path '{code_esc}' -Value 0 -NoNewline\n\
                 }} catch {{\n\
                   $_.Exception.Message | Out-File -FilePath '{err_esc}' -Encoding utf8\n\
                   Set-Content -Path '{code_esc}' -Value 1 -NoNewline\n\
                 }}\n"
            )
        }
    };

    std::fs::write(&script_path, body)
        .map_err(|e| format!("ERR_IO: failed to write elevated script: {e}"))?;

    let ps_exe = system32_path("WindowsPowerShell\\v1.0\\powershell.exe");
    let params = format!(
        "-NoProfile -ExecutionPolicy Bypass -File {}",
        quote_windows_arg(&script_path.display().to_string())
    );
    let verb_w: Vec<u16> = std::ffi::OsStr::new("runas")
        .encode_wide()
        .chain(Some(0))
        .collect();
    let file_w: Vec<u16> = ps_exe.as_os_str().encode_wide().chain(Some(0)).collect();
    let params_w: Vec<u16> = std::ffi::OsStr::new(&params)
        .encode_wide()
        .chain(Some(0))
        .collect();

    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: PCWSTR(verb_w.as_ptr()),
        lpFile: PCWSTR(file_w.as_ptr()),
        lpParameters: PCWSTR(params_w.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };

    let launch_res = unsafe { ShellExecuteExW(&mut info) };
    if launch_res.is_err() {
        let err = unsafe { GetLastError() };
        let _ = std::fs::remove_file(&script_path);
        if err.0 == 1223 {
            return Err("ERR_UAC_CANCELLED: user cancelled administrator elevation".to_owned());
        }
        return Err(format!(
            "ERR_COMMAND_FAILED: ShellExecuteExW failed (code {})",
            err.0
        ));
    }

    if !info.hProcess.is_invalid() {
        let wait = unsafe { WaitForSingleObject(info.hProcess, 10 * 60 * 1000) };
        let mut proc_exit = 0u32;
        if wait == WAIT_OBJECT_0 {
            unsafe {
                let _ = GetExitCodeProcess(info.hProcess, &mut proc_exit);
            }
        }
        unsafe {
            let _ = CloseHandle(info.hProcess);
        }
        if wait == WAIT_TIMEOUT {
            let _ = std::fs::remove_file(&script_path);
            return Err(
                "ERR_TIMEOUT: administrator elevation did not complete within 10 minutes"
                    .to_owned(),
            );
        }
        if wait == WAIT_FAILED {
            let _ = std::fs::remove_file(&script_path);
            return Err("ERR_COMMAND_FAILED: failed to wait for elevated process".to_owned());
        }
    }

    let exit_code: i32 = std::fs::read_to_string(&code_path)
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(1);
    let mut stdout = std::fs::read(&out_path)
        .map(|b| decode_windows_output(&b))
        .unwrap_or_default();
    let mut stderr = std::fs::read(&err_path)
        .map(|b| decode_windows_output(&b))
        .unwrap_or_default();
    if let Ok(b2) = std::fs::read(format!("{}.2", out_path.display())) {
        stdout.push('\n');
        stdout.push_str(&decode_windows_output(&b2));
    }
    if let Ok(b2) = std::fs::read(format!("{}.2", err_path.display())) {
        stderr.push('\n');
        stderr.push_str(&decode_windows_output(&b2));
    }

    // Best-effort cleanup of temp scripts and logs.
    for p in [&script_path, &out_path, &err_path, &code_path] {
        let _ = std::fs::remove_file(p);
    }
    let _ = std::fs::remove_file(format!("{}.2", out_path.display()));
    let _ = std::fs::remove_file(format!("{}.2", err_path.display()));

    let output = CommandOutput {
        exit_code,
        stdout,
        stderr,
        duration_ms: started.elapsed().as_millis() as u64,
        timed_out: false,
        cancelled: false,
    };
    let action_label = match action {
        ElevatedAction::EnableWslFeatures => "enable-features",
        ElevatedAction::UpdateWsl => "wsl-update",
        ElevatedAction::OptimizeVhdx(_) => "optimize-vhd",
        ElevatedAction::AddAppxPackage(_) => "add-appx",
    };
    log_ring.record(
        "elevated",
        current_origin(),
        !output.success() && output.exit_code != 3010,
        "powershell.exe",
        &[action_label.to_owned()],
        Some(output.exit_code),
        output.duration_ms,
        &output.stdout,
        &output.stderr,
        0,
        task_id,
        unix_now_ms(),
    );
    Ok(output)
}

/// Non-Windows stub for elevated execution.
#[cfg(not(windows))]
pub fn run_elevated(
    _data_dir: &Path,
    _log_ring: &CommandLogRing,
    _action: ElevatedAction,
    _task_id: Option<u64>,
) -> Result<CommandOutput, String> {
    Err("ERR_UNSUPPORTED_PLATFORM: elevated operations require Windows".to_owned())
}
