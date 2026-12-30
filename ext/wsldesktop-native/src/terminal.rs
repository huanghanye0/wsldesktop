//! ConPTY terminal session management and external terminal launcher.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::api::{StreamMessage, TerminalTarget};
use crate::platform::{build_command_line, system32_path};
use crate::runtime::command::CommandLogRing;
#[cfg(windows)]
use crate::runtime::command::CommandOrigin;
#[cfg(windows)]
use crate::runtime::settings::unix_now_ms;
use crate::runtime::settings::validate_terminal_template;
use crate::wslc::locate_wslc;
use crate::wslc::resources::build_run_args;

/// Builds `(program, args)` for a [`TerminalTarget`].
pub fn resolve_target_command(target: &TerminalTarget) -> Result<(String, Vec<String>), String> {
    let wsl = system32_path("wsl.exe").display().to_string();
    match target.kind.as_str() {
        "defaultWsl" => Ok((wsl, Vec::new())),
        "wslDistro" => {
            let name = target
                .distro
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "ERR_INVALID_ARGUMENT: distro name required".to_owned())?;
            Ok((wsl, vec!["--distribution".to_owned(), name.to_owned()]))
        }
        "wslcSession" => {
            let exe = locate_wslc()
                .ok_or_else(|| "ERR_WSLC_NOT_INSTALLED: wslc.exe not found".to_owned())?
                .display()
                .to_string();
            let session = target
                .session
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "ERR_INVALID_ARGUMENT: session name required".to_owned())?;
            Ok((
                exe,
                vec![
                    "--session".to_owned(),
                    session.to_owned(),
                    "system".to_owned(),
                    "session".to_owned(),
                    "shell".to_owned(),
                ],
            ))
        }
        "wslcContainer" => {
            let exe = locate_wslc()
                .ok_or_else(|| "ERR_WSLC_NOT_INSTALLED: wslc.exe not found".to_owned())?
                .display()
                .to_string();
            let session = target
                .session
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "ERR_INVALID_ARGUMENT: session name required".to_owned())?;
            let id = target
                .container_id
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "ERR_INVALID_ARGUMENT: container id required".to_owned())?;
            Ok((
                exe,
                vec![
                    "--session".to_owned(),
                    session.to_owned(),
                    "exec".to_owned(),
                    "-i".to_owned(),
                    "-t".to_owned(),
                    id.to_owned(),
                    "/bin/sh".to_owned(),
                    "-c".to_owned(),
                    "if command -v bash >/dev/null 2>&1; then exec bash; else exec sh; fi"
                        .to_owned(),
                ],
            ))
        }
        "wslcRun" => {
            let exe = locate_wslc()
                .ok_or_else(|| "ERR_WSLC_NOT_INSTALLED: wslc.exe not found".to_owned())?
                .display()
                .to_string();
            let session = target
                .session
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "ERR_INVALID_ARGUMENT: session name required".to_owned())?;
            let mut opts = target
                .run_options
                .clone()
                .ok_or_else(|| "ERR_INVALID_ARGUMENT: runOptions required".to_owned())?;
            opts.interactive = true;
            Ok((exe, build_run_args(session, &opts)?))
        }
        other => Err(format!(
            "ERR_INVALID_ARGUMENT: unknown terminal target `{other}`"
        )),
    }
}

/// Launches an external terminal (`wtReuse`, `wtNew`, `conhost`, or `custom`).
pub fn open_external_terminal(
    target: &TerminalTarget,
    profile: &str,
    template: Option<&str>,
    log_ring: Option<&CommandLogRing>,
) -> Result<(), String> {
    let (program, args) = resolve_target_command(target)?;
    let cmd_str = build_command_line(&program, &args);

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;

        let record_fallback = |reason: &str| {
            if let Some(ring) = log_ring {
                ring.record(
                    "terminal",
                    CommandOrigin::UserOperation,
                    true,
                    profile,
                    std::slice::from_ref(&program),
                    None,
                    0,
                    "",
                    reason,
                    0,
                    None,
                    unix_now_ms(),
                );
            }
        };
        let launch_conhost = |reason: &str| -> Result<(), String> {
            record_fallback(reason);
            Command::new("conhost.exe")
                .arg(&program)
                .args(&args)
                .creation_flags(CREATE_NEW_CONSOLE)
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("ERR_COMMAND_FAILED: failed to launch conhost.exe: {e}"))
        };

        match profile {
            "wtReuse" | "wtNew" => {
                let win_id = if profile == "wtReuse" { "0" } else { "-1" };
                let escaped_prog = program.replace(';', r"\;");
                let escaped_args: Vec<String> =
                    args.iter().map(|a| a.replace(';', r"\;")).collect();
                let wt_res = Command::new("wt.exe")
                    .args(["-w", win_id, "new-tab", "--"])
                    .arg(escaped_prog)
                    .args(escaped_args)
                    .creation_flags(CREATE_NO_WINDOW)
                    .spawn();
                if let Err(e) = wt_res {
                    return launch_conhost(&format!(
                        "wt.exe launch failed ({e}); fell back to conhost.exe"
                    ));
                }
                Ok(())
            }
            "custom" => {
                let tpl = template.unwrap_or("").trim();
                validate_terminal_template(tpl)?;
                let expanded = tpl.replace("{command}", &cmd_str);
                let res = Command::new(system32_path("cmd.exe"))
                    .args(["/C", &expanded])
                    .creation_flags(CREATE_NO_WINDOW)
                    .spawn();
                if let Err(e) = res {
                    return launch_conhost(&format!(
                        "custom terminal launch failed ({e}); fell back to conhost.exe"
                    ));
                }
                Ok(())
            }
            _ => launch_conhost("unknown terminal profile; fell back to conhost.exe"),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (cmd_str, profile, template, log_ring);
        Err("ERR_UNSUPPORTED_PLATFORM: external terminal requires Windows".to_owned())
    }
}

/// Inner cross-platform handle for an active ConPTY session.
pub struct ConPtyInner {
    write_tx: async_channel::Sender<Vec<u8>>,
    closed: Arc<AtomicBool>,
    #[cfg(windows)]
    pty: std::sync::Mutex<Option<WindowsPtyHandle>>,
}

#[cfg(windows)]
struct WindowsPtyHandle {
    hpc: windows::Win32::System::Console::HPCON,
    job: windows::Win32::Foundation::HANDLE,
    process: windows::Win32::Foundation::HANDLE,
    thread: windows::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
unsafe impl Send for WindowsPtyHandle {}

#[cfg(windows)]
impl WindowsPtyHandle {
    fn close_all(self) {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Console::ClosePseudoConsole;
        use windows::Win32::System::JobObjects::TerminateJobObject;
        unsafe {
            ClosePseudoConsole(self.hpc);
            let _ = TerminateJobObject(self.job, 0);
            let _ = CloseHandle(self.job);
            let _ = CloseHandle(self.thread);
            let _ = CloseHandle(self.process);
        }
    }
}

impl ConPtyInner {
    /// Spawns a ConPTY session with batched 8 KiB / 16 ms output delivery.
    #[cfg(windows)]
    pub fn spawn(
        target: &TerminalTarget,
        cols: u32,
        rows: u32,
        emit: impl Fn(StreamMessage) + Send + 'static,
    ) -> Result<Self, String> {
        use std::io::{Read, Write};
        use std::os::windows::ffi::OsStrExt;
        use std::os::windows::io::FromRawHandle;
        use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
        use windows::Win32::Security::SECURITY_ATTRIBUTES;
        use windows::Win32::System::Console::{COORD, CreatePseudoConsole};
        use windows::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };
        use windows::Win32::System::Pipes::CreatePipe;
        use windows::Win32::System::Threading::{
            CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
            EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, InitializeProcThreadAttributeList,
            LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION,
            STARTF_USESTDHANDLES, STARTUPINFOEXW, UpdateProcThreadAttribute, WaitForSingleObject,
        };
        use windows::core::PWSTR;

        let (program, args) = resolve_target_command(target)?;
        let c = cols.clamp(20, 500) as i16;
        let r = rows.clamp(5, 200) as i16;

        let mut in_r = HANDLE::default();
        let mut in_w = HANDLE::default();
        let mut out_r = HANDLE::default();
        let mut out_w = HANDLE::default();

        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: std::ptr::null_mut(),
            bInheritHandle: windows::core::BOOL(1),
        };
        unsafe {
            CreatePipe(&mut in_r, &mut in_w, Some(&sa), 0)
                .map_err(|e| format!("ERR_IO: ConPTY input pipe failed: {e}"))?;
            if let Err(e) = CreatePipe(&mut out_r, &mut out_w, Some(&sa), 0) {
                let _ = CloseHandle(in_r);
                let _ = CloseHandle(in_w);
                return Err(format!("ERR_IO: ConPTY output pipe failed: {e}"));
            }
        }
        let size = COORD { X: c, Y: r };
        let hpc = match unsafe { CreatePseudoConsole(size, in_r, out_w, 0) } {
            Ok(h) => h,
            Err(e) => {
                unsafe {
                    let _ = CloseHandle(in_r);
                    let _ = CloseHandle(in_w);
                    let _ = CloseHandle(out_r);
                    let _ = CloseHandle(out_w);
                }
                return Err(format!("ERR_IO: CreatePseudoConsole failed: {e}"));
            }
        };
        // Keep in_r/out_w alive for a moment (ConPTY duplicates internally).
        // ConPTY duplicates the handles it needs; close child ends immediately.
        unsafe {
            let _ = CloseHandle(in_r);
            let _ = CloseHandle(out_w);
        }
        let mut attr_size = 0usize;
        unsafe {
            let _ = InitializeProcThreadAttributeList(None, 1, None, &mut attr_size);
        }
        let mut attr_buf = vec![0u8; attr_size];
        let attr_list = LPPROC_THREAD_ATTRIBUTE_LIST(attr_buf.as_mut_ptr() as *mut _);
        unsafe {
            InitializeProcThreadAttributeList(Some(attr_list), 1, None, &mut attr_size)
                .map_err(|e| format!("ERR_IO: InitializeProcThreadAttributeList failed: {e}"))?;
            let update_res = UpdateProcThreadAttribute(
                attr_list,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                Some(hpc.0 as *const _),
                std::mem::size_of::<isize>(),
                None,
                None,
            );
            if let Err(e) = update_res {
                DeleteProcThreadAttributeList(attr_list);
                return Err(format!("ERR_IO: UpdateProcThreadAttribute failed: {e}"));
            }
        }

        let mut si = STARTUPINFOEXW::default();
        si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        // Prevent the child from inheriting the parent's stdio handles; the pseudoconsole owns them.
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        si.StartupInfo.hStdInput = INVALID_HANDLE_VALUE;
        si.StartupInfo.hStdOutput = INVALID_HANDLE_VALUE;
        si.StartupInfo.hStdError = INVALID_HANDLE_VALUE;
        si.lpAttributeList = attr_list;

        let cmdline = build_command_line(&program, &args);
        let mut cmd_wide: Vec<u16> = std::ffi::OsStr::new(&cmdline)
            .encode_wide()
            .chain(Some(0))
            .collect();
        let mut pi = PROCESS_INFORMATION::default();
        let create_res = unsafe {
            CreateProcessW(
                None,
                Some(PWSTR(cmd_wide.as_mut_ptr())),
                None,
                None,
                false,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                None,
                None,
                &si.StartupInfo,
                &mut pi,
            )
        };
        unsafe {
            DeleteProcThreadAttributeList(attr_list);
        }
        if let Err(e) = create_res {
            unsafe {
                let _ = CloseHandle(in_w);
                let _ = CloseHandle(out_r);
                windows::Win32::System::Console::ClosePseudoConsole(hpc);
            }
            return Err(format!(
                "ERR_COMMAND_FAILED: failed to launch ConPTY process: {e}"
            ));
        }
        let job = unsafe {
            CreateJobObjectW(None, None).map_err(|e| {
                let _ = CloseHandle(in_w);
                let _ = CloseHandle(out_r);
                windows::Win32::System::Console::ClosePseudoConsole(hpc);
                format!("ERR_IO: CreateJobObjectW failed: {e}")
            })?
        };
        let mut job_info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        job_info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let job_res = unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &job_info as *const _ as *const _,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
            .and_then(|()| AssignProcessToJobObject(job, pi.hProcess))
        };
        if let Err(e) = job_res {
            unsafe {
                let _ = CloseHandle(in_w);
                let _ = CloseHandle(out_r);
                windows::Win32::System::Console::ClosePseudoConsole(hpc);
                let _ = CloseHandle(job);
                let _ = CloseHandle(pi.hProcess);
                let _ = CloseHandle(pi.hThread);
            }
            return Err(format!(
                "ERR_IO: failed to configure ConPTY job object: {e}"
            ));
        }

        let (write_tx, write_rx) = async_channel::bounded::<Vec<u8>>(256);
        let closed = Arc::new(AtomicBool::new(false));

        // Dedicated writer thread prevents blocking the UI thread.
        let in_w_raw = in_w.0 as usize;
        let closed_w = closed.clone();
        if let Err(e) = std::thread::Builder::new()
            .name("wsldesktop-pty-write".to_owned())
            .spawn(move || {
                let mut file = unsafe { std::fs::File::from_raw_handle(in_w_raw as *mut _) };
                while let Ok(chunk) = write_rx.recv_blocking() {
                    if closed_w.load(Ordering::Relaxed) {
                        break;
                    }
                    if file.write_all(&chunk).is_err() {
                        break;
                    }
                    let _ = file.flush();
                }
            })
        {
            unsafe {
                let _ = CloseHandle(out_r);
                windows::Win32::System::Console::ClosePseudoConsole(hpc);
                let _ = CloseHandle(job);
                let _ = CloseHandle(pi.hProcess);
                let _ = CloseHandle(pi.hThread);
            }
            return Err(format!("ERR_IO: failed to start ConPTY writer thread: {e}"));
        }

        // Dedicated reader thread pumps raw ConPTY bytes to a flusher that batches at 8 KiB or 16 ms.
        enum PtyOut {
            Data(Vec<u8>),
            Exit(i32),
        }
        let (out_tx, out_rx) = std::sync::mpsc::channel::<PtyOut>();
        let exit_tx = out_tx.clone();
        let out_r_raw = out_r.0 as usize;
        let closed_r = closed.clone();
        let proc_raw = pi.hProcess.0 as usize;
        if let Err(e) = std::thread::Builder::new()
            .name("wsldesktop-pty-read".to_owned())
            .spawn(move || {
                let mut file = unsafe { std::fs::File::from_raw_handle(out_r_raw as *mut _) };
                let mut raw = [0u8; 8192];
                loop {
                    if closed_r.load(Ordering::Relaxed) {
                        break;
                    }
                    match file.read(&mut raw) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if out_tx.send(PtyOut::Data(raw[..n].to_vec())).is_err() {
                                break;
                            }
                        }
                    }
                }
            })
        {
            unsafe {
                windows::Win32::System::Console::ClosePseudoConsole(hpc);
                let _ = CloseHandle(job);
                let _ = CloseHandle(pi.hProcess);
                let _ = CloseHandle(pi.hThread);
            }
            return Err(format!("ERR_IO: failed to start ConPTY reader thread: {e}"));
        }

        // Wait for the child process separately: ConPTY keeps the output pipe open
        // after the child exits until the pseudoconsole is closed.
        if let Err(e) = std::thread::Builder::new()
            .name("wsldesktop-pty-wait".to_owned())
            .spawn(move || {
                let mut exit_code = 0u32;
                let proc_h = HANDLE(proc_raw as *mut _);
                unsafe {
                    WaitForSingleObject(proc_h, u32::MAX);
                    let _ = GetExitCodeProcess(proc_h, &mut exit_code);
                }
                let _ = exit_tx.send(PtyOut::Exit(exit_code as i32));
            })
        {
            unsafe {
                windows::Win32::System::Console::ClosePseudoConsole(hpc);
                let _ = CloseHandle(job);
                let _ = CloseHandle(pi.hProcess);
                let _ = CloseHandle(pi.hThread);
            }
            return Err(format!("ERR_IO: failed to start ConPTY wait thread: {e}"));
        }

        let closed_f = closed.clone();
        if let Err(e) = std::thread::Builder::new()
            .name("wsldesktop-pty-flush".to_owned())
            .spawn(move || {
                let mut acc: Vec<u8> = Vec::with_capacity(8192);
                let mut exit_code: Option<i32> = None;
                loop {
                    match out_rx.recv_timeout(Duration::from_millis(16)) {
                        Ok(PtyOut::Data(bytes)) => {
                            acc.extend_from_slice(&bytes);
                            if acc.len() >= 8192 {
                                emit(StreamMessage {
                                    kind: "data".to_owned(),
                                    data: Some(String::from_utf8_lossy(&acc).into_owned()),
                                    lines: None,
                                    code: None,
                                });
                                acc.clear();
                            }
                        }
                        Ok(PtyOut::Exit(code)) => {
                            exit_code = Some(code);
                            break;
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                            if closed_f.load(Ordering::Relaxed) {
                                break;
                            }
                            if !acc.is_empty() {
                                emit(StreamMessage {
                                    kind: "data".to_owned(),
                                    data: Some(String::from_utf8_lossy(&acc).into_owned()),
                                    lines: None,
                                    code: None,
                                });
                                acc.clear();
                            }
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
                if !acc.is_empty() {
                    emit(StreamMessage {
                        kind: "data".to_owned(),
                        data: Some(String::from_utf8_lossy(&acc).into_owned()),
                        lines: None,
                        code: None,
                    });
                }
                if !closed_f.load(Ordering::Relaxed) {
                    emit(StreamMessage {
                        kind: "exit".to_owned(),
                        data: None,
                        lines: None,
                        code: Some(exit_code.unwrap_or(0)),
                    });
                }
            })
        {
            unsafe {
                windows::Win32::System::Console::ClosePseudoConsole(hpc);
                let _ = CloseHandle(job);
                let _ = CloseHandle(pi.hProcess);
                let _ = CloseHandle(pi.hThread);
            }
            return Err(format!("ERR_IO: failed to start ConPTY flush thread: {e}"));
        }

        Ok(Self {
            write_tx,
            closed,
            pty: std::sync::Mutex::new(Some(WindowsPtyHandle {
                hpc,
                job,
                process: pi.hProcess,
                thread: pi.hThread,
            })),
        })
    }

    /// Non-Windows ConPTY stub returning `ERR_UNSUPPORTED_PLATFORM`.
    #[cfg(not(windows))]
    pub fn spawn(
        _target: &TerminalTarget,
        _cols: u32,
        _rows: u32,
        _emit: impl Fn(StreamMessage) + Send + 'static,
    ) -> Result<Self, String> {
        Err("ERR_UNSUPPORTED_PLATFORM: ConPTY terminal sessions require Windows".to_owned())
    }

    /// Enqueues UTF-8 input bytes to the PTY writer thread.
    pub fn write(&self, data: &str) -> Result<(), String> {
        if self.closed.load(Ordering::Relaxed) {
            return Err("ERR_CLOSED: terminal session is closed".to_owned());
        }
        self.write_tx
            .try_send(data.as_bytes().to_vec())
            .map_err(|_| "ERR_QUEUE_FULL: terminal input queue is full".to_owned())
    }

    /// Resizes the ConPTY dimensions, clamped to 20..=500 x 5..=200.
    pub fn resize(&self, cols: u32, rows: u32) -> Result<(), String> {
        #[cfg(windows)]
        {
            use windows::Win32::System::Console::{COORD, ResizePseudoConsole};
            let c = cols.clamp(20, 500) as i16;
            let r = rows.clamp(5, 200) as i16;
            if let Ok(guard) = self.pty.lock()
                && let Some(h) = guard.as_ref()
            {
                unsafe {
                    ResizePseudoConsole(h.hpc, COORD { X: c, Y: r })
                        .map_err(|e| format!("ERR_IO: ResizePseudoConsole failed: {e}"))?;
                }
            }
        }
        #[cfg(not(windows))]
        let _ = (cols, rows);
        Ok(())
    }

    /// Idempotently closes the PTY, terminates its job tree, and closes the input queue.
    pub fn close(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        self.write_tx.close();
        #[cfg(windows)]
        if let Ok(mut guard) = self.pty.lock()
            && let Some(h) = guard.take()
        {
            h.close_all();
        }
    }
}

impl Drop for ConPtyInner {
    fn drop(&mut self) {
        self.close();
    }
}
