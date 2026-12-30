//! Lossless INI parser/patcher and field schemas for `.wslconfig` and `/etc/wsl.conf`.

use std::collections::BTreeMap;

use crate::api::{ConfigDiagnostic, ConfigFieldMeta};
use crate::config::yaml::{looks_like_windows_abs_path, parse_binary_storage_bytes};

/// Full field metadata schema for `.wslconfig` (30 fields).
pub fn wslconfig_fields() -> Vec<ConfigFieldMeta> {
    let f = |key: &str,
             group: &str,
             kind: &str,
             choices: &[&str],
             default_value: Option<&str>,
             advanced: bool,
             experimental: bool,
             min_wsl: Option<&str>,
             min_windows: Option<u32>| ConfigFieldMeta {
        key: key.to_owned(),
        group: group.to_owned(),
        kind: kind.to_owned(),
        choices: choices.iter().map(|s| (*s).to_owned()).collect(),
        default_value: default_value.map(str::to_owned),
        advanced,
        experimental,
        wsl2_only: group == "wsl2",
        min_wsl: min_wsl.map(str::to_owned),
        min_windows,
    };
    vec![
        f(
            "wsl2.memory",
            "wsl2",
            "size",
            &[],
            None,
            false,
            false,
            None,
            None,
        ),
        f(
            "wsl2.processors",
            "wsl2",
            "positiveCount",
            &[],
            None,
            false,
            false,
            None,
            None,
        ),
        f(
            "wsl2.swap",
            "wsl2",
            "size",
            &[],
            None,
            false,
            false,
            None,
            None,
        ),
        f(
            "wsl2.swapFile",
            "wsl2",
            "windowsPath",
            &[],
            None,
            true,
            false,
            None,
            None,
        ),
        f(
            "wsl2.defaultVhdSize",
            "wsl2",
            "size",
            &[],
            None,
            true,
            false,
            Some("2.0.0"),
            None,
        ),
        f(
            "wsl2.networkingMode",
            "wsl2",
            "choice",
            &["nat", "mirrored", "bridged", "virtioproxy", "none"],
            Some("nat"),
            false,
            false,
            Some("2.0.0"),
            Some(22621),
        ),
        f(
            "wsl2.localhostForwarding",
            "wsl2",
            "boolean",
            &[],
            Some("true"),
            false,
            false,
            None,
            None,
        ),
        f(
            "wsl2.dnsTunneling",
            "wsl2",
            "boolean",
            &[],
            Some("true"),
            false,
            false,
            Some("2.0.0"),
            Some(22621),
        ),
        f(
            "wsl2.dnsProxy",
            "wsl2",
            "boolean",
            &[],
            Some("true"),
            true,
            false,
            Some("2.0.0"),
            None,
        ),
        f(
            "wsl2.firewall",
            "wsl2",
            "boolean",
            &[],
            Some("true"),
            false,
            false,
            Some("2.0.0"),
            Some(22621),
        ),
        f(
            "wsl2.autoProxy",
            "wsl2",
            "boolean",
            &[],
            Some("true"),
            false,
            false,
            Some("2.0.0"),
            None,
        ),
        f(
            "wsl2.guiApplications",
            "wsl2",
            "boolean",
            &[],
            Some("true"),
            false,
            false,
            None,
            None,
        ),
        f(
            "wsl2.gpuSupport",
            "wsl2",
            "boolean",
            &[],
            Some("true"),
            true,
            false,
            Some("2.4.0"),
            None,
        ),
        f(
            "wsl2.nestedVirtualization",
            "wsl2",
            "boolean",
            &[],
            Some("true"),
            true,
            false,
            None,
            None,
        ),
        f(
            "wsl2.vmIdleTimeout",
            "wsl2",
            "signedTimeout",
            &[],
            Some("60000"),
            true,
            false,
            None,
            None,
        ),
        f(
            "wsl2.safeMode",
            "wsl2",
            "boolean",
            &[],
            Some("false"),
            true,
            false,
            None,
            None,
        ),
        f(
            "wsl2.kernel",
            "wsl2",
            "windowsPath",
            &[],
            None,
            true,
            false,
            None,
            None,
        ),
        f(
            "wsl2.kernelModules",
            "wsl2",
            "windowsPath",
            &[],
            None,
            true,
            false,
            Some("2.4.0"),
            None,
        ),
        f(
            "wsl2.kernelCommandLine",
            "wsl2",
            "text",
            &[],
            None,
            true,
            false,
            None,
            None,
        ),
        f(
            "wsl2.debugConsole",
            "wsl2",
            "boolean",
            &[],
            Some("false"),
            true,
            false,
            None,
            None,
        ),
        f(
            "wsl2.earlyBootLogging",
            "wsl2",
            "boolean",
            &[],
            Some("false"),
            true,
            false,
            None,
            None,
        ),
        f(
            "wsl2.isolateDistroCgroup",
            "wsl2",
            "boolean",
            &[],
            Some("false"),
            true,
            false,
            None,
            None,
        ),
        f(
            "general.instanceIdleTimeout",
            "general",
            "signedTimeout",
            &[],
            None,
            true,
            false,
            Some("2.5.0"),
            None,
        ),
        f(
            "general.distributionInstallPath",
            "general",
            "windowsPath",
            &[],
            None,
            false,
            false,
            Some("2.5.0"),
            None,
        ),
        f(
            "experimental.autoMemoryReclaim",
            "experimental",
            "choice",
            &["disabled", "gradual", "dropCache"],
            Some("disabled"),
            false,
            true,
            Some("2.0.0"),
            None,
        ),
        f(
            "experimental.sparseVhd",
            "experimental",
            "boolean",
            &[],
            Some("false"),
            false,
            true,
            Some("2.0.0"),
            None,
        ),
        f(
            "experimental.hostAddressLoopback",
            "experimental",
            "boolean",
            &[],
            Some("false"),
            true,
            true,
            Some("2.0.0"),
            Some(22621),
        ),
        f(
            "experimental.ignoredPorts",
            "experimental",
            "ports",
            &[],
            None,
            true,
            true,
            Some("2.0.0"),
            Some(22621),
        ),
        f(
            "experimental.bestEffortDnsParsing",
            "experimental",
            "boolean",
            &[],
            Some("false"),
            true,
            true,
            Some("2.0.0"),
            None,
        ),
        f(
            "experimental.dnsTunnelingIpAddress",
            "experimental",
            "ipv4",
            &[],
            None,
            true,
            true,
            Some("2.0.0"),
            Some(22621),
        ),
        f(
            "experimental.initialAutoProxyTimeout",
            "experimental",
            "nonNegativeNumber",
            &[],
            Some("1000"),
            true,
            true,
            Some("2.0.0"),
            None,
        ),
    ]
}

/// Full field metadata schema for `/etc/wsl.conf` (21 fields).
pub fn wsl_conf_fields() -> Vec<ConfigFieldMeta> {
    let f = |key: &str,
             group: &str,
             kind: &str,
             choices: &[&str],
             default_value: Option<&str>,
             advanced: bool| ConfigFieldMeta {
        key: key.to_owned(),
        group: group.to_owned(),
        kind: kind.to_owned(),
        choices: choices.iter().map(|s| (*s).to_owned()).collect(),
        default_value: default_value.map(str::to_owned),
        advanced,
        experimental: false,
        wsl2_only: false,
        min_wsl: None,
        min_windows: None,
    };
    vec![
        f("boot.systemd", "boot", "boolean", &[], Some("true"), false),
        f("boot.command", "boot", "text", &[], None, true),
        f(
            "boot.initTimeout",
            "boot",
            "positiveCount",
            &[],
            Some("10000"),
            true,
        ),
        f(
            "boot.protectBinfmt",
            "boot",
            "boolean",
            &[],
            Some("true"),
            true,
        ),
        f("user.default", "user", "text", &[], None, false),
        f(
            "automount.enabled",
            "automount",
            "boolean",
            &[],
            Some("true"),
            false,
        ),
        f(
            "automount.root",
            "automount",
            "text",
            &[],
            Some("/mnt/"),
            false,
        ),
        f("automount.options", "automount", "text", &[], None, true),
        f(
            "automount.mountFsTab",
            "automount",
            "boolean",
            &[],
            Some("true"),
            false,
        ),
        f(
            "automount.ldconfig",
            "automount",
            "boolean",
            &[],
            Some("true"),
            true,
        ),
        f(
            "automount.cgroups",
            "automount",
            "choice",
            &["v1", "v2"],
            None,
            true,
        ),
        f(
            "network.generateHosts",
            "network",
            "boolean",
            &[],
            Some("true"),
            false,
        ),
        f(
            "network.generateResolvConf",
            "network",
            "boolean",
            &[],
            Some("true"),
            false,
        ),
        f("network.hostname", "network", "text", &[], None, false),
        f(
            "interop.enabled",
            "interop",
            "boolean",
            &[],
            Some("true"),
            false,
        ),
        f(
            "interop.appendWindowsPath",
            "interop",
            "boolean",
            &[],
            Some("true"),
            false,
        ),
        f("gpu.enabled", "gpu", "boolean", &[], Some("true"), false),
        f(
            "gpu.appendLibPath",
            "gpu",
            "boolean",
            &[],
            Some("true"),
            true,
        ),
        f(
            "time.useWindowsTimezone",
            "time",
            "boolean",
            &[],
            Some("true"),
            false,
        ),
    ]
}

/// Parsed INI snapshot with values, unknown keys, and syntax diagnostics.
#[derive(Debug, Clone)]
pub struct ParsedIni {
    /// Detected line ending (`"\r\n"` or `"\n"`).
    pub line_ending: &'static str,
    /// Flattened `section.key -> value` map (keys normalized lowercase for comparison, stored canonical).
    pub values: BTreeMap<String, String>,
    /// Keys not present in the target field schema.
    pub unknown_keys: Vec<String>,
    /// Syntax or validation diagnostics.
    pub diagnostics: Vec<ConfigDiagnostic>,
}

/// Parses an INI document (`.wslconfig` or `/etc/wsl.conf`) preserving diagnostics for duplicates and syntax errors.
pub fn parse_ini(source: &str, schema: &[ConfigFieldMeta]) -> ParsedIni {
    let line_ending = if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut current_section = String::new();
    let mut values = BTreeMap::new();
    let mut unknown_keys = Vec::new();
    let mut diagnostics = Vec::new();
    let mut seen_lower = std::collections::HashSet::new();

    for (idx, raw_line) in source.split('\n').enumerate() {
        let line_no = (idx + 1) as u32;
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if trimmed.starts_with('[') {
            if let Some(close) = trimmed.find(']') {
                let sec = trimmed[1..close].trim();
                if sec.is_empty() {
                    diagnostics.push(ConfigDiagnostic {
                        line: line_no,
                        column: 1,
                        message: "empty section header".to_owned(),
                        severity: "error".to_owned(),
                    });
                } else {
                    current_section = sec.to_owned();
                }
            } else {
                diagnostics.push(ConfigDiagnostic {
                    line: line_no,
                    column: 1,
                    message: "unclosed section header".to_owned(),
                    severity: "error".to_owned(),
                });
            }
            continue;
        }
        let Some(eq) = line.find('=') else {
            diagnostics.push(ConfigDiagnostic {
                line: line_no,
                column: 1,
                message: "expected key = value".to_owned(),
                severity: "error".to_owned(),
            });
            continue;
        };
        let key = line[..eq].trim();
        if key.is_empty() {
            diagnostics.push(ConfigDiagnostic {
                line: line_no,
                column: 1,
                message: "missing key name".to_owned(),
                severity: "error".to_owned(),
            });
            continue;
        }
        let raw_val = &line[eq + 1..];
        let val = strip_inline_ini_value(raw_val);
        let full_key = if current_section.is_empty() {
            key.to_owned()
        } else {
            format!("{current_section}.{key}")
        };
        let lower = full_key.to_ascii_lowercase();
        if !seen_lower.insert(lower.clone()) {
            diagnostics.push(ConfigDiagnostic {
                line: line_no,
                column: 1,
                message: format!("duplicate key `{full_key}`"),
                severity: "warning".to_owned(),
            });
        }
        if let Some(meta) = schema
            .iter()
            .find(|f| f.key.eq_ignore_ascii_case(&full_key))
        {
            if let Some(err) = validate_ini_value(&meta.kind, &val, &meta.choices) {
                diagnostics.push(ConfigDiagnostic {
                    line: line_no,
                    column: (eq + 2) as u32,
                    message: err,
                    severity: "error".to_owned(),
                });
            }
            values.insert(meta.key.clone(), val);
        } else {
            if !unknown_keys.contains(&full_key) {
                unknown_keys.push(full_key.clone());
            }
            values.insert(full_key, val);
        }
    }

    ParsedIni {
        line_ending,
        values,
        unknown_keys,
        diagnostics,
    }
}

fn strip_inline_ini_value(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = rest.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            } else if c == '"' {
                break;
            } else {
                out.push(c);
            }
        }
        return out;
    }
    if let Some(rest) = trimmed.strip_prefix('\'')
        && let Some(end) = rest.find('\'')
    {
        return rest[..end].to_owned();
    }
    // Strip unquoted trailing comment preceded by whitespace.
    let bytes = trimmed.as_bytes();
    for i in 0..bytes.len() {
        if (bytes[i] == b'#' || bytes[i] == b';') && i > 0 && bytes[i - 1].is_ascii_whitespace() {
            return trimmed[..i].trim_end().to_owned();
        }
    }
    trimmed.to_owned()
}

fn split_ini_inline_comment(line: &str) -> (&str, &str) {
    let mut in_single = false;
    let mut in_double = false;
    let bytes = line.as_bytes();
    for i in 0..bytes.len() {
        match bytes[i] {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single && (i == 0 || bytes[i - 1] != b'\\') => in_double = !in_double,
            b'#' | b';'
                if !in_single && !in_double && i > 0 && bytes[i - 1].is_ascii_whitespace() =>
            {
                let end = line[..i].trim_end().len();
                return (&line[..end], &line[end..]);
            }
            _ => {}
        }
    }
    (line, "")
}

/// Losslessly patches an INI section/key, preserving comments, whitespace, ordering, and line endings.
pub fn patch_ini(source: &str, section: &str, key: &str, value: Option<&str>) -> String {
    let eol = if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut lines: Vec<String> = if source.is_empty() {
        Vec::new()
    } else {
        source
            .split('\n')
            .map(|l| l.strip_suffix('\r').unwrap_or(l).to_owned())
            .collect()
    };

    let mut sec_start: Option<usize> = None;
    let mut sec_end: usize = lines.len();
    let mut current_sec = String::new();
    let mut key_indices: Vec<usize> = Vec::new();

    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let name = trimmed[1..trimmed.len() - 1].trim();
            if sec_start.is_some() && sec_end == lines.len() {
                sec_end = i;
            }
            current_sec = name.to_owned();
            if name.eq_ignore_ascii_case(section) && sec_start.is_none() {
                sec_start = Some(i);
            }
            continue;
        }
        if current_sec.eq_ignore_ascii_case(section)
            && !trimmed.is_empty()
            && !trimmed.starts_with('#')
            && !trimmed.starts_with(';')
            && let Some(eq) = line.find('=')
            && line[..eq].trim().eq_ignore_ascii_case(key)
        {
            key_indices.push(i);
        }
    }

    match value {
        Some(new_val) => {
            if let Some(&first_idx) = key_indices.first() {
                let (_, comment) = split_ini_inline_comment(&lines[first_idx]);
                lines[first_idx] = format!("{key}={}{}", format_ini_value(new_val), comment);
                // Deduplicate extra occurrences in reverse order.
                for &dup in key_indices.iter().skip(1).rev() {
                    lines.remove(dup);
                }
            } else if let Some(start) = sec_start {
                let mut insert_at = sec_end;
                while insert_at > start + 1 && lines[insert_at - 1].trim().is_empty() {
                    insert_at -= 1;
                }
                lines.insert(insert_at, format!("{key}={}", format_ini_value(new_val)));
            } else {
                while lines.last().is_some_and(|l| l.is_empty()) {
                    lines.pop();
                }
                if !lines.is_empty() {
                    lines.push(String::new());
                }
                lines.push(format!("[{section}]"));
                lines.push(format!("{key}={}", format_ini_value(new_val)));
                lines.push(String::new());
            }
        }
        None => {
            for &idx in key_indices.iter().rev() {
                let (_, comment) = split_ini_inline_comment(&lines[idx]);
                let comment_trimmed = comment.trim();
                if !comment_trimmed.is_empty() {
                    lines[idx] = comment_trimmed.to_owned();
                } else {
                    lines.remove(idx);
                }
            }
        }
    }

    lines.join(eol)
}

fn format_ini_value(v: &str) -> String {
    if v.contains('#') || v.contains(';') || v.starts_with(' ') || v.ends_with(' ') {
        format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        v.to_owned()
    }
}

/// Validates a typed INI value against the schema field kind.
pub fn validate_ini_value(kind: &str, value: &str, choices: &[String]) -> Option<String> {
    let t = value.trim();
    match kind {
        "boolean" => {
            if matches!(t.to_ascii_lowercase().as_str(), "true" | "false") {
                None
            } else {
                Some("must be true or false".to_owned())
            }
        }
        "choice" => {
            if choices.iter().any(|c| c.eq_ignore_ascii_case(t)) {
                None
            } else {
                Some(format!("must be one of: {}", choices.join(", ")))
            }
        }
        "size" => {
            if parse_binary_storage_bytes(t).is_some() {
                None
            } else {
                Some("must be a size such as 8GB or 512MB".to_owned())
            }
        }
        "positiveCount" => match t.parse::<u64>() {
            Ok(n) if n >= 1 => None,
            _ => Some("must be a positive integer".to_owned()),
        },
        "nonNegativeNumber" => match t.parse::<u64>() {
            Ok(_) => None,
            _ => Some("must be a non-negative integer".to_owned()),
        },
        "signedTimeout" => match t.parse::<i64>() {
            Ok(n) if n >= -1 => None,
            _ => Some("must be -1 or a non-negative integer".to_owned()),
        },
        "windowsPath" => {
            if looks_like_windows_abs_path(t) {
                None
            } else {
                Some("must be an absolute Windows path".to_owned())
            }
        }
        "ipv4" => {
            if t.parse::<std::net::Ipv4Addr>().is_ok() {
                None
            } else {
                Some("must be a valid IPv4 address".to_owned())
            }
        }
        "ports" => {
            let valid = t.split(',').all(|part| {
                let p = part.trim();
                !p.is_empty() && p.parse::<u16>().is_ok_and(|n| n >= 1)
            });
            if valid {
                None
            } else {
                Some("must be a comma-separated list of ports (1-65535)".to_owned())
            }
        }
        _ => None,
    }
}
