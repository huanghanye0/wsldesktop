use wsldesktop_adapters::command::decode_output;

#[test]
fn decodes_utf8_and_utf16le_with_or_without_bom() {
    assert_eq!(decode_output(b"\xef\xbb\xbfWSL ready\r\n"), "WSL ready\r\n");
    assert_eq!(decode_output("错误\n".as_bytes()), "错误\n");
    assert_eq!(
        decode_output(&[0xff, 0xfe, 0x19, 0x95, 0xef, 0x8b, 10, 0]),
        "错误\n"
    );
    assert_eq!(decode_output(&[0x19, 0x95, 0xef, 0x8b, 10, 0]), "错误\n");
    assert_eq!(decode_output(&[b'O', 0, b'K', 0, 13, 0, 10, 0]), "OK\r\n");
}

#[cfg(windows)]
pub use win::run_fixture_process;

#[cfg(windows)]
mod win {
    use std::{
        io::{Read, Write},
        os::windows::{
            io::{AsRawHandle, FromRawHandle, OwnedHandle},
            process::CommandExt,
        },
        sync::Mutex,
        time::Duration,
    };
    use windows::Win32::{
        Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    };
    use wsldesktop_adapters::command::{
        CommandEvent, OutputStream, RunningCommand, Win32CommandRunner, command_log,
    };
    use wsldesktop_core::{
        diagnostic::CommandOrigin,
        error::{DomainResult, ErrorKind},
        ports::{CancellationToken, CommandLineSink, CommandRunner, CommandSpec, CommandStream},
    };

    fn fixture(mode: &str) -> CommandSpec {
        CommandSpec::new(std::env::current_exe().unwrap())
            .with_args(["--exact", "fixture_process", "--ignored", "--nocapture"])
            .with_env("WSLDESKTOP_PROCESS_FIXTURE", mode)
    }

    fn start_fixture(mode: &str, timeout: Option<Duration>) -> RunningCommand {
        Win32CommandRunner
            .start(
                fixture(mode).with_timeout(timeout),
                CancellationToken::default(),
            )
            .unwrap()
    }

    fn open_sync(pid: u32) -> OwnedHandle {
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }.unwrap();
        unsafe { OwnedHandle::from_raw_handle(handle.0) }
    }

    fn wait_pid(execution: &RunningCommand) -> u32 {
        while let Some(CommandEvent::Line(line)) = execution.recv_blocking() {
            if let Some(pid) = line.text().strip_prefix("pid:") {
                return pid.parse().unwrap();
            }
        }
        panic!("fixture process exited before reporting pid");
    }

    fn assert_wait(handle: &OwnedHandle, timeout_ms: u32, expect_exit: bool) {
        let expected = if expect_exit {
            WAIT_OBJECT_0
        } else {
            WAIT_TIMEOUT
        };
        assert_eq!(
            unsafe { WaitForSingleObject(HANDLE(handle.as_raw_handle()), timeout_ms) },
            expected
        );
    }

    fn collect_stderr(mode: &str) -> Vec<String> {
        let execution = Win32CommandRunner
            .start(fixture(mode), CancellationToken::default())
            .unwrap();
        let mut lines = Vec::new();
        while let Some(event) = execution.recv_blocking() {
            match event {
                CommandEvent::Line(line) if line.stream() == OutputStream::Stderr => {
                    lines.push(line.text().to_owned());
                }
                CommandEvent::Finished(result) => {
                    result.unwrap();
                    break;
                }
                _ => {}
            }
        }
        lines
    }

    #[test]
    fn captures_separate_output_and_injects_required_environment() {
        let output = Win32CommandRunner
            .run(&fixture("output"), &CancellationToken::default())
            .unwrap();
        assert_eq!(output.exit_code(), Some(0));
        let stdout = String::from_utf8_lossy(output.stdout());
        assert!(stdout.contains("stdout:1:1"));
        assert!(String::from_utf8_lossy(output.stderr()).contains("stderr-only"));
        assert!(!stdout.contains("stderr-only"));
    }

    #[test]
    fn preserves_argument_values_without_quoting_plain_cli_switches() {
        let values = [
            "",
            "value with spaces",
            "embedded\"quote",
            "C:\\tail\\",
            "C:\\trailing space\\",
            "错误",
        ];
        let command = fixture("arguments").with_args(
            [
                "--exact",
                "fixture_process",
                "--ignored",
                "--nocapture",
                "--",
            ]
            .into_iter()
            .chain(values),
        );
        let output = Win32CommandRunner
            .run(&command, &CancellationToken::default())
            .unwrap();
        assert_eq!(output.exit_code(), Some(0));
        let text = String::from_utf8_lossy(output.stdout());
        let observed: Vec<String> = serde_json::from_str(
            text.lines()
                .find_map(|line| line.strip_prefix("arguments:"))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(observed, values);
        let raw = text
            .lines()
            .find_map(|line| line.strip_prefix("raw:"))
            .unwrap();
        assert!(raw.contains(" --exact fixture_process --ignored --nocapture -- "));
        assert!(!raw.contains("\"--exact\""));
    }

    #[test]
    fn command_runner_records_the_same_sanitized_context_returned_to_callers() {
        let command = fixture("output")
            .with_stdin(b"sample-stdin-secret".to_vec())
            .with_env("API_KEY", "sample-key-secret")
            .with_env("WSL_DISTRO_NAME", "Ubuntu token=sample-token-secret");
        let output = Win32CommandRunner
            .run(&command, &CancellationToken::default())
            .unwrap();
        let context = output.diagnostic().unwrap();
        let ring = command_log();
        let find = |id| {
            ring.lock()
                .unwrap()
                .entries()
                .iter()
                .find(|r| r.command_id() == id)
                .cloned()
        };
        assert_eq!(find(context.command_id()).as_ref(), Some(context));
        let encoded = serde_json::to_string(context).unwrap();
        for secret in [
            "sample-stdin-secret",
            "sample-key-secret",
            "sample-token-secret",
            "API_KEY",
            "WSLDESKTOP_PROCESS_FIXTURE",
        ] {
            assert!(!encoded.contains(secret));
        }
        assert_eq!(
            context.stdin_summary().as_deref(),
            Some("<redacted stdin: 19 bytes>")
        );
        let probe = Win32CommandRunner
            .run(
                &fixture("output").with_origin(CommandOrigin::BackgroundProbe),
                &CancellationToken::default(),
            )
            .unwrap();
        assert!(find(probe.diagnostic().unwrap().command_id()).is_none());
        let error = Win32CommandRunner
            .run(
                &CommandSpec::new("D:\\missing-wsldesktop-fixture\\sample-tool.exe"),
                &CancellationToken::default(),
            )
            .unwrap_err();
        let err_diag = error.diagnostic().unwrap();
        assert_eq!(find(err_diag.command_id()).as_ref(), Some(err_diag));
        assert!(err_diag.command_id().value() > context.command_id().value());
    }

    #[test]
    fn streaming_command_port_delivers_separate_stdout_and_stderr_lines() {
        #[derive(Default)]
        struct Sink(Mutex<Vec<(CommandStream, String)>>);
        impl CommandLineSink for Sink {
            fn line(&self, stream: CommandStream, text: &str) -> DomainResult<()> {
                self.0.lock().unwrap().push((stream, text.to_owned()));
                Ok(())
            }
        }
        let sink = Sink::default();
        let output = Win32CommandRunner
            .run_streaming(&fixture("output"), &CancellationToken::default(), &sink)
            .unwrap();
        assert_eq!(output.exit_code(), Some(0));
        let lines = sink.0.lock().unwrap();
        let has = |stream, needle| {
            lines
                .iter()
                .any(|(s, t)| *s == stream && t.contains(needle))
        };
        assert!(has(CommandStream::Stdout, "stdout:1:1"));
        assert!(has(CommandStream::Stderr, "stderr-only"));
        assert!(!has(CommandStream::Stdout, "stderr-only"));
    }

    #[test]
    fn held_stdin_keeps_a_background_reader_alive_and_drop_releases_it() {
        let execution = Win32CommandRunner
            .start(
                fixture("held-input").with_open_stdin().with_timeout(None),
                CancellationToken::default(),
            )
            .unwrap();
        let handle = open_sync(wait_pid(&execution));
        assert_wait(&handle, 100, false);
        drop(execution);
        assert_wait(&handle, 2000, true);
    }

    #[test]
    fn timeout_and_cancellation_stop_children_without_waiting_for_pipe_eof() {
        let error = Win32CommandRunner
            .run(
                &fixture("sleep").with_timeout(Some(Duration::from_millis(80))),
                &CancellationToken::default(),
            )
            .unwrap_err();
        assert_eq!(error.kind(), &ErrorKind::CommandTimeout);
        let cancellation = CancellationToken::default();
        let execution = Win32CommandRunner
            .start(fixture("sleep").with_timeout(None), cancellation.clone())
            .unwrap();
        cancellation.cancel();
        assert_eq!(execution.wait().unwrap_err().kind(), &ErrorKind::Cancelled);
    }

    #[test]
    fn dropping_a_running_command_terminates_the_entire_process_tree() {
        let execution = start_fixture("tree", None);
        let handles: Vec<_> = (0..3).map(|_| open_sync(wait_pid(&execution))).collect();
        drop(execution);
        for handle in handles {
            assert_wait(&handle, 2000, true);
        }
    }

    #[test]
    fn a_full_stream_channel_does_not_delay_the_process_timeout() {
        let execution = start_fixture("flood", Some(Duration::from_millis(200)));
        let handle = open_sync(wait_pid(&execution));
        assert_wait(&handle, 2000, true);
        assert_eq!(
            execution.wait().unwrap_err().kind(),
            &ErrorKind::CommandTimeout
        );
    }

    #[test]
    fn streamed_logs_do_not_expose_credentials_from_oversized_lines() {
        let lines = collect_stderr("long-secret");
        assert!(!lines.is_empty());
        assert!(lines.iter().all(|line| !line.contains("SENSITIVE")));
    }

    #[test]
    fn streamed_logs_redact_quoted_credentials_with_spaces_and_newlines() {
        for mode in [
            "quoted-secret",
            "multiline-secret",
            "unfinished-secret",
            "split-secret",
            "split-token",
            "split-authorization",
            "split-bearer",
            "split-auth-scheme",
            "split-basic-scheme",
        ] {
            let lines = collect_stderr(mode);
            assert!(!lines.is_empty(), "{mode}");
            assert!(
                lines.iter().all(|line| !line.contains("SENSITIVE")),
                "{mode}"
            );
            if matches!(
                mode,
                "multiline-secret" | "split-auth-scheme" | "split-basic-scheme"
            ) {
                assert!(lines.iter().any(|line| line == "ordinary output"), "{mode}");
            }
        }
    }

    #[test]
    fn diagnostic_capture_redacts_long_urls_before_applying_its_limit() {
        let error = start_fixture("url-secret", Some(Duration::from_millis(200)))
            .wait()
            .unwrap_err();
        assert_eq!(error.kind(), &ErrorKind::CommandTimeout);
        assert!(!error.diagnostic().unwrap().stderr().contains("SENSITIVE"));
    }

    #[test]
    fn handle_cancellation_preserves_the_result_when_the_stream_is_full() {
        let execution = start_fixture("flood", None);
        std::thread::sleep(Duration::from_millis(100));
        execution.cancel();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(execution.wait().unwrap_err().kind(), &ErrorKind::Cancelled);
    }

    #[test]
    fn stdin_write_failures_are_reported_instead_of_silently_succeeding() {
        let error = Win32CommandRunner
            .run(
                &fixture("output").with_stdin(vec![b'x'; 256 * 1024]),
                &CancellationToken::default(),
            )
            .unwrap_err();
        assert_eq!(error.kind(), &ErrorKind::CommandFailed);
        assert_eq!(
            error.diagnostic().unwrap().stdin_summary().as_deref(),
            Some("<redacted stdin: 262144 bytes>")
        );
    }

    #[test]
    fn streaming_decodes_split_utf8_and_utf16le_before_redacting_lines() {
        for (mode, expected) in [
            ("utf8", "错误"),
            ("utf16", "错误"),
            ("utf16-bom", "错误"),
            ("utf16-ambiguous", "両乁"),
            ("utf8-ansi", "\x1b[31m错误\x1b[0m"),
        ] {
            assert_eq!(
                collect_stderr(mode),
                [expected, "token=<REDACTED>"],
                "{mode}"
            );
        }
    }

    pub fn run_fixture_process() {
        match std::env::var("WSLDESKTOP_PROCESS_FIXTURE").as_deref() {
            Ok("arguments") => {
                let raw = unsafe { windows::Win32::System::Environment::GetCommandLineW() };
                println!("raw:{}", unsafe { raw.to_string() }.unwrap());
                let args: Vec<_> = std::env::args().skip(6).collect();
                println!("arguments:{}", serde_json::to_string(&args).unwrap());
            }
            Ok("held-input") => {
                println!("pid:{}", std::process::id());
                std::io::stdout().flush().unwrap();
                let mut input = Vec::new();
                std::io::stdin().read_to_end(&mut input).unwrap();
            }
            Ok("output") => {
                println!(
                    "stdout:{}:{}",
                    std::env::var("WSL_UTF8").unwrap(),
                    std::env::var("NO_COLOR").unwrap()
                );
                eprintln!("stderr-only");
                std::io::stdout().flush().unwrap();
            }
            Ok("sleep") => std::thread::sleep(Duration::from_secs(60)),
            Ok("flood") => {
                println!("pid:{}", std::process::id());
                for _ in 0..10000 {
                    println!("stream output");
                }
                std::thread::sleep(Duration::from_secs(60));
            }
            Ok("long-secret") => eprintln!("--password \"{}\"", "SENSITIVE".repeat(10000)),
            Ok("quoted-secret") => eprintln!("--password \"{}\"", "first SENSITIVE ".repeat(6000)),
            Ok("multiline-secret") => eprintln!("--password \"first\nSENSITIVE\"\nordinary output"),
            Ok("unfinished-secret") => eprint!("--password \"first SENSITIVE trailing\\"),
            Ok("split-secret") => eprintln!("--password\nSENSITIVE"),
            Ok("split-token") => eprintln!("token=\nSENSITIVE"),
            Ok("split-authorization") => eprintln!("Authorization:\nBearer SENSITIVE"),
            Ok("split-bearer") => eprintln!("Bearer\nSENSITIVE"),
            Ok("split-auth-scheme") => {
                eprintln!("Authorization:\nBearer\nSENSITIVE\nordinary output")
            }
            Ok("split-basic-scheme") => {
                eprintln!("Authorization:\nBasic\nSENSITIVE\nordinary output")
            }
            Ok("url-secret") => {
                eprintln!(
                    "https://sample-user:{}@registry.example/path",
                    "SENSITIVE".repeat(3000)
                );
                std::thread::sleep(Duration::from_secs(60));
            }
            Ok(mode @ ("utf8" | "utf16" | "utf16-bom" | "utf16-ambiguous" | "utf8-ansi")) => {
                let text = match mode {
                    "utf8-ansi" => "\x1b[31m错误\x1b[0m\r\ntoken=private-value\r\n",
                    "utf16-ambiguous" => "両乁\ntoken=private-value\n",
                    _ => "错误\r\ntoken=private-value\r\n",
                };
                let mut bytes = if mode.starts_with("utf8") {
                    text.as_bytes().to_vec()
                } else {
                    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
                };
                if mode == "utf16-bom" {
                    bytes.splice(..0, [0xff, 0xfe]);
                }
                for byte in bytes {
                    std::io::stderr().write_all(&[byte]).unwrap();
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            Ok(mode @ ("tree" | "branch" | "leaf")) => {
                println!("pid:{}", std::process::id());
                std::io::stdout().flush().unwrap();
                let mut child = (mode != "leaf").then(|| {
                    std::process::Command::new(std::env::current_exe().unwrap())
                        .args(["--exact", "fixture_process", "--ignored", "--nocapture"])
                        .env(
                            "WSLDESKTOP_PROCESS_FIXTURE",
                            if mode == "tree" { "branch" } else { "leaf" },
                        )
                        .creation_flags(0x08000000)
                        .spawn()
                        .unwrap()
                });
                std::thread::sleep(Duration::from_secs(60));
                if let Some(child) = child.as_mut() {
                    let _ = child.wait();
                }
            }
            _ => {}
        }
    }
}
