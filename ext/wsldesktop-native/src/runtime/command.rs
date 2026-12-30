//! Fast secret redaction, anonymization, and bounded command log ring buffer.

use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::{
    Arc, LazyLock, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

use aho_corasick::{AhoCorasick, AhoCorasickBuilder};
use regex::Regex;

use crate::api::{CommandLogEntry, CommandLogOutput, CommandLogSummary};
use crate::runtime::codec;

/// Maximum number of retained command log entries.
pub const MAX_COMMAND_LOG_ENTRIES: usize = 500;
/// Maximum retained stdout/stderr payload size in bytes.
pub const MAX_OUTPUT_BYTES: usize = 16 * 1024;
/// Payloads at least this large are deflate-compressed in memory.
const MIN_COMPRESS_BYTES: usize = 256;

const NEEDLES: &[&str] = &[
    "authorization",
    "bearer ",
    "password",
    "token",
    "secret",
    "api_key",
    "apikey",
    "access_key",
    "cookie",
    "private_key",
    "wsldesktop_vhdx_path",
    "://",
];

static PREFILTER: LazyLock<AhoCorasick> = LazyLock::new(|| {
    AhoCorasickBuilder::new()
        .ascii_case_insensitive(true)
        .build(NEEDLES)
        .expect("static redaction needles are valid")
});

static REDACT_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    vec![
        Regex::new(r"(?i)(authorization\s*[:=]\s*)(?:bearer\s+)?[^\s,;]+").expect("regex"),
        Regex::new(r"(?i)(bearer\s+)[A-Za-z0-9._~+/=-]+").expect("regex"),
        Regex::new(r#"(?i)(--?(?:password|token|secret|api[-_]?key)\s+)(?:"[^"]*"|'[^']*'|\S+)"#)
            .expect("regex"),
        Regex::new(
            r#"(?i)((?:password|token|secret|api[-_]?key|access_key|cookie|wsldesktop_vhdx_path)\s*[:=]\s*)(?:"[^"]*"|'[^']*'|\S+)"#,
        )
        .expect("regex"),
        Regex::new(r"(?i)([a-z][a-z0-9+.-]*://)([^/\s:@]+:[^/\s@]+@)").expect("regex"),
        Regex::new(r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?-----END [A-Z0-9 ]*PRIVATE KEY-----")
            .expect("regex"),
    ]
});

static SID_REGEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"S-1-[0-9]+(?:-[0-9]+){1,12}").expect("sid regex"));

/// Origin classification for CLI executions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandOrigin {
    /// Directly triggered by a user action or foreground view.
    UserOperation,
    /// Periodic or startup background discovery probe.
    BackgroundProbe,
}

impl CommandOrigin {
    /// Wire label for TSX display.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UserOperation => "user",
            Self::BackgroundProbe => "probe",
        }
    }
}

thread_local! {
    static CURRENT_ORIGIN: Cell<CommandOrigin> = const { Cell::new(CommandOrigin::UserOperation) };
}

/// Runs `f` with the thread-local command origin tag set.
pub fn with_origin<R>(origin: CommandOrigin, f: impl FnOnce() -> R) -> R {
    let prev = CURRENT_ORIGIN.with(|c| {
        let p = c.get();
        c.set(origin);
        p
    });
    struct Restore(CommandOrigin);
    impl Drop for Restore {
        fn drop(&mut self) {
            CURRENT_ORIGIN.with(|c| c.set(self.0));
        }
    }
    let _restore = Restore(prev);
    f()
}

/// Returns the current thread-local command origin.
pub fn current_origin() -> CommandOrigin {
    CURRENT_ORIGIN.with(Cell::get)
}

/// Truncates `text` cleanly to at most `max_bytes` on a UTF-8 boundary.
pub fn truncate_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(end + 32);
    out.push_str(&text[..end]);
    out.push_str("\n...[truncated]");
    out
}

/// Redacts sensitive values and caps output at 16 KiB.
///
/// Uses a zero-allocation Aho-Corasick prefilter so ordinary text skips regex evaluation.
/// The prefilter runs on the retained prefix only, since bytes past the cap are dropped.
pub fn redact_text(input: &str) -> String {
    let was_truncated = input.len() > MAX_OUTPUT_BYTES;
    let bounded = if was_truncated {
        let mut end = MAX_OUTPUT_BYTES;
        while end > 0 && !input.is_char_boundary(end) {
            end -= 1;
        }
        &input[..end]
    } else {
        input
    };
    if !PREFILTER.is_match(bounded.as_bytes()) {
        let mut out = String::with_capacity(bounded.len() + 16);
        out.push_str(bounded);
        if was_truncated {
            out.push_str("\n...[truncated]");
        }
        return out;
    }

    let mut current = bounded.to_owned();
    for (idx, re) in REDACT_PATTERNS.iter().enumerate() {
        let replaced = match idx {
            4 => re.replace_all(&current, "$1<REDACTED>@"),
            5 => re.replace_all(&current, "<REDACTED>"),
            _ => re.replace_all(&current, "$1<REDACTED>"),
        };
        if let std::borrow::Cow::Owned(next) = replaced {
            current = next;
        }
    }
    if current.len() > MAX_OUTPUT_BYTES {
        let mut end = MAX_OUTPUT_BYTES;
        while end > 0 && !current.is_char_boundary(end) {
            end -= 1;
        }
        current.truncate(end);
        if !was_truncated {
            current.push_str("\n...[truncated]");
        }
    }
    if was_truncated {
        current.push_str("\n...[truncated]");
    }
    current
}

/// Redacts a single CLI argument, preserving non-sensitive flags and paths.
pub fn redact_arg(arg: &str) -> String {
    redact_text(arg)
}

/// Redacts secrets in an argument vector, also masking the value following sensitive flags.
pub fn redact_args(args: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len());
    let mut mask_next = false;
    for arg in args {
        if mask_next {
            out.push("<REDACTED>".to_owned());
            mask_next = false;
            continue;
        }
        if [
            "--password",
            "-p",
            "--token",
            "--secret",
            "--api-key",
            "--apikey",
        ]
        .iter()
        .any(|flag| arg.eq_ignore_ascii_case(flag))
        {
            out.push(arg.clone());
            mask_next = true;
            continue;
        }
        out.push(redact_arg(arg));
    }
    out
}

/// Replaces local usernames, hostnames, and Windows SIDs with deterministic placeholders.
pub fn anonymize_text(input: &str, username: Option<&str>, hostname: Option<&str>) -> String {
    let redacted = redact_text(input);
    let mut out = redacted;
    if let Some(user) = username.filter(|u| u.len() >= 2) {
        if out.contains(user) {
            out = out.replace(user, "<USER>");
        }
        let lower_user = user.to_ascii_lowercase();
        if lower_user != user && out.to_ascii_lowercase().contains(&lower_user) {
            out = replace_ascii_case_insensitive(&out, user, "<USER>");
        }
    }
    if let Some(host) = hostname.filter(|h| h.len() >= 2) {
        if out.contains(host) {
            out = out.replace(host, "<HOST>");
        }
        let lower_host = host.to_ascii_lowercase();
        if lower_host != host && out.to_ascii_lowercase().contains(&lower_host) {
            out = replace_ascii_case_insensitive(&out, host, "<HOST>");
        }
    }
    if out.contains("S-1-")
        && let std::borrow::Cow::Owned(replaced) = SID_REGEX.replace_all(&out, "<SID>")
    {
        out = replaced;
    }
    out
}

fn replace_ascii_case_insensitive(haystack: &str, needle: &str, replacement: &str) -> String {
    let lower_h = haystack.to_ascii_lowercase();
    let lower_n = needle.to_ascii_lowercase();
    if lower_h.len() != haystack.len() || lower_n.len() != needle.len() {
        return haystack.replace(needle, replacement);
    }
    let mut out = String::with_capacity(haystack.len());
    let mut pos = 0;
    while let Some(found) = lower_h[pos..].find(&lower_n) {
        let abs = pos + found;
        out.push_str(&haystack[pos..abs]);
        out.push_str(replacement);
        pos = abs + needle.len();
    }
    out.push_str(&haystack[pos..]);
    out
}

/// First-line summary helper for command log entries.
pub fn first_line_summary(
    program: &str,
    exit_code: Option<i32>,
    stdout: &str,
    stderr: &str,
) -> String {
    let detail = if exit_code.unwrap_or(0) != 0 {
        stderr
            .lines()
            .find(|l| !l.trim().is_empty())
            .or_else(|| stdout.lines().find(|l| !l.trim().is_empty()))
    } else {
        stdout.lines().find(|l| !l.trim().is_empty())
    };
    let name = std::path::Path::new(program)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(program);
    match detail {
        Some(line) => {
            let trimmed = line.trim();
            let short = if trimmed.len() > 96 {
                let mut end = 96;
                while end > 0 && !trimmed.is_char_boundary(end) {
                    end -= 1;
                }
                format!("{}…", &trimmed[..end])
            } else {
                trimmed.to_owned()
            };
            format!("{name}: {short}")
        }
        None => match exit_code {
            Some(code) => format!("{name} exited ({code})"),
            None => format!("{name} failed"),
        },
    }
}

/// Compact retained representation of one redacted output stream.
enum StoredText {
    Empty,
    Plain(String),
    Deflated(Vec<u8>),
}

impl StoredText {
    fn from_text(text: String) -> Self {
        if text.is_empty() {
            return Self::Empty;
        }
        if text.len() >= MIN_COMPRESS_BYTES {
            let compressed = codec::deflate(text.as_bytes());
            if !compressed.is_empty() && compressed.len() < text.len() {
                return Self::Deflated(compressed);
            }
        }
        Self::Plain(text)
    }

    fn decode(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Plain(text) => text.clone(),
            Self::Deflated(bytes) => codec::inflate(bytes)
                .and_then(|raw| String::from_utf8(raw).ok())
                .unwrap_or_default(),
        }
    }
}

struct StoredEntry {
    summary: CommandLogSummary,
    stdout: StoredText,
    stderr: StoredText,
}

impl StoredEntry {
    fn expand(&self) -> CommandLogEntry {
        let s = &self.summary;
        CommandLogEntry {
            id: s.id,
            engine: s.engine.clone(),
            origin: s.origin.clone(),
            failed: s.failed,
            program: s.program.clone(),
            args: s.args.clone(),
            exit_code: s.exit_code,
            duration_ms: s.duration_ms,
            stdout: self.stdout.decode(),
            stderr: self.stderr.decode(),
            stdin_bytes: s.stdin_bytes,
            summary: s.summary.clone(),
            task_id: s.task_id,
            timestamp: s.timestamp,
        }
    }
}

/// Thread-safe ring buffer of the latest 500 CLI command executions.
pub struct CommandLogRing {
    next_id: AtomicU64,
    include_probes: AtomicBool,
    entries: Mutex<VecDeque<StoredEntry>>,
    on_change: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    task_sink: Mutex<Option<TaskSink>>,
}

type TaskSink = Arc<dyn Fn(&CommandLogEntry) + Send + Sync>;

impl CommandLogRing {
    /// Creates a new empty ring buffer.
    pub fn new() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            include_probes: AtomicBool::new(true),
            entries: Mutex::new(VecDeque::with_capacity(MAX_COMMAND_LOG_ENTRIES)),
            on_change: Mutex::new(None),
            task_sink: Mutex::new(None),
        }
    }

    /// Registers a sink receiving every recorded entry (used to append detailed task logs).
    pub fn set_task_sink(&self, cb: TaskSink) {
        if let Ok(mut slot) = self.task_sink.lock() {
            *slot = Some(cb);
        }
    }

    /// Registers a notification callback invoked when entries change.
    pub fn set_on_change(&self, cb: Arc<dyn Fn() + Send + Sync>) {
        if let Ok(mut slot) = self.on_change.lock() {
            *slot = Some(cb);
        }
    }

    /// Controls whether background probe executions are recorded.
    pub fn set_include_probes(&self, enabled: bool) {
        self.include_probes.store(enabled, Ordering::Relaxed);
    }

    /// Returns whether background probe executions are recorded.
    pub fn include_probes(&self) -> bool {
        self.include_probes.load(Ordering::Relaxed)
    }

    /// Records a redacted command log entry if allowed by origin filtering.
    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &self,
        engine: &str,
        origin: CommandOrigin,
        failed: bool,
        program: &str,
        args: &[String],
        exit_code: Option<i32>,
        duration_ms: u64,
        stdout: &str,
        stderr: &str,
        stdin_bytes: u64,
        task_id: Option<u64>,
        timestamp: u64,
    ) {
        if origin == CommandOrigin::BackgroundProbe && !failed && !self.include_probes() {
            return;
        }
        let redacted_stdout = redact_text(stdout);
        let redacted_stderr = redact_text(stderr);
        let summary = first_line_summary(program, exit_code, &redacted_stdout, &redacted_stderr);
        let entry = CommandLogEntry {
            id: self.next_id.fetch_add(1, Ordering::Relaxed),
            engine: engine.to_owned(),
            origin: origin.as_str().to_owned(),
            failed,
            program: program.to_owned(),
            args: redact_args(args),
            exit_code,
            duration_ms,
            stdout: redacted_stdout,
            stderr: redacted_stderr,
            stdin_bytes,
            summary,
            task_id,
            timestamp,
        };
        let sink = self.task_sink.lock().ok().and_then(|g| g.clone());
        if let Some(cb) = sink {
            cb(&entry);
        }
        let stored = StoredEntry {
            summary: entry.summary(),
            stdout: StoredText::from_text(entry.stdout),
            stderr: StoredText::from_text(entry.stderr),
        };
        if let Ok(mut guard) = self.entries.lock() {
            if guard.len() >= MAX_COMMAND_LOG_ENTRIES {
                guard.pop_front();
            }
            guard.push_back(stored);
        }
        if let Ok(guard) = self.on_change.lock()
            && let Some(cb) = guard.as_ref()
        {
            cb();
        }
    }

    /// Returns lightweight summaries in newest-first order.
    pub fn snapshot(&self) -> Vec<CommandLogSummary> {
        self.entries
            .lock()
            .map(|g| g.iter().rev().map(|e| e.summary.clone()).collect())
            .unwrap_or_default()
    }

    /// Returns full entries with decoded output in newest-first order (diagnostics export).
    pub fn full_snapshot(&self) -> Vec<CommandLogEntry> {
        self.entries
            .lock()
            .map(|g| g.iter().rev().map(StoredEntry::expand).collect())
            .unwrap_or_default()
    }

    /// Returns the captured output for one retained entry.
    pub fn output(&self, id: u64) -> Option<CommandLogOutput> {
        let guard = self.entries.lock().ok()?;
        let entry = guard.iter().find(|e| e.summary.id == id)?;
        Some(CommandLogOutput {
            stdout: entry.stdout.decode(),
            stderr: entry.stderr.decode(),
        })
    }
}

impl Default for CommandLogRing {
    fn default() -> Self {
        Self::new()
    }
}
