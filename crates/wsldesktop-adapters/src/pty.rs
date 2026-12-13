use std::sync::Arc;
use wsldesktop_core::{
    error::DomainResult,
    ports::{IntegratedTerminalSession, IntegratedTerminalSink, TerminalTarget},
};

pub fn spawn_integrated_terminal(
    target: &TerminalTarget,
    cols: u16,
    rows: u16,
    sink: Arc<dyn IntegratedTerminalSink>,
) -> DomainResult<Arc<dyn IntegratedTerminalSession>> {
    let args = crate::terminal::TerminalLauncher::target_command(target)?;
    #[cfg(windows)]
    {
        windows_pty::spawn(&args, cols, rows, sink)
    }
    #[cfg(not(windows))]
    {
        let _ = (args, cols, rows, sink);
        crate::unsupported()
    }
}

#[cfg(windows)]
mod windows_pty {
    use super::*;
    use crate::{
        command::windows::{
            HandleAttributes, command_line, create_kill_on_close_job, create_pipe, duration_ms,
            owned, raw,
        },
        lock_unpoisoned,
    };
    use std::{
        ffi::{OsStr, OsString},
        mem::size_of,
        os::windows::io::OwnedHandle,
        sync::Mutex,
    };
    use windows::{
        Win32::{
            Foundation::{HANDLE, STILL_ACTIVE},
            Storage::FileSystem::{ReadFile, WriteFile},
            System::{
                Console::{
                    COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole,
                },
                JobObjects::AssignProcessToJobObject,
                Threading::{
                    CreateProcessW, EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, INFINITE,
                    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, STARTUPINFOEXW,
                    WaitForSingleObject,
                },
            },
        },
        core::{PCWSTR, PWSTR},
    };
    use wsldesktop_core::{
        diagnostic::CommandEngine,
        error::{DomainError, ErrorKind},
        ports::{CommandSpec, IntegratedTerminalEvent},
    };

    struct RawHpcon(HPCON);
    unsafe impl Send for RawHpcon {}
    unsafe impl Sync for RawHpcon {}
    impl Drop for RawHpcon {
        fn drop(&mut self) {
            unsafe {
                ClosePseudoConsole(self.0);
            }
        }
    }

    struct ConPtyInner {
        hpcon: Option<RawHpcon>,
        input_write: Option<OwnedHandle>,
        job: Option<OwnedHandle>,
    }

    impl ConPtyInner {
        fn close(&mut self) {
            self.input_write.take();
            self.hpcon.take();
            self.job.take();
        }
    }

    impl Drop for ConPtyInner {
        fn drop(&mut self) {
            self.close();
        }
    }

    struct ConPtySession {
        inner: Mutex<ConPtyInner>,
    }

    fn clamped_size(cols: u16, rows: u16) -> COORD {
        COORD {
            X: cols.clamp(20, 500) as i16,
            Y: rows.clamp(5, 200) as i16,
        }
    }

    impl IntegratedTerminalSession for ConPtySession {
        fn write_input(&self, data: &[u8]) -> DomainResult<()> {
            if data.is_empty() {
                return Ok(());
            }
            let guard = lock_unpoisoned(&self.inner);
            let Some(handle) = &guard.input_write else {
                return Err(DomainError::new(ErrorKind::CommandFailed));
            };
            let mut offset = 0;
            while offset < data.len() {
                let mut written = 0u32;
                let result = unsafe {
                    WriteFile(raw(handle), Some(&data[offset..]), Some(&mut written), None)
                };
                if result.is_err() || written == 0 {
                    return Err(DomainError::new(ErrorKind::CommandFailed));
                }
                offset += written as usize;
            }
            Ok(())
        }

        fn resize(&self, cols: u16, rows: u16) -> DomainResult<()> {
            let guard = lock_unpoisoned(&self.inner);
            let Some(hpcon) = &guard.hpcon else {
                return Ok(());
            };
            unsafe { ResizePseudoConsole(hpcon.0, clamped_size(cols, rows)) }
                .map_err(|_| DomainError::new(ErrorKind::CommandFailed))
        }

        fn close(&self) {
            lock_unpoisoned(&self.inner).close();
        }
    }

    pub fn spawn(
        args: &[String],
        cols: u16,
        rows: u16,
        sink: Arc<dyn IntegratedTerminalSink>,
    ) -> DomainResult<Arc<dyn IntegratedTerminalSession>> {
        let cmd_failed = || DomainError::new(ErrorKind::CommandFailed);
        let (program, rest) = args.split_first().ok_or_else(cmd_failed)?;
        let started = std::time::Instant::now();
        let command_spec = CommandSpec::new(program).with_args(rest).with_timeout(None);
        let context =
            command_spec.diagnostic_context(crate::command::next_id(), CommandEngine::Other);

        let (pty_in_read, pty_in_write) = create_pipe(false).map_err(|_| cmd_failed())?;
        let (pty_out_read, pty_out_write) = create_pipe(false).map_err(|_| cmd_failed())?;
        let hpcon = unsafe {
            CreatePseudoConsole(
                clamped_size(cols, rows),
                raw(&pty_in_read),
                raw(&pty_out_write),
                0,
            )
        }
        .map_err(|_| cmd_failed())?;
        let hpcon_guard = RawHpcon(hpcon);

        // ConPTY duplicated the child-facing pipe ends; drop our copies so EOF propagates cleanly.
        drop(pty_in_read);
        drop(pty_out_write);

        let attributes = HandleAttributes::with_attribute(
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
            hpcon_guard.0.0 as *const std::ffi::c_void,
            size_of::<HPCON>(),
        )
        .map_err(|_| cmd_failed())?;

        let mut startup_info = STARTUPINFOEXW::default();
        startup_info.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup_info.lpAttributeList = attributes.pointer();

        let os_rest: Vec<OsString> = rest.iter().map(OsString::from).collect();
        let mut cmdline = command_line(OsStr::new(program), &os_rest).map_err(|_| cmd_failed())?;
        let mut proc_info = PROCESS_INFORMATION::default();
        let create_res = unsafe {
            CreateProcessW(
                PCWSTR::null(),
                Some(PWSTR(cmdline.as_mut_ptr())),
                None,
                None,
                false,
                EXTENDED_STARTUPINFO_PRESENT,
                None,
                PCWSTR::null(),
                &startup_info.StartupInfo,
                &mut proc_info,
            )
        };
        drop(attributes);
        if let Err(err) = create_res {
            let failure = context
                .with_failure()
                .with_output("", &err.to_string())
                .with_duration_ms(duration_ms(started));
            crate::command::record_command(failure.clone());
            return Err(cmd_failed().with_diagnostic(failure));
        }

        let process_handle = owned(proc_info.hProcess);
        let _thread_handle = owned(proc_info.hThread);
        let job = attach_kill_on_close_job(raw(&process_handle));

        crate::command::record_command(
            context
                .with_exit_code(0)
                .with_duration_ms(duration_ms(started)),
        );

        std::thread::spawn(move || {
            let mut buffer = [0u8; 4096];
            loop {
                let mut read = 0u32;
                let ok = unsafe {
                    ReadFile(raw(&pty_out_read), Some(&mut buffer), Some(&mut read), None)
                };
                if ok.is_err() || read == 0 {
                    break;
                }
                sink.emit(IntegratedTerminalEvent::Output(
                    buffer[..read as usize].to_vec(),
                ));
            }
            let exit_code = unsafe {
                let _ = WaitForSingleObject(raw(&process_handle), INFINITE);
                let mut code = STILL_ACTIVE.0 as u32;
                (GetExitCodeProcess(raw(&process_handle), &mut code).is_ok()
                    && code != STILL_ACTIVE.0 as u32)
                    .then_some(code as i32)
            };
            sink.emit(IntegratedTerminalEvent::Exited(exit_code));
        });

        Ok(Arc::new(ConPtySession {
            inner: Mutex::new(ConPtyInner {
                hpcon: Some(hpcon_guard),
                input_write: Some(pty_in_write),
                job,
            }),
        }))
    }

    fn attach_kill_on_close_job(process: HANDLE) -> Option<OwnedHandle> {
        let job = create_kill_on_close_job().ok()?;
        unsafe { AssignProcessToJobObject(raw(&job), process) }
            .ok()
            .map(|()| job)
    }
}
