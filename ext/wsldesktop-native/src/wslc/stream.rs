//! Batched WSLC subprocess streaming (`logs --follow` and `events`).

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::locate_wslc;
use crate::api::StreamMessage;
use crate::runtime::command::redact_text;

/// Spawns a batched streaming subprocess (`logs --follow` or `events`) flushed every 50ms or 64 lines.
pub fn spawn_wslc_stream(
    args: Vec<String>,
    stop_flag: Arc<AtomicBool>,
    emit: impl Fn(StreamMessage) + Send + 'static,
) -> Result<(), String> {
    let exe =
        locate_wslc().ok_or_else(|| "ERR_WSLC_NOT_INSTALLED: wslc.exe not found".to_owned())?;
    let mut cmd = Command::new(exe);
    cmd.args(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("ERR_COMMAND_FAILED: failed to start stream: {e}"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "ERR_IO: stream stdout missing".to_owned())?;
    let stderr = child.stderr.take();

    let child = Arc::new(Mutex::new(child));
    let done = Arc::new(AtomicBool::new(false));

    // Watcher: kills the child promptly when the subscriber stops, unblocking the reader.
    {
        let child = child.clone();
        let stop_flag = stop_flag.clone();
        let done = done.clone();
        let _ = std::thread::Builder::new()
            .name("wsldesktop-wslc-stream-stop".to_owned())
            .spawn(move || {
                while !done.load(Ordering::Relaxed) {
                    if stop_flag.load(Ordering::Relaxed) {
                        if let Ok(mut proc) = child.lock() {
                            let _ = proc.kill();
                        }
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
            });
    }

    // Drain stderr concurrently so a chatty child never blocks on a full pipe.
    let stderr_reader = stderr.and_then(|stderr| {
        std::thread::Builder::new()
            .name("wsldesktop-wslc-stream-err".to_owned())
            .spawn(move || {
                let mut reader = BufReader::new(stderr);
                let mut line = String::new();
                let mut collected = Vec::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            let trimmed = line.trim_end_matches(['\r', '\n']);
                            if !trimmed.is_empty() && collected.len() < 64 {
                                collected.push(redact_text(trimmed));
                            }
                        }
                    }
                }
                collected.join("\n")
            })
            .ok()
    });

    std::thread::Builder::new()
        .name("wsldesktop-wslc-stream".to_owned())
        .spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            let mut batch: Vec<String> = Vec::with_capacity(64);
            let mut last_flush = Instant::now();

            loop {
                if stop_flag.load(Ordering::Relaxed) {
                    break;
                }
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) => break,
                    Ok(_) => {
                        let cleaned = redact_text(line.trim_end_matches(['\r', '\n']));
                        batch.push(cleaned);
                        if batch.len() >= 64 || last_flush.elapsed() >= Duration::from_millis(50) {
                            let flushed = std::mem::take(&mut batch);
                            emit(StreamMessage {
                                kind: "lines".to_owned(),
                                data: None,
                                lines: Some(flushed),
                                code: None,
                            });
                            last_flush = Instant::now();
                        }
                    }
                    Err(e) => {
                        emit(StreamMessage {
                            kind: "error".to_owned(),
                            data: Some(format!("Stream error: {e}")),
                            lines: None,
                            code: None,
                        });
                        break;
                    }
                }
            }
            if !batch.is_empty() {
                emit(StreamMessage {
                    kind: "lines".to_owned(),
                    data: None,
                    lines: Some(batch),
                    code: None,
                });
            }
            let code = child
                .lock()
                .ok()
                .and_then(|mut proc| proc.wait().ok())
                .and_then(|status| status.code())
                .unwrap_or(-1);
            done.store(true, Ordering::SeqCst);
            if let Some(handle) = stderr_reader
                && let Ok(text) = handle.join()
                && !text.trim().is_empty()
            {
                emit(StreamMessage {
                    kind: "error".to_owned(),
                    data: Some(text),
                    lines: None,
                    code: None,
                });
            }
            emit(StreamMessage {
                kind: "exit".to_owned(),
                data: None,
                lines: None,
                code: Some(code),
            });
        })
        .map_err(|e| format!("ERR_IO: failed to spawn stream reader: {e}"))?;
    Ok(())
}
