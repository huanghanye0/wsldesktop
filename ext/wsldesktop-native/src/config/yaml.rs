//! Lossless event-preserving YAML patcher for WSLC `settings.yaml`.

use std::borrow::Cow;
use std::collections::BTreeMap;

use sha2::{Digest, Sha256};
use yaml_rust2::parser::{Event, Parser};
use yaml_rust2::scanner::Marker;

use crate::api::{ConfigDiagnostic, ConfigFieldMeta, KeyValueEntry};

/// Known WSLC `settings.yaml` schema fields (12 entries).
pub fn wslc_settings_fields() -> Vec<ConfigFieldMeta> {
    let field = |key: &str,
                 group: &str,
                 kind: &str,
                 choices: &[&str],
                 default_value: Option<&str>,
                 experimental: bool| ConfigFieldMeta {
        key: key.to_owned(),
        group: group.to_owned(),
        kind: kind.to_owned(),
        choices: choices.iter().map(|s| (*s).to_owned()).collect(),
        default_value: default_value.map(str::to_owned),
        advanced: false,
        experimental,
        wsl2_only: false,
        min_wsl: None,
        min_windows: None,
    };
    vec![
        field(
            "session.cpuCount",
            "session",
            "positiveCount",
            &[],
            None,
            false,
        ),
        field("session.memorySize", "session", "size", &[], None, false),
        field(
            "session.maxStorageSize",
            "session",
            "size",
            &[],
            None,
            false,
        ),
        field(
            "session.networkingMode",
            "session",
            "choice",
            &["nat", "mirrored", "bridged"],
            Some("nat"),
            false,
        ),
        field(
            "session.hostFileShareMode",
            "session",
            "choice",
            &["9p", "virtiofs", "none"],
            Some("virtiofs"),
            false,
        ),
        field(
            "session.dnsTunneling",
            "session",
            "boolean",
            &[],
            Some("true"),
            false,
        ),
        field(
            "session.hostLoopback",
            "session",
            "boolean",
            &[],
            Some("true"),
            false,
        ),
        field(
            "credentialStore",
            "general",
            "choice",
            &["wincred", "file"],
            Some("wincred"),
            false,
        ),
        field(
            "experimental.portRelay",
            "experimental",
            "boolean",
            &[],
            Some("false"),
            true,
        ),
        field(
            "session.defaultBindingAddress",
            "session",
            "ipv4",
            &[],
            Some("127.0.0.1"),
            false,
        ),
        field(
            "session.storagePath",
            "session",
            "windowsPath",
            &[],
            None,
            false,
        ),
        field(
            "session.idleTimeout",
            "session",
            "signedTimeout",
            &[],
            None,
            false,
        ),
    ]
}

const KNOWN_KEYS: &[&str] = &[
    "session.cpuCount",
    "session.memorySize",
    "session.maxStorageSize",
    "session.networkingMode",
    "session.hostFileShareMode",
    "session.dnsTunneling",
    "session.hostLoopback",
    "credentialStore",
    "experimental.portRelay",
    "session.defaultBindingAddress",
    "session.storagePath",
    "session.idleTimeout",
];

/// Parsed lossless representation of WSLC `settings.yaml`.
#[derive(Debug, Clone)]
pub struct WslcSettingsDocument {
    /// Whether the original text began with a UTF-8 BOM.
    pub has_bom: bool,
    /// Original line ending (`"\r\n"` or `"\n"`).
    pub line_ending: &'static str,
    /// Raw body without BOM.
    pub body: String,
    /// Flattened dotted key -> scalar value map.
    pub values: BTreeMap<String, String>,
    /// Dotted paths not present in the 12 known settings.
    pub unknown_paths: Vec<String>,
    /// Syntax and semantic validation diagnostics.
    pub diagnostics: Vec<ConfigDiagnostic>,
}

impl WslcSettingsDocument {
    /// Parses `raw` YAML text while recording BOM, line endings, known/unknown keys, and errors.
    pub fn parse(raw: &str) -> Self {
        let has_bom = raw.starts_with('\u{FEFF}');
        let body = raw.strip_prefix('\u{FEFF}').unwrap_or(raw).to_owned();
        let line_ending = if body.contains("\r\n") { "\r\n" } else { "\n" };

        let mut values = BTreeMap::new();
        let mut unknown_paths = Vec::new();
        let mut diagnostics = Vec::new();

        if !body.trim().is_empty() {
            let mut parser = Parser::new_from_str(&body);
            let mut stack: Vec<MapState> = Vec::new();

            loop {
                match parser.next_token() {
                    Ok((event, marker)) => match event {
                        Event::StreamEnd => break,
                        Event::MappingStart(..) => {
                            let prefix = if let Some(top) = stack.last_mut() {
                                top.pending_key.take()
                            } else {
                                None
                            };
                            stack.push(MapState {
                                prefix,
                                expecting_key: true,
                                pending_key: None,
                            });
                        }
                        Event::MappingEnd => {
                            stack.pop();
                            if let Some(parent) = stack.last_mut() {
                                parent.expecting_key = true;
                                parent.pending_key = None;
                            }
                        }
                        Event::Scalar(val, _, _, _) => {
                            if let Some(top) = stack.last_mut() {
                                if top.expecting_key {
                                    top.pending_key = Some(val);
                                    top.expecting_key = false;
                                } else {
                                    let key_name = top.pending_key.take().unwrap_or_default();
                                    let full_key = build_path(&stack, &key_name);
                                    if !full_key.is_empty() {
                                        if KNOWN_KEYS.contains(&full_key.as_str()) {
                                            if let Some(msg) = validate_yaml_value(&full_key, &val)
                                            {
                                                diagnostics.push(diag_at(&marker, msg, "error"));
                                            }
                                        } else if !unknown_paths.contains(&full_key) {
                                            unknown_paths.push(full_key.clone());
                                        }
                                        values.insert(full_key, val);
                                    }
                                    if let Some(top) = stack.last_mut() {
                                        top.expecting_key = true;
                                    }
                                }
                            }
                        }
                        Event::SequenceStart(..) | Event::SequenceEnd | Event::Alias(_) => {
                            if let Some(top) = stack.last_mut()
                                && !top.expecting_key
                            {
                                if let Some(k) = top.pending_key.take() {
                                    let full = build_path(&stack, &k);
                                    if !KNOWN_KEYS.contains(&full.as_str())
                                        && !unknown_paths.contains(&full)
                                    {
                                        unknown_paths.push(full);
                                    }
                                }
                                if let Some(top) = stack.last_mut() {
                                    top.expecting_key = true;
                                }
                            }
                        }
                        _ => {}
                    },
                    Err(err) => {
                        let m = err.marker();
                        diagnostics.push(ConfigDiagnostic {
                            line: m.line() as u32,
                            column: (m.col() + 1) as u32,
                            message: err.info().to_owned(),
                            severity: "error".to_owned(),
                        });
                        break;
                    }
                }
            }
        }

        Self {
            has_bom,
            line_ending,
            body,
            values,
            unknown_paths,
            diagnostics,
        }
    }

    /// Converts flattened entries to `KeyValueEntry` pairs for UI display.
    pub fn entries(&self) -> Vec<KeyValueEntry> {
        self.values
            .iter()
            .map(|(k, v)| KeyValueEntry {
                key: k.clone(),
                value: v.clone(),
            })
            .collect()
    }

    /// Validates that a replacement YAML source does not introduce new unknown paths.
    pub fn validate_replacement(&self, next_source: &str) -> Result<WslcSettingsDocument, String> {
        let next = Self::parse(next_source);
        if let Some(err) = next.diagnostics.iter().find(|d| d.severity == "error") {
            return Err(format!(
                "ERR_INVALID_ARGUMENT: line {}, col {}: {}",
                err.line, err.column, err.message
            ));
        }
        Ok(next)
    }

    /// Patches the requested dotted-key changes while preserving comments, whitespace, BOM, and line endings.
    pub fn with_changes(&self, changes: &BTreeMap<String, Option<String>>) -> String {
        let mut lines: Vec<Cow<'_, str>> = if self.body.is_empty() {
            Vec::new()
        } else {
            self.body
                .split('\n')
                .map(|l| Cow::Borrowed(l.strip_suffix('\r').unwrap_or(l)))
                .collect()
        };

        for (full_key, next_val) in changes {
            let mut parts = full_key.split('.');
            let section = parts.next().unwrap_or_default();
            match (parts.next(), parts.next()) {
                (None, _) => apply_top_level_change(&mut lines, section, next_val.as_deref()),
                (Some(key), None) => {
                    apply_nested_change(&mut lines, section, key, next_val.as_deref())
                }
                _ => {}
            }
        }

        let mut out = String::with_capacity(self.body.len() + 128);
        if self.has_bom {
            out.push('\u{FEFF}');
        }
        for (idx, line) in lines.iter().enumerate() {
            if idx > 0 {
                out.push_str(self.line_ending);
            }
            out.push_str(line);
        }
        out
    }
}

struct MapState {
    prefix: Option<String>,
    expecting_key: bool,
    pending_key: Option<String>,
}

fn build_path(stack: &[MapState], leaf: &str) -> String {
    let mut parts = Vec::with_capacity(stack.len() + 1);
    for frame in stack {
        if let Some(p) = &frame.prefix {
            parts.push(p.as_str());
        }
    }
    if !leaf.is_empty() {
        parts.push(leaf);
    }
    parts.join(".")
}

fn diag_at(marker: &Marker, message: String, severity: &str) -> ConfigDiagnostic {
    ConfigDiagnostic {
        line: marker.line() as u32,
        column: (marker.col() + 1) as u32,
        message,
        severity: severity.to_owned(),
    }
}

fn split_yaml_comment(line: &str) -> (&str, &str) {
    let mut in_single = false;
    let mut in_double = false;
    let bytes = line.as_bytes();
    for i in 0..bytes.len() {
        match bytes[i] {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single && (i == 0 || bytes[i - 1] != b'\\') => in_double = !in_double,
            b'#' if !in_single && !in_double && (i == 0 || bytes[i - 1].is_ascii_whitespace()) => {
                let prefix_end = line[..i].trim_end().len();
                return (&line[..prefix_end], &line[prefix_end..]);
            }
            _ => {}
        }
    }
    (line, "")
}

fn apply_top_level_change(lines: &mut Vec<Cow<'_, str>>, key: &str, value: Option<&str>) {
    let prefix = format!("{key}:");
    if let Some(idx) = lines.iter().position(|l| {
        !l.starts_with(' ')
            && !l.starts_with('\t')
            && !l.trim_start().starts_with('#')
            && l.starts_with(&prefix)
    }) {
        match value {
            Some(v) => {
                let (_, comment) = split_yaml_comment(&lines[idx]);
                lines[idx] = Cow::Owned(format!("{key}: {}{}", format_yaml_scalar(v), comment));
            }
            None => {
                lines.remove(idx);
            }
        }
    } else if let Some(v) = value {
        while lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
        }
        lines.push(Cow::Owned(format!("{key}: {}", format_yaml_scalar(v))));
        lines.push(Cow::Borrowed(""));
    }
}

fn apply_nested_change(
    lines: &mut Vec<Cow<'_, str>>,
    section: &str,
    key: &str,
    value: Option<&str>,
) {
    let sec_header = format!("{section}:");
    let key_prefix = format!("{key}:");

    if let Some(sec_idx) = lines.iter().position(|l| {
        !l.starts_with(' ')
            && !l.starts_with('\t')
            && !l.trim_start().starts_with('#')
            && l.trim_end() == sec_header
    }) {
        let mut end_idx = sec_idx + 1;
        let mut key_idx = None;
        let mut child_indent = "  ".to_owned();
        while end_idx < lines.len() {
            let line = &lines[end_idx];
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                end_idx += 1;
                continue;
            }
            let indent_len = line.len() - line.trim_start_matches([' ', '\t']).len();
            if indent_len == 0 {
                break;
            }
            child_indent = line[..indent_len].to_owned();
            if line[indent_len..].starts_with(&key_prefix) {
                key_idx = Some(end_idx);
            }
            end_idx += 1;
        }
        if let Some(kidx) = key_idx {
            match value {
                Some(v) => {
                    let (_, comment) = split_yaml_comment(&lines[kidx]);
                    lines[kidx] = Cow::Owned(format!(
                        "{child_indent}{key}: {}{}",
                        format_yaml_scalar(v),
                        comment
                    ));
                }
                None => {
                    lines.remove(kidx);
                }
            }
        } else if let Some(v) = value {
            // Insert right after the last non-empty child inside this section.
            let mut insert_at = end_idx;
            while insert_at > sec_idx + 1 && lines[insert_at - 1].trim().is_empty() {
                insert_at -= 1;
            }
            lines.insert(
                insert_at,
                Cow::Owned(format!("{child_indent}{key}: {}", format_yaml_scalar(v))),
            );
        }
    } else if let Some(v) = value {
        while lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
        }
        lines.push(Cow::Owned(sec_header));
        lines.push(Cow::Owned(format!("  {key}: {}", format_yaml_scalar(v))));
        lines.push(Cow::Borrowed(""));
    }
}

fn format_yaml_scalar(v: &str) -> String {
    if v.is_empty()
        || v.contains(':')
        || v.contains('#')
        || v.contains('\\')
        || v.starts_with(' ')
        || v.ends_with(' ')
    {
        format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        v.to_owned()
    }
}

/// Validates a known WSLC setting value against its schema constraint.
pub fn validate_yaml_value(key: &str, value: &str) -> Option<String> {
    let trimmed = value.trim();
    match key {
        "session.cpuCount" => match trimmed.parse::<u32>() {
            Ok(n) if n >= 1 => None,
            _ => Some("must be a positive integer".to_owned()),
        },
        "session.memorySize" | "session.maxStorageSize" => {
            if parse_binary_storage_bytes(trimmed).is_some() {
                None
            } else {
                Some("must be a storage size like 4GB or 512MB (1MiB..4TiB)".to_owned())
            }
        }
        "session.networkingMode" => {
            if matches!(trimmed, "nat" | "mirrored" | "bridged") {
                None
            } else {
                Some("must be nat, mirrored, or bridged".to_owned())
            }
        }
        "session.hostFileShareMode" => {
            if matches!(trimmed, "9p" | "virtiofs" | "none") {
                None
            } else {
                Some("must be 9p, virtiofs, or none".to_owned())
            }
        }
        "credentialStore" => {
            if matches!(trimmed, "wincred" | "file") {
                None
            } else {
                Some("must be wincred or file".to_owned())
            }
        }
        "session.dnsTunneling" | "session.hostLoopback" | "experimental.portRelay" => {
            if matches!(trimmed.to_ascii_lowercase().as_str(), "true" | "false") {
                None
            } else {
                Some("must be true or false".to_owned())
            }
        }
        "session.defaultBindingAddress" => {
            if trimmed.parse::<std::net::Ipv4Addr>().is_ok() {
                None
            } else {
                Some("must be a valid IPv4 address".to_owned())
            }
        }
        "session.storagePath" => {
            if looks_like_windows_abs_path(trimmed) {
                None
            } else {
                Some("must be an absolute Windows path".to_owned())
            }
        }
        "session.idleTimeout" => match trimmed.parse::<i64>() {
            Ok(n) if n >= -1 => None,
            _ => Some("must be -1 or a non-negative integer".to_owned()),
        },
        _ => None,
    }
}

/// Parses binary storage size strings (e.g. `4GB`, `512MB`, `1024MiB`) into bytes.
pub fn parse_binary_storage_bytes(s: &str) -> Option<u64> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    let split = t.find(|c: char| !c.is_ascii_digit()).unwrap_or(t.len());
    if split == 0 {
        return None;
    }
    let num: u64 = t[..split].parse().ok()?;
    let unit = t[split..].trim().to_ascii_lowercase();
    let mult: u64 = match unit.as_str() {
        "" | "b" => 1,
        "k" | "kb" | "kib" => 1024,
        "m" | "mb" | "mib" => 1024 * 1024,
        "g" | "gb" | "gib" => 1024 * 1024 * 1024,
        "t" | "tb" | "tib" => 1024 * 1024 * 1024 * 1024,
        _ => return None,
    };
    let bytes = num.checked_mul(mult)?;
    let min_bytes = 1024 * 1024;
    let max_bytes = u64::from(u32::MAX) * 1024 * 1024;
    (bytes >= min_bytes && bytes <= max_bytes).then_some(bytes)
}

/// Checks whether a string looks like a Windows absolute path (`C:\...` or `\\server\...`).
pub fn looks_like_windows_abs_path(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        return true;
    }
    s.starts_with(r"\\") && s.len() > 3
}

/// Returns the SHA-256 hex digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}
