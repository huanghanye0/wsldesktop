//! Rolling session logs, crash log detection, and redacted diagnostic ZIP bundle export.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::json;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::api::{CommandLogEntry, ExportSummary, TaskRecord, WslSnapshot, WslcSnapshot};
use crate::config::host_config_path;
use crate::platform::{current_hostname, current_user, windows_build};
use crate::runtime::command::{anonymize_text, redact_text};
use crate::runtime::settings::unix_now_ms;

/// Maximum uncompressed diagnostic bundle size (25 MiB).
pub const MAX_BUNDLE_UNCOMPRESSED_BYTES: usize = 25 * 1024 * 1024;
/// Roll `app.log` once it reaches 4 MiB.
pub const MAX_APP_LOG_BYTES: u64 = 4 * 1024 * 1024;

/// Rolling session logger backed by `<data_dir>/logs/app.log` and `app.log.1`.
pub struct SessionLogger {
    debug_enabled: AtomicBool,
    path: Mutex<Option<PathBuf>>,
}

impl SessionLogger {
    /// Creates a new inactive session logger.
    pub fn new() -> Self {
        Self {
            debug_enabled: AtomicBool::new(false),
            path: Mutex::new(None),
        }
    }

    /// Initializes the log file inside `data_dir/logs/`.
    pub fn init(&self, data_dir: &Path) {
        let dir = data_dir.join("logs");
        if fs::create_dir_all(&dir).is_ok()
            && let Ok(mut slot) = self.path.lock()
        {
            *slot = Some(dir.join("app.log"));
        }
    }

    /// Toggles verbose debug logging for the current session only.
    pub fn set_debug(&self, enabled: bool) {
        self.debug_enabled.store(enabled, Ordering::Relaxed);
    }

    /// Returns whether verbose debug logging is enabled for this session.
    pub fn debug_enabled(&self) -> bool {
        self.debug_enabled.load(Ordering::Relaxed)
    }

    /// Appends a redacted log line, rotating to `app.log.1` when size exceeds 4 MiB.
    pub fn log(&self, level: &str, message: &str) {
        if level == "DEBUG" && !self.debug_enabled.load(Ordering::Relaxed) {
            return;
        }
        let Ok(slot) = self.path.lock() else {
            return;
        };
        let Some(log_path) = slot.as_ref() else {
            return;
        };
        if let Ok(meta) = fs::metadata(log_path)
            && meta.len() >= MAX_APP_LOG_BYTES
        {
            let rotated = log_path.with_file_name("app.log.1");
            let _ = fs::remove_file(&rotated);
            let _ = fs::rename(log_path, &rotated);
        }
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(log_path) {
            let line = format!("[{}][{level}] {}\n", unix_now_ms(), redact_text(message));
            let _ = file.write_all(line.as_bytes());
        }
    }
}

impl Default for SessionLogger {
    fn default() -> Self {
        Self::new()
    }
}

/// Installs a process-wide panic hook that writes a redacted `crash-<ts>.log` file.
pub fn install_panic_hook(data_dir: PathBuf) {
    use std::sync::Once;
    static CRASH_HOOK: Once = Once::new();
    CRASH_HOOK.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let dir = data_dir.join("logs");
            let _ = fs::create_dir_all(&dir);
            let path = dir.join(format!("crash-{}.log", unix_now_ms()));
            let payload = info.payload();
            let message = payload
                .downcast_ref::<&str>()
                .map(|text| (*text).to_owned())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown panic".to_owned());
            let location = info
                .location()
                .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
                .unwrap_or_default();
            let backtrace = std::backtrace::Backtrace::force_capture().to_string();
            let body = redact_text(&format!(
                "panic: {message}\nlocation: {location}\n\n{backtrace}\n"
            ));
            let _ = fs::write(&path, body);
            previous(info);
        }));
    });
}

/// Scans `<data_dir>/logs` for `crash-*.log` filenames, newest first.
pub fn scan_crash_logs(data_dir: &Path) -> Vec<String> {
    let dir = data_dir.join("logs");
    let Ok(rd) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut list: Vec<String> = rd
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| name.starts_with("crash-") && name.ends_with(".log"))
        .collect();
    list.sort_by(|a, b| b.cmp(a));
    list
}

/// Exports a redacted (and optionally anonymized) diagnostics ZIP without waking WSL/WSLC.
#[allow(clippy::too_many_arguments)]
pub fn export_diagnostics(
    data_dir: &Path,
    output_path: &Path,
    anonymize: bool,
    app_version: &str,
    wsl: &WslSnapshot,
    wslc: &WslcSnapshot,
    tasks: &[TaskRecord],
    commands: &[CommandLogEntry],
    locks: &[(u64, String)],
) -> Result<ExportSummary, String> {
    let user = current_user();
    let host = current_hostname();
    let sanitize = |text: &str| -> String {
        if anonymize {
            anonymize_text(text, Some(&user), Some(&host))
        } else {
            redact_text(text)
        }
    };

    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("ERR_IO: failed to create output directory: {e}"))?;
    }
    let tmp_path = output_path.with_file_name(format!(
        ".{}.{}.tmp",
        output_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("diag.zip"),
        unix_now_ms()
    ));

    let write_res = (|| -> Result<(u32, u64), String> {
        let file = File::create(&tmp_path)
            .map_err(|e| format!("ERR_IO: failed to create temp diagnostics zip: {e}"))?;
        let mut zip = ZipWriter::new(file);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        let mut total_uncompressed = 0usize;
        let mut entry_count = 0u32;

        let mut add_text = |name: &str, content: &str| -> Result<(), String> {
            let clean = sanitize(content);
            let remaining = MAX_BUNDLE_UNCOMPRESSED_BYTES.saturating_sub(total_uncompressed);
            if remaining == 0 {
                return Ok(());
            }
            let slice = if clean.len() > remaining {
                let start = clean.len() - remaining;
                let mut adj = start;
                while adj < clean.len() && !clean.is_char_boundary(adj) {
                    adj += 1;
                }
                &clean[adj..]
            } else {
                &clean
            };
            zip.start_file(name, opts)
                .map_err(|e| format!("ERR_IO: zip start_file failed: {e}"))?;
            zip.write_all(slice.as_bytes())
                .map_err(|e| format!("ERR_IO: zip write failed: {e}"))?;
            total_uncompressed = total_uncompressed.saturating_add(slice.len());
            entry_count += 1;
            Ok(())
        };

        let reported_version = if app_version.trim().is_empty() {
            env!("CARGO_PKG_VERSION")
        } else {
            app_version.trim()
        };
        let system_json = serde_json::to_string_pretty(&json!({
            "appVersion": reported_version,
            "windowsBuild": windows_build(),
            "wsl": wsl,
            "wslc": wslc,
            "exportedAt": unix_now_ms(),
            "anonymized": anonymize,
        }))
        .unwrap_or_else(|_| "{}".to_owned());
        add_text("system.json", &system_json)?;

        if let Ok(p) = host_config_path("wslconfig", None)
            && let Ok(bytes) = fs::read(&p)
        {
            let (text, _) = crate::config::decode_config_bytes(&bytes);
            add_text("configs/.wslconfig", &text)?;
        }
        if let Ok(p) = host_config_path("wslcSettings", wslc.settings_file.as_deref())
            && let Ok(bytes) = fs::read(&p)
        {
            let (text, _) = crate::config::decode_config_bytes(&bytes);
            add_text("configs/settings.yaml", &text)?;
        }

        let tasks_json = serde_json::to_string_pretty(tasks).unwrap_or_else(|_| "[]".to_owned());
        add_text("tasks.json", &tasks_json)?;

        let commands_json =
            serde_json::to_string_pretty(commands).unwrap_or_else(|_| "[]".to_owned());
        add_text("commands.json", &commands_json)?;

        let migrations_json =
            serde_json::to_string_pretty(&wsl.migrations).unwrap_or_else(|_| "[]".to_owned());
        add_text("migrations.json", &migrations_json)?;

        let locks_json = serde_json::to_string_pretty(locks).unwrap_or_else(|_| "[]".to_owned());
        add_text("locks.json", &locks_json)?;

        // Bundle up to 2 app logs and 3 newest crash logs.
        let logs_dir = data_dir.join("logs");
        for name in ["app.log", "app.log.1"] {
            let p = logs_dir.join(name);
            if let Ok(content) = fs::read_to_string(&p) {
                add_text(&format!("logs/{name}"), &content)?;
            }
        }
        for crash in scan_crash_logs(data_dir).into_iter().take(3) {
            let p = logs_dir.join(&crash);
            if let Ok(content) = fs::read_to_string(&p) {
                add_text(&format!("logs/{crash}"), &content)?;
            }
        }

        let mut finished = zip
            .finish()
            .map_err(|e| format!("ERR_IO: zip finish failed: {e}"))?;
        let _ = finished.flush();
        let _ = finished.sync_all();
        let size = finished.metadata().map(|m| m.len()).unwrap_or(0);
        Ok((entry_count, size))
    })();

    let (entries, bytes) = match write_res {
        Ok(res) => res,
        Err(err) => {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }
    };
    if let Err(e) = fs::rename(&tmp_path, output_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("ERR_IO: failed to move diagnostics bundle: {e}"));
    }

    Ok(ExportSummary {
        path: output_path.display().to_string(),
        bytes,
        entries,
        anonymized: anonymize,
    })
}
