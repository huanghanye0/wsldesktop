use std::{borrow::Cow, collections::BTreeMap, sync::LazyLock};

use regex::{Regex, RegexSet, RegexSetBuilder};
use serde::{Deserialize, Serialize};

pub const OUTPUT_LIMIT_BYTES: usize = 16 * 1024;
pub const REDACTED: &str = "<REDACTED>";

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct CommandId(u64);

impl CommandId {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }
    pub const fn value(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CommandEngine {
    Wsl,
    Wslc,
    #[default]
    Other,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CommandOrigin {
    #[default]
    UserOperation,
    BackgroundProbe,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LogLevel {
    #[default]
    Info,
    Debug,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "DiagnosticInput")]
pub struct DiagnosticContext {
    command_id: CommandId,
    engine: CommandEngine,
    origin: CommandOrigin,
    environment: BTreeMap<String, String>,
    failed: bool,
    program: String,
    args: Vec<String>,
    exit_code: Option<i32>,
    duration_ms: u64,
    stdout: String,
    stderr: String,
    stdin_bytes: Option<usize>,
    raw_summary: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct DiagnosticInput {
    command_id: CommandId,
    engine: CommandEngine,
    origin: CommandOrigin,
    environment: BTreeMap<String, String>,
    failed: bool,
    program: String,
    args: Vec<String>,
    exit_code: Option<i32>,
    duration_ms: u64,
    stdout: String,
    stderr: String,
    stdin_bytes: Option<usize>,
}

impl From<DiagnosticInput> for DiagnosticContext {
    fn from(input: DiagnosticInput) -> Self {
        let mut context = Self::new(input.command_id, input.engine, input.program, input.args)
            .with_origin(input.origin)
            .with_environment(input.environment)
            .with_output(&input.stdout, &input.stderr)
            .with_duration_ms(input.duration_ms);
        context.exit_code = input.exit_code;
        context.stdin_bytes = input.stdin_bytes;
        context.failed = input.failed;
        context
    }
}

impl DiagnosticContext {
    pub fn new(
        id: CommandId,
        engine: CommandEngine,
        program: impl Into<String>,
        args: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            command_id: id,
            engine,
            origin: CommandOrigin::UserOperation,
            environment: BTreeMap::new(),
            failed: false,
            program: redact_text(&program.into()),
            args: redact_args(args.into_iter().map(Into::into)),
            exit_code: None,
            duration_ms: 0,
            stdout: String::new(),
            stderr: String::new(),
            stdin_bytes: None,
            raw_summary: None,
        }
    }

    pub fn with_output(mut self, stdout: &str, stderr: &str) -> Self {
        if self.engine == CommandEngine::Wsl
            && self.args.iter().any(|arg| arg.contains("/etc/wsl.conf"))
            || self.engine == CommandEngine::Wslc && self.args.iter().any(|arg| arg == "logs")
        {
            self.stdout = format!(
                "<omitted workload output: stdout {} bytes; stderr {} bytes>",
                stdout.len(),
                stderr.len()
            );
            self.raw_summary = safe_workload_error(stderr).or_else(|| {
                (self.engine == CommandEngine::Wsl)
                    .then(|| safe_workload_error(stdout))
                    .flatten()
            });
            self.stderr = truncate_to(
                self.raw_summary.clone().unwrap_or_default(),
                OUTPUT_LIMIT_BYTES - self.stdout.len(),
            );
            self.raw_summary = (!self.stderr.is_empty()).then(|| self.stderr.clone());
            return self;
        }
        self.stderr = truncate(redact_text(stderr));
        self.stdout = truncate_to(redact_text(stdout), OUTPUT_LIMIT_BYTES - self.stderr.len());
        let summary = self
            .stderr
            .lines()
            .find(|line| !line.trim().is_empty())
            .or_else(|| {
                if self.engine == CommandEngine::Wsl {
                    self.stdout.lines().find(|line| !line.trim().is_empty())
                } else {
                    None
                }
            });
        self.raw_summary = summary.map(|line| line.trim().to_owned());
        self
    }

    pub fn with_exit_code(mut self, code: i32) -> Self {
        self.exit_code = Some(code);
        self
    }
    pub fn with_origin(mut self, origin: CommandOrigin) -> Self {
        self.origin = origin;
        self
    }
    pub fn with_failure(mut self) -> Self {
        self.failed = true;
        self
    }
    pub fn with_environment(mut self, entries: impl IntoIterator<Item = (String, String)>) -> Self {
        self.environment = entries
            .into_iter()
            .filter(|(key, _)| matches!(key.as_str(), "WSL_UTF8" | "NO_COLOR" | "WSL_DISTRO_NAME"))
            .map(|(key, value)| (key, redact_text(&value)))
            .collect();
        self
    }
    pub fn origin(&self) -> CommandOrigin {
        self.origin
    }
    pub fn is_failed(&self) -> bool {
        self.failed || self.exit_code.is_some_and(|code| code != 0)
    }
    pub fn environment(&self) -> &BTreeMap<String, String> {
        &self.environment
    }
    pub fn with_duration_ms(mut self, duration: u64) -> Self {
        self.duration_ms = duration;
        self
    }
    pub fn with_stdin_bytes(mut self, count: usize) -> Self {
        self.stdin_bytes = Some(count);
        self
    }
    pub fn command_id(&self) -> CommandId {
        self.command_id
    }
    pub fn with_command_id(mut self, id: CommandId) -> Self {
        self.command_id = id;
        self
    }
    pub fn engine(&self) -> CommandEngine {
        self.engine
    }
    pub fn program(&self) -> &str {
        &self.program
    }
    pub fn args(&self) -> &[String] {
        &self.args
    }
    pub fn exit_code(&self) -> Option<i32> {
        self.exit_code
    }
    pub fn duration_ms(&self) -> u64 {
        self.duration_ms
    }
    pub fn stdout(&self) -> &str {
        &self.stdout
    }
    pub fn stderr(&self) -> &str {
        &self.stderr
    }
    pub fn raw_summary(&self) -> Option<&str> {
        self.raw_summary.as_deref()
    }
    pub fn stdin_summary(&self) -> Option<String> {
        self.stdin_bytes
            .map(|count| format!("<redacted stdin: {count} bytes>"))
    }
}

const REDACTION_PATTERN_SPECS: [(&str, &str); 6] = [
    (r"(?i)([a-z][a-z0-9+.-]*://)[^/\s?#]*@", "${1}<REDACTED>@"),
    (
        r#"(?i)(\bauthorization["']?\s*[:=]\s*)(?:(?:bearer|basic)\s+)?(?P<header>"(?:\\.|[^"\\])*\\?"?|'(?:\\.|[^'\\])*\\?'?|[^"'\r\n]*)"#,
        "${1}<REDACTED>",
    ),
    (
        r#"(?i)(\bbearer\s+)(?P<credential>[^\s"'<>]*)"#,
        "${1}<REDACTED>",
    ),
    (
        r#"(?i)((?:--)?(?:password|token|secret|api[_-]?key)\b["']?\s*[:=]\s*)(?P<credential>(?:"(?:\\.|[^"\\])*\\?"?|'(?:\\.|[^'\\])*\\?'?|[^\s,;&}\]]+)?)"#,
        "${1}<REDACTED>",
    ),
    (
        r#"(?i)(^|[\s"'(])(-p=?)(?P<credential>(?:"(?:\\.|[^"\\])*\\?"?|'(?:\\.|[^'\\])*\\?'?|[^\s"']+)+)"#,
        "${1}${2}<REDACTED>",
    ),
    (
        r#"(?i)((?:--(?:password|token|secret|api[_-]?key)|-p)\s+)(?P<credential>(?:"(?:\\.|[^"\\])*\\?"?|'(?:\\.|[^'\\])*\\?'?|[^\s]+)?)"#,
        "${1}<REDACTED>",
    ),
];

// Necessary literal substrings covering every pattern in REDACTION_PATTERN_SPECS.
const REDACTION_TRIGGER_PATTERNS: [&str; 8] = [
    "://",
    "authorization",
    "bearer",
    "password",
    "token",
    "secret",
    "api",
    "-p",
];

static REDACTION_TRIGGER_ASCII: LazyLock<RegexSet> = LazyLock::new(|| {
    RegexSetBuilder::new(REDACTION_TRIGGER_PATTERNS)
        .case_insensitive(true)
        .unicode(false)
        .build()
        .expect("valid ascii redaction trigger set")
});

static REDACTION_TRIGGER_UNICODE: LazyLock<RegexSet> = LazyLock::new(|| {
    RegexSetBuilder::new(REDACTION_TRIGGER_PATTERNS)
        .case_insensitive(true)
        .build()
        .expect("valid unicode redaction trigger set")
});

#[inline]
fn has_redaction_trigger(text: &str) -> bool {
    if text.is_ascii() {
        REDACTION_TRIGGER_ASCII.is_match(text)
    } else {
        REDACTION_TRIGGER_UNICODE.is_match(text)
    }
}

static REDACTION_SET: LazyLock<RegexSet> = LazyLock::new(|| {
    RegexSet::new(REDACTION_PATTERN_SPECS.iter().map(|(pattern, _)| *pattern))
        .expect("valid credential redaction set")
});

static REDACTION_PATTERNS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    REDACTION_PATTERN_SPECS
        .into_iter()
        .map(|(pattern, replacement)| {
            (
                Regex::new(pattern).expect("valid credential redaction pattern"),
                replacement,
            )
        })
        .collect()
});

fn safe_workload_error(text: &str) -> Option<String> {
    let text = redact_text_cow(text);
    static CODES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b(?:WSLC?_E_[A-Z0-9_]+|RPC_S_SERVER_UNAVAILABLE|REGDB_E_CLASSNOTREG|CO_E_SERVER_EXEC_FAILURE|ERROR_ELEVATION_REQUIRED|E_ACCESSDENIED|0x[0-9A-Fa-f]{8})\b")
            .expect("valid engine error code pattern")
    });
    for line in text.lines() {
        if let Some(code) = CODES.find_iter(line).find(|code| code.len() <= 128) {
            return Some(code.as_str().to_owned());
        }
        for reason in [
            "Read-only file system",
            "Permission denied",
            "No space left on device",
            "Input/output error",
            "Device or resource busy",
            "No such file or directory",
        ] {
            if line.trim_end().ends_with(reason) {
                return Some(reason.into());
            }
        }
    }
    None
}

pub fn redact_text_cow(text: &str) -> Cow<'_, str> {
    if !has_redaction_trigger(text) {
        return Cow::Borrowed(text);
    }
    let matches = REDACTION_SET.matches(text);
    if !matches.matched_any() {
        return Cow::Borrowed(text);
    }
    let patterns = &*REDACTION_PATTERNS;
    let mut redacted = Cow::Borrowed(text);
    for ix in matches.iter() {
        let (pattern, replacement) = &patterns[ix];
        if let Cow::Owned(replaced) = pattern.replace_all(&redacted, *replacement) {
            redacted = Cow::Owned(replaced);
        }
    }
    redacted
}

pub fn redact_text(text: &str) -> String {
    redact_text_cow(text).into_owned()
}

#[derive(Clone, Debug, Default)]
pub struct LocalPrivacy {
    trigger_ascii: Option<RegexSet>,
    trigger_unicode: Option<RegexSet>,
    user_trigger_index: Option<usize>,
    user_contexts: Vec<Regex>,
    replacements: Vec<(Regex, &'static str)>,
}
impl LocalPrivacy {
    pub fn new(user: &str, host: &str, sid: &str) -> Self {
        let user_contexts = if user.is_empty() {
            Vec::new()
        } else {
            let user = regex::escape(user);
            [
                format!(r#"(?i)((?:[\\/]+Users|/home)[\\/]+){user}([\\/]+|["'\s]|$)"#),
                format!(r#"(?i)(\bwslc-cli-(?:admin-)?){user}([^\w-]|$)"#),
                format!(
                    r#"(?i)(\b(?:username|user|account)["']?\s*[:=]\s*["']?){user}(["'\s,;}}\]]|$)"#
                ),
            ]
            .into_iter()
            .map(|pattern| Regex::new(&pattern).expect("escaped identity context pattern"))
            .collect()
        };
        let mut trigger_patterns = Vec::new();
        let mut all_ascii = true;
        let mut user_trigger_index = None;
        let mut replacements = Vec::new();
        for (value, replacement) in [(sid, "<SID>"), (host, "<HOST>"), (user, "<USER>")] {
            if value.is_empty() {
                continue;
            }
            all_ascii &= value.is_ascii();
            let escaped = regex::escape(value);
            if replacement == "<USER>" {
                user_trigger_index = Some(trigger_patterns.len());
            }
            trigger_patterns.push(escaped.clone());
            replacements.push((
                regex::RegexBuilder::new(&escaped)
                    .case_insensitive(true)
                    .build()
                    .expect("escaped identity pattern"),
                replacement,
            ));
        }
        let trigger_unicode = (!trigger_patterns.is_empty()).then(|| {
            RegexSetBuilder::new(&trigger_patterns)
                .case_insensitive(true)
                .build()
                .expect("valid identity trigger set")
        });
        let trigger_ascii = (all_ascii && !trigger_patterns.is_empty()).then(|| {
            RegexSetBuilder::new(&trigger_patterns)
                .case_insensitive(true)
                .unicode(false)
                .build()
                .expect("valid ascii identity trigger set")
        });
        Self {
            trigger_ascii,
            trigger_unicode,
            user_trigger_index,
            replacements,
            user_contexts,
        }
    }
    pub fn anonymize(&self, text: &str) -> String {
        let mut text = redact_text_cow(text);
        let trigger = if text.is_ascii() {
            self.trigger_ascii
                .as_ref()
                .or(self.trigger_unicode.as_ref())
        } else {
            self.trigger_unicode.as_ref()
        };
        let Some(trigger) = trigger else {
            return text.into_owned();
        };
        let matches = trigger.matches(&text);
        if !matches.matched_any() {
            return text.into_owned();
        }
        if self
            .user_trigger_index
            .is_some_and(|index| matches.matched(index))
        {
            for pattern in &self.user_contexts {
                if let Cow::Owned(replaced) = pattern.replace_all(&text, "${1}<USER>${2}") {
                    text = Cow::Owned(replaced);
                }
            }
        }
        for ix in matches.iter() {
            let (pattern, replacement) = &self.replacements[ix];
            let mut redacted = String::new();
            let mut end = 0;
            let mut changed = false;
            for found in pattern.find_iter(&text) {
                let before = text[..found.start()].chars().next_back();
                let after = text[found.end()..].chars().next();
                let identifier = |ch: char| ch.is_alphanumeric() || matches!(ch, '_' | '-');
                if before.is_some_and(identifier)
                    || after.is_some_and(identifier)
                    || (before == Some('<') && after == Some('>'))
                {
                    continue;
                }
                if !changed {
                    redacted.reserve(text.len());
                    changed = true;
                }
                redacted.push_str(&text[end..found.start()]);
                redacted.push_str(replacement);
                end = found.end();
            }
            if changed {
                redacted.push_str(&text[end..]);
                text = Cow::Owned(redacted);
            }
        }
        text.into_owned()
    }
}

#[derive(Default)]
pub struct StreamingRedactor {
    quoted: Option<QuotedCredential>,
    pending_value: Option<CredentialValue>,
}

#[derive(Clone, Copy)]
enum CredentialValue {
    Word,
    Header,
}

struct QuotedCredential {
    quote: char,
    escaped: bool,
}

impl QuotedCredential {
    fn unfinished(text: &str) -> Option<Self> {
        let mut active: Option<Self> = None;
        let mut escaped = false;
        for ch in text.chars() {
            if let Some(quoted) = active.as_mut() {
                if quoted.escaped {
                    quoted.escaped = false;
                } else if ch == '\\' {
                    quoted.escaped = true;
                } else if ch == quoted.quote {
                    active = None;
                }
            } else if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if matches!(ch, '"' | '\'') {
                active = Some(Self {
                    quote: ch,
                    escaped: false,
                });
            } else if ch.is_whitespace() {
                break;
            }
        }
        active
    }
    fn consume(&mut self, text: &str) -> Option<usize> {
        for (ix, ch) in text.char_indices() {
            if self.escaped {
                self.escaped = false;
            } else if ch == '\\' {
                self.escaped = true;
            } else if ch == self.quote {
                return Some(ix + ch.len_utf8());
            }
        }
        None
    }
}

impl StreamingRedactor {
    pub fn redact(&mut self, mut text: &str) -> String {
        if let Some(kind) = self.pending_value.take() {
            text = text.trim_start_matches(char::is_whitespace);
            if text.is_empty() {
                self.pending_value = Some(kind);
                return String::new();
            }
            if matches!(kind, CredentialValue::Header)
                && ["Bearer", "Basic"]
                    .iter()
                    .any(|scheme| text.trim().eq_ignore_ascii_case(scheme))
            {
                self.pending_value = Some(kind);
                return REDACTED.to_owned();
            }
            if let Some(quote @ ('"' | '\'')) = text.chars().next() {
                let mut quoted = QuotedCredential {
                    quote,
                    escaped: false,
                };
                if let Some(end) = quoted.consume(&text[quote.len_utf8()..]) {
                    return format!("{REDACTED}{}", self.redact(&text[quote.len_utf8() + end..]));
                }
                self.quoted = Some(quoted);
                return REDACTED.to_owned();
            }
            let end = match kind {
                CredentialValue::Word => text.find(char::is_whitespace).unwrap_or(text.len()),
                CredentialValue::Header => text.len(),
            };
            return format!("{REDACTED}{}", self.redact(&text[end..]));
        }
        let mut prefix = String::new();
        if let Some(mut quoted) = self.quoted.take() {
            prefix.push_str(REDACTED);
            if let Some(end) = quoted.consume(text) {
                text = &text[end..];
            } else {
                self.quoted = Some(quoted);
                return prefix;
            }
        }
        if !has_redaction_trigger(text) {
            if prefix.is_empty() {
                return text.to_owned();
            }
            prefix.push_str(text);
            return prefix;
        }
        let matches = REDACTION_SET.matches(text);
        if !matches.matched_any() {
            if prefix.is_empty() {
                return text.to_owned();
            }
            prefix.push_str(text);
            return prefix;
        }
        let patterns = &*REDACTION_PATTERNS;
        let mut values: Vec<_> = matches
            .iter()
            .flat_map(|ix| patterns[ix].0.captures_iter(text))
            .filter_map(|capture| {
                capture
                    .name("credential")
                    .map(|value| (value.range(), CredentialValue::Word))
                    .or_else(|| {
                        capture
                            .name("header")
                            .map(|value| (value.range(), CredentialValue::Header))
                    })
            })
            .collect();
        values.sort_by_key(|(range, _)| range.start);
        let mut covered = 0;
        for (range, kind) in values {
            if range.start < covered || (range.is_empty() && self.pending_value.is_some()) {
                continue;
            }
            covered = range.end;
            if range.is_empty() {
                self.pending_value = Some(kind);
            }
            if let Some(quoted) = QuotedCredential::unfinished(&text[range.start..]) {
                self.quoted = Some(quoted);
            }
        }
        let mut redacted = Cow::Borrowed(text);
        for ix in matches.iter() {
            let (pattern, replacement) = &patterns[ix];
            if let Cow::Owned(replaced) = pattern.replace_all(&redacted, *replacement) {
                redacted = Cow::Owned(replaced);
            }
        }
        if prefix.is_empty() {
            redacted.into_owned()
        } else {
            prefix.push_str(&redacted);
            prefix
        }
    }
}

pub fn redact_args(args: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut redact_next = false;
    let mut authorization_scheme = false;
    args.into_iter()
        .map(|arg| {
            if redact_next {
                if authorization_scheme
                    && (arg.eq_ignore_ascii_case("basic") || arg.eq_ignore_ascii_case("bearer"))
                {
                    authorization_scheme = false;
                    return arg;
                }
                redact_next = false;
                authorization_scheme = false;
                return REDACTED.to_owned();
            }
            let key = arg
                .split('=')
                .next()
                .unwrap_or_default()
                .trim_end_matches(':')
                .to_ascii_lowercase();
            if matches!(
                key.as_str(),
                "-p" | "--password"
                    | "--token"
                    | "--secret"
                    | "--api_key"
                    | "--api-key"
                    | "--authorization"
                    | "authorization"
                    | "bearer"
            ) {
                if arg.contains('=') {
                    return format!("{key}={REDACTED}");
                }
                redact_next = true;
                authorization_scheme = matches!(key.as_str(), "authorization" | "--authorization");
                return arg;
            }
            if arg.starts_with("-p") && !arg.starts_with("--") && arg.len() > 2 {
                return format!("-p{REDACTED}");
            }
            redact_text(&arg)
        })
        .collect()
}

fn truncate(text: String) -> String {
    truncate_to(text, OUTPUT_LIMIT_BYTES)
}
fn truncate_to(mut text: String, limit: usize) -> String {
    if text.len() > limit {
        let mut boundary = limit;
        while !text.is_char_boundary(boundary) {
            boundary -= 1;
        }
        text.truncate(boundary);
    }
    text
}
