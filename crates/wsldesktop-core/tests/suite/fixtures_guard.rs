use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::support::TestDir;

use super::common::utf16le_bom;

const REQUIRED_SUBDIRS: &[&str] = &["wsl", "lxss", "vhdx", "wslc", "configs"];
const MAX_FIXTURE_BYTES: u64 = 64 * 1024;

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, out);
        } else if path.is_file() {
            out.push(path);
        }
    }
}

fn is_redacted(raw: &str) -> bool {
    let t = raw
        .trim()
        .trim_matches(|c| matches!(c, '"' | '\'' | ',' | ';' | '}' | ']'));
    t.is_empty() || t.eq_ignore_ascii_case("<REDACTED>") || (t.starts_with('<') && t.ends_with('>'))
}

fn any_match(haystack: &str, needle: &str, mut pred: impl FnMut(usize) -> bool) -> bool {
    let mut from = 0;
    while let Some(pos) = haystack[from..].find(needle) {
        let end = from + pos + needle.len();
        if pred(end) {
            return true;
        }
        from = end;
    }
    false
}

fn contains_unsanitized_user_path(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [r":\users\", r":\\users\\", ":/users/"]
        .into_iter()
        .any(|marker| {
            any_match(&lower, marker, |after| {
                let rest = &text[after..];
                let end = rest
                    .find(['\\', '/', '"', '\'', ' ', '\t', '\r', '\n', ',', '}'])
                    .unwrap_or(rest.len());
                let seg = &rest[..end];
                !(seg.is_empty()
                    || (seg.starts_with('<') && seg.ends_with('>'))
                    || matches!(seg.to_ascii_lowercase().as_str(), "public" | "default"))
            })
        })
}

fn contains_unsanitized_sid(text: &str) -> bool {
    any_match(text, "S-1-5-21-", |after| {
        text[after..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_digit())
    })
}

fn has_unredacted_after(line: &str, lower: &str, marker: &str) -> bool {
    any_match(lower, marker, |start| {
        !is_redacted(line[start..].split_whitespace().next().unwrap_or(""))
    })
}

fn contains_unsanitized_credential(text: &str) -> bool {
    text.lines().any(|line| {
        let lower = line.to_ascii_lowercase();
        ["--password=", "--password ", "bearer "]
            .into_iter()
            .any(|m| has_unredacted_after(line, &lower, m))
            || (lower.contains("login ") && has_unredacted_after(line, &lower, " -p "))
            || any_match(&lower, "authorization:", |after| {
                let mut parts = line[after..].split_whitespace();
                let first = parts.next().unwrap_or("");
                let val = if first.eq_ignore_ascii_case("bearer")
                    || first.eq_ignore_ascii_case("basic")
                {
                    parts.next().unwrap_or("")
                } else {
                    first
                };
                !is_redacted(val)
            })
            || any_match(&lower, "://", |after| {
                let rest = &line[after..];
                let end = rest.find(['/', ' ', '\t', '"', '\'']).unwrap_or(rest.len());
                rest[..end]
                    .split_once('@')
                    .and_then(|(userinfo, _)| userinfo.split_once(':'))
                    .is_some_and(|(_, pass)| !is_redacted(pass))
            })
            || ["api_key", "secret", "token", "password"]
                .into_iter()
                .any(|key| {
                    any_match(&lower, key, |after| {
                        let trimmed = line[after..].trim_start_matches(['"', '\'', ' ', '\t']);
                        trimmed
                            .strip_prefix('=')
                            .or_else(|| trimmed.strip_prefix(':'))
                            .is_some_and(|v| {
                                !is_redacted(v.split_whitespace().next().unwrap_or(""))
                            })
                    })
                })
    })
}

fn decode_text_fixture(bytes: &[u8]) -> Option<String> {
    if bytes.starts_with(&[0xFF, 0xFE]) && bytes.len().is_multiple_of(2) {
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        return String::from_utf16(&units).ok();
    }
    std::str::from_utf8(bytes).ok().map(ToOwned::to_owned)
}

fn validate_fixtures_dir(root: &Path) -> Vec<String> {
    let mut violations: Vec<String> = REQUIRED_SUBDIRS
        .iter()
        .filter(|s| !root.join(s).is_dir())
        .map(|s| format!("missing required fixture directory: {s}"))
        .collect();
    let mut files = Vec::new();
    collect_files(root, &mut files);
    files.sort();
    for file in files {
        let display = file
            .strip_prefix(root)
            .unwrap_or(&file)
            .display()
            .to_string();
        match fs::metadata(&file) {
            Ok(meta) if meta.len() > MAX_FIXTURE_BYTES => {
                violations.push(format!(
                    "{display}: size {} bytes exceeds limit of {MAX_FIXTURE_BYTES} bytes",
                    meta.len()
                ));
                continue;
            }
            Err(err) => {
                violations.push(format!("{display}: failed to read metadata: {err}"));
                continue;
            }
            Ok(_) => {}
        }
        if let Ok(bytes) = fs::read(&file)
            && let Some(text) = decode_text_fixture(&bytes)
        {
            if contains_unsanitized_user_path(&text) {
                violations.push(format!("{display}: contains unsanitized user path"));
            }
            if contains_unsanitized_sid(&text) {
                violations.push(format!("{display}: contains unsanitized Windows SID"));
            }
            if contains_unsanitized_credential(&text) {
                violations.push(format!("{display}: contains unsanitized credential"));
            }
        }
    }
    violations
}

fn seeded_dir() -> TestDir {
    let dir = TestDir::new();
    for subdir in REQUIRED_SUBDIRS {
        fs::create_dir_all(dir.path().join(subdir)).unwrap();
    }
    dir
}

fn assert_violations(root: &Path, expected: &[&str]) {
    let violations = validate_fixtures_dir(root);
    assert_eq!(
        violations.len(),
        expected.len(),
        "unexpected violations: {violations:?}"
    );
    for needle in expected {
        assert!(
            violations.iter().any(|v| v.contains(needle)),
            "missing {needle} in {violations:?}"
        );
    }
}

#[test]
fn repository_fixtures_pass_guard() {
    assert_violations(&Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures"), &[]);
}

#[test]
fn missing_required_subdirectory_is_rejected() {
    let temp = TestDir::new();
    fs::create_dir_all(temp.path().join("wsl")).unwrap();
    assert_violations(temp.path(), &["lxss", "vhdx", "wslc", "configs"]);
}

#[test]
fn oversized_fixture_file_is_rejected() {
    let temp = seeded_dir();
    fs::write(temp.path().join("vhdx/ok.bin"), vec![0u8; 64 * 1024]).unwrap();
    fs::write(
        temp.path().join("vhdx/too_large.bin"),
        vec![0u8; 64 * 1024 + 1],
    )
    .unwrap();
    let violations = validate_fixtures_dir(temp.path());
    assert_eq!(violations.len(), 1, "unexpected violations: {violations:?}");
    assert!(violations[0].contains("too_large.bin") && violations[0].contains("65536"));
}

#[test]
fn unsanitized_user_paths_are_rejected_and_placeholders_allowed() {
    let temp = seeded_dir();
    for (rel, content) in [
        (
            "lxss/clean.json",
            r#"{"BasePath": "C:\\Users\\<USER>\\AppData\\Local\\Packages\\Ubuntu", "Sid": "<SID>"}"#,
        ),
        (
            "lxss/leaked_win.json",
            r#"{"BasePath": "C:\\Users\\alice\\AppData\\Local\\Packages\\Ubuntu"}"#,
        ),
        (
            "wsl/leaked_sid.txt",
            "S-1-5-21-3623811015-3361044348-30300820-1013",
        ),
    ] {
        fs::write(temp.path().join(rel), content).unwrap();
    }
    assert_violations(temp.path(), &["leaked_win.json", "leaked_sid.txt"]);
}

#[test]
fn unsanitized_credentials_are_rejected_and_redacted_allowed() {
    let temp = seeded_dir();
    for (rel, content) in [
        (
            "wslc/clean_creds.txt",
            "wslc login --password <REDACTED>\nAuthorization: Bearer <REDACTED>\nAuthorization: Basic <REDACTED>\nhttps://<USER>:<REDACTED>@registry.example.com\napi_key=<REDACTED>\n{\"password\": \"<REDACTED>\"}\n",
        ),
        (
            "wslc/leaked_password.txt",
            "wslc login --password <REDACTED> --password supersecret",
        ),
        (
            "wslc/leaked_short_flag.txt",
            "wslc login -u alice -p hunter2",
        ),
        (
            "wslc/leaked_bearer.txt",
            "Authorization: Bearer ghp_1234567890abcdef",
        ),
        ("wslc/leaked_basic.txt", "Authorization: Basic dXNlcjpwYXNz"),
        (
            "wslc/leaked_url.txt",
            "https://alice:hunter2@registry.example.com/v2/",
        ),
        ("configs/leaked_key.yaml", "api_key: sk_live_abcdef12345"),
        (
            "wslc/leaked_json.json",
            r#"{"password": "real_secret_value"}"#,
        ),
    ] {
        fs::write(temp.path().join(rel), content).unwrap();
    }
    fs::write(
        temp.path().join("wsl/leaked_utf16.txt"),
        utf16le_bom(r"C:\Users\bob\ext4.vhdx"),
    )
    .unwrap();
    assert_violations(
        temp.path(),
        &[
            "leaked_password.txt",
            "leaked_short_flag.txt",
            "leaked_bearer.txt",
            "leaked_basic.txt",
            "leaked_url.txt",
            "leaked_key.yaml",
            "leaked_json.json",
            "leaked_utf16.txt",
        ],
    );
}
