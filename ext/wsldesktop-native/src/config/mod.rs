//! Host and guest configuration load/save/reset, snapshot construction, and backup orchestration.

mod backup;
mod ini;
pub mod yaml;

pub use self::backup::{list_backups, read_backup_bytes, write_backup};
pub use self::ini::{
    ParsedIni, parse_ini, patch_ini, validate_ini_value, wsl_conf_fields, wslconfig_fields,
};

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::api::{ConfigApprovals, ConfigSnapshot, GuestConfigRequest, KeyValueEntry};
use crate::config::yaml::{WslcSettingsDocument, sha256_hex, wslc_settings_fields};
use crate::platform::{run_hidden_command, system32_path};
use crate::runtime::command::{CommandLogRing, CommandOrigin, with_origin};
use crate::runtime::settings::atomic_write_bytes;
use crate::wsl::read_lxss_registry;

/// Maximum allowed config file size (256 KiB).
pub const MAX_CONFIG_BYTES: usize = 256 * 1024;

/// Verifies the guest config request's optional distro identity fields against the live registry.
fn verify_guest_identity(req: &GuestConfigRequest) -> Result<(), String> {
    if req.registry_id.is_none() && req.base_path.is_none() && req.version.is_none() {
        return Ok(());
    }
    let entries = read_lxss_registry();
    let Some(entry) = entries
        .iter()
        .find(|entry| entry.name.eq_ignore_ascii_case(&req.name))
    else {
        return Err(format!(
            "ERR_NOT_FOUND: distribution `{}` is not registered",
            req.name
        ));
    };
    if let Some(id) = req.registry_id.as_deref().filter(|s| !s.is_empty())
        && !entry.registry_id.eq_ignore_ascii_case(id)
    {
        return Err(
            "ERR_INVALID_ARGUMENT: distribution identity changed; refresh and retry".to_owned(),
        );
    }
    if let Some(base_path) = req.base_path.as_deref().filter(|s| !s.is_empty())
        && !entry
            .base_path
            .as_deref()
            .is_some_and(|cur| cur.eq_ignore_ascii_case(base_path))
    {
        return Err(
            "ERR_INVALID_ARGUMENT: distribution base path changed; refresh and retry".to_owned(),
        );
    }
    if let Some(version) = req.version
        && entry.version.is_some_and(|cur| cur != version)
    {
        return Err(
            "ERR_INVALID_ARGUMENT: distribution WSL version changed; refresh and retry".to_owned(),
        );
    }
    Ok(())
}

/// Losslessly patches a configuration source with dotted-key `changes`, validating values.
pub fn patch_config_source(
    kind: &str,
    source: &str,
    changes: &[KeyValueEntry],
) -> Result<String, String> {
    match kind {
        "wslcSettings" => {
            let doc = WslcSettingsDocument::parse(source);
            let mut map = std::collections::BTreeMap::new();
            for change in changes {
                map.insert(change.key.clone(), Some(change.value.clone()));
            }
            let next = doc.with_changes(&map);
            doc.validate_replacement(&next)?;
            Ok(next)
        }
        "wslconfig" | "wslConf" => {
            let schema = if kind == "wslConf" {
                wsl_conf_fields()
            } else {
                wslconfig_fields()
            };
            let mut cur = source.to_owned();
            for change in changes {
                if let Some(meta) = schema
                    .iter()
                    .find(|field| field.key.eq_ignore_ascii_case(&change.key))
                    && let Some(err) = validate_ini_value(&meta.kind, &change.value, &meta.choices)
                {
                    return Err(format!("ERR_INVALID_ARGUMENT: {}: {err}", change.key));
                }
                let (section, key) = change
                    .key
                    .split_once('.')
                    .unwrap_or(("", change.key.as_str()));
                cur = patch_ini(&cur, section, key, Some(&change.value));
            }
            Ok(cur)
        }
        other => Err(format!(
            "ERR_INVALID_ARGUMENT: unknown config kind `{other}`"
        )),
    }
}

/// Parses a configuration source and returns its diagnostics without writing anything.
pub fn validate_config_source(
    kind: &str,
    source: &str,
) -> Result<Vec<crate::api::ConfigDiagnostic>, String> {
    let snapshot = snapshot_from_bytes(kind, "draft", true, source.as_bytes(), false);
    Ok(snapshot.diagnostics)
}
/// Number of rotating backups retained per config target.
pub const MAX_BACKUPS: usize = 5;

/// Decodes raw config bytes detecting UTF-8, UTF-8 BOM, and UTF-16LE BOM.
pub fn decode_config_bytes(bytes: &[u8]) -> (String, &'static str) {
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        return (String::from_utf16_lossy(&units), "utf-16le-bom");
    }
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return (
            String::from_utf8_lossy(&bytes[3..]).into_owned(),
            "utf-8-bom",
        );
    }
    (String::from_utf8_lossy(bytes).into_owned(), "utf-8")
}

/// Encodes config text back using its original encoding marker.
pub fn encode_config_bytes(text: &str, encoding: &str) -> Vec<u8> {
    match encoding {
        "utf-16le-bom" => {
            let mut out = Vec::with_capacity(2 + text.len() * 2);
            out.extend_from_slice(&[0xFF, 0xFE]);
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_le_bytes());
            }
            out
        }
        "utf-8-bom" => {
            let mut out = Vec::with_capacity(3 + text.len());
            out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            out.extend_from_slice(text.as_bytes());
            out
        }
        _ => text.as_bytes().to_vec(),
    }
}

/// Resolves the host configuration file path for `.wslconfig` or `settings.yaml`.
pub fn host_config_path(kind: &str, wslc_settings_file: Option<&str>) -> Result<PathBuf, String> {
    match kind {
        "wslconfig" => {
            let home = std::env::var_os("USERPROFILE")
                .or_else(|| std::env::var_os("HOME"))
                .ok_or_else(|| "ERR_NOT_FOUND: USERPROFILE is not set".to_owned())?;
            Ok(PathBuf::from(home).join(".wslconfig"))
        }
        "wslcSettings" => {
            if let Some(p) = wslc_settings_file.filter(|s| !s.trim().is_empty()) {
                return Ok(PathBuf::from(p));
            }
            let local = std::env::var_os("LOCALAPPDATA")
                .ok_or_else(|| "ERR_NOT_FOUND: LOCALAPPDATA is not set".to_owned())?;
            Ok(PathBuf::from(local).join("wslc").join("settings.yaml"))
        }
        _ => Err(format!(
            "ERR_INVALID_ARGUMENT: unknown host config kind `{kind}`"
        )),
    }
}

/// Builds a [`ConfigSnapshot`] from raw bytes.
pub fn snapshot_from_bytes(
    kind: &str,
    path_label: &str,
    exists: bool,
    bytes: &[u8],
    read_only: bool,
) -> ConfigSnapshot {
    let fingerprint = sha256_hex(bytes);
    let (source, encoding) = decode_config_bytes(bytes);
    match kind {
        "wslcSettings" => {
            let doc = WslcSettingsDocument::parse(&source);
            ConfigSnapshot {
                kind: kind.to_owned(),
                path: path_label.to_owned(),
                exists,
                source,
                fingerprint,
                encoding: encoding.to_owned(),
                line_ending: if doc.line_ending == "\r\n" {
                    "crlf"
                } else {
                    "lf"
                }
                .to_owned(),
                values: doc.entries(),
                unknown_keys: doc.unknown_paths,
                diagnostics: doc.diagnostics,
                fields: wslc_settings_fields(),
                read_only,
                restart_scope: "wslcSession".to_owned(),
            }
        }
        "wslConf" => {
            let fields = wsl_conf_fields();
            let parsed = parse_ini(&source, &fields);
            ConfigSnapshot {
                kind: kind.to_owned(),
                path: path_label.to_owned(),
                exists,
                source,
                fingerprint,
                encoding: encoding.to_owned(),
                line_ending: if parsed.line_ending == "\r\n" {
                    "crlf"
                } else {
                    "lf"
                }
                .to_owned(),
                values: parsed
                    .values
                    .into_iter()
                    .map(|(k, v)| KeyValueEntry { key: k, value: v })
                    .collect(),
                unknown_keys: parsed.unknown_keys,
                diagnostics: parsed.diagnostics,
                fields,
                read_only,
                restart_scope: "distroStop".to_owned(),
            }
        }
        _ => {
            let fields = wslconfig_fields();
            let parsed = parse_ini(&source, &fields);
            ConfigSnapshot {
                kind: "wslconfig".to_owned(),
                path: path_label.to_owned(),
                exists,
                source,
                fingerprint,
                encoding: encoding.to_owned(),
                line_ending: if parsed.line_ending == "\r\n" {
                    "crlf"
                } else {
                    "lf"
                }
                .to_owned(),
                values: parsed
                    .values
                    .into_iter()
                    .map(|(k, v)| KeyValueEntry { key: k, value: v })
                    .collect(),
                unknown_keys: parsed.unknown_keys,
                diagnostics: parsed.diagnostics,
                fields,
                read_only,
                restart_scope: "wslShutdown".to_owned(),
            }
        }
    }
}

/// Loads `.wslconfig` or `settings.yaml` from disk.
pub fn load_host_config(
    kind: &str,
    wslc_settings_file: Option<&str>,
) -> Result<ConfigSnapshot, String> {
    let path = host_config_path(kind, wslc_settings_file)?;
    let path_str = path.display().to_string();
    if !path.exists() {
        return Ok(snapshot_from_bytes(kind, &path_str, false, &[], false));
    }
    let meta = fs::symlink_metadata(&path)
        .map_err(|e| format!("ERR_IO: failed to inspect config file: {e}"))?;
    if meta.file_type().is_symlink() {
        return Err("ERR_SYMLINK_REJECTED: refusing to read symlink config file".to_owned());
    }
    if meta.len() as usize > MAX_CONFIG_BYTES {
        return Err("ERR_TOO_LARGE: config file exceeds 256 KiB".to_owned());
    }
    let bytes = fs::read(&path).map_err(|e| format!("ERR_IO: failed to read config file: {e}"))?;
    Ok(snapshot_from_bytes(kind, &path_str, true, &bytes, false))
}

/// Saves `.wslconfig` or `settings.yaml` with SHA-256 concurrency check, approvals, and 5-backup rotation.
pub fn save_host_config(
    data_dir: &Path,
    kind: &str,
    wslc_settings_file: Option<&str>,
    expected: &ConfigSnapshot,
    source: &str,
    approvals: &ConfigApprovals,
) -> Result<ConfigSnapshot, String> {
    let path = host_config_path(kind, wslc_settings_file)?;
    let existing_bytes = if path.exists() {
        let meta = fs::symlink_metadata(&path)
            .map_err(|e| format!("ERR_IO: failed to inspect config file: {e}"))?;
        if meta.file_type().is_symlink() {
            return Err(
                "ERR_SYMLINK_REJECTED: refusing to overwrite symlink config file".to_owned(),
            );
        }
        fs::read(&path).map_err(|e| format!("ERR_IO: failed to read current config: {e}"))?
    } else {
        Vec::new()
    };
    let current_fp = sha256_hex(&existing_bytes);
    if current_fp != expected.fingerprint {
        return Err("ERR_CONFIG_CONFLICT: configuration changed on disk".to_owned());
    }

    let preview = snapshot_from_bytes(
        kind,
        &path.display().to_string(),
        true,
        source.as_bytes(),
        false,
    );
    if let Some(err) = preview.diagnostics.iter().find(|d| d.severity == "error") {
        return Err(format!(
            "ERR_INVALID_ARGUMENT: line {}, col {}: {}",
            err.line, err.column, err.message
        ));
    }
    if !preview.unknown_keys.is_empty() && !approvals.approve_unknown_keys.unwrap_or(false) {
        return Err(format!(
            "ERR_APPROVAL_REQUIRED: unknown keys require confirmation: {}",
            preview.unknown_keys.join(", ")
        ));
    }
    if kind == "wslconfig" {
        let old_sparse = expected
            .values
            .iter()
            .find(|v| v.key.eq_ignore_ascii_case("experimental.sparseVhd"))
            .map(|v| v.value.as_str());
        let new_sparse = preview
            .values
            .iter()
            .find(|v| v.key.eq_ignore_ascii_case("experimental.sparseVhd"))
            .map(|v| v.value.as_str());
        if old_sparse != new_sparse && !approvals.approve_sparse_change.unwrap_or(false) {
            return Err(
                "ERR_APPROVAL_REQUIRED: changing sparseVhd requires confirmation".to_owned(),
            );
        }
    }
    if kind == "wslcSettings" {
        let old_cs = expected
            .values
            .iter()
            .find(|v| v.key == "credentialStore")
            .map(|v| v.value.as_str());
        let new_cs = preview
            .values
            .iter()
            .find(|v| v.key == "credentialStore")
            .map(|v| v.value.as_str());
        if old_cs != new_cs && !approvals.approve_credential_store_change.unwrap_or(false) {
            return Err(
                "ERR_APPROVAL_REQUIRED: changing credentialStore requires confirmation".to_owned(),
            );
        }
        let old_sp = expected
            .values
            .iter()
            .find(|v| v.key == "session.storagePath")
            .map(|v| v.value.as_str());
        let new_sp = preview
            .values
            .iter()
            .find(|v| v.key == "session.storagePath")
            .map(|v| v.value.as_str());
        if old_sp != new_sp && !approvals.approve_storage_path_change.unwrap_or(false) {
            return Err(
                "ERR_APPROVAL_REQUIRED: changing storagePath requires confirmation".to_owned(),
            );
        }
    }

    if !existing_bytes.is_empty() {
        let _ = write_backup(data_dir, kind, &existing_bytes)?;
    }
    let encoded = encode_config_bytes(source, &expected.encoding);
    if encoded.len() > MAX_CONFIG_BYTES {
        return Err("ERR_TOO_LARGE: configuration exceeds 256 KiB".to_owned());
    }
    atomic_write_bytes(&path, &encoded)?;
    Ok(snapshot_from_bytes(
        kind,
        &path.display().to_string(),
        true,
        &encoded,
        false,
    ))
}

/// Generates a default/empty config file after backing up the existing copy.
pub fn reset_host_config(
    data_dir: &Path,
    kind: &str,
    wslc_settings_file: Option<&str>,
    expected: &ConfigSnapshot,
) -> Result<ConfigSnapshot, String> {
    let default_source = match kind {
        "wslcSettings" => "# WSLC settings.yaml\n",
        _ => "# WSL global configuration\n",
    };
    save_host_config(
        data_dir,
        kind,
        wslc_settings_file,
        expected,
        default_source,
        &ConfigApprovals {
            approve_unknown_keys: Some(true),
            approve_sparse_change: Some(true),
            approve_credential_store_change: Some(true),
            approve_storage_path_change: Some(true),
            ..Default::default()
        },
    )
}

const GUEST_READ_SCRIPT: &str = r#"if [ -L /etc/wsl.conf ]; then exit 43; fi
if [ ! -e /etc/wsl.conf ]; then exit 42; fi
if [ ! -f /etc/wsl.conf ]; then exit 44; fi
size=$(wc -c < /etc/wsl.conf)
if [ "$size" -gt 262144 ]; then exit 45; fi
cat /etc/wsl.conf"#;

fn terminate_guest_after_config(
    log_ring: &CommandLogRing,
    wsl: &str,
    name: &str,
) -> Result<(), String> {
    let stop_args = vec!["--terminate".to_owned(), name.to_owned()];
    let out = run_hidden_command(
        log_ring,
        "wsl",
        wsl,
        &stop_args,
        None,
        None,
        Duration::from_secs(15),
        None,
        None,
    )?;
    if !out.success() {
        return Err(format!(
            "ERR_COMMAND_FAILED: failed to terminate `{name}` after config access: {}",
            out.stderr.trim()
        ));
    }
    Ok(())
}

/// Reads `/etc/wsl.conf` from a WSL distro, terminating it afterwards if it was originally stopped.
pub fn load_guest_config(
    log_ring: &CommandLogRing,
    req: &GuestConfigRequest,
    was_stopped: bool,
    is_managed: bool,
) -> Result<ConfigSnapshot, String> {
    verify_guest_identity(req)?;
    let wsl = system32_path("wsl.exe").display().to_string();
    let args = vec![
        "-d".to_owned(),
        req.name.clone(),
        "-u".to_owned(),
        "root".to_owned(),
        "--".to_owned(),
        "sh".to_owned(),
        "-c".to_owned(),
        GUEST_READ_SCRIPT.to_owned(),
    ];
    let out = with_origin(CommandOrigin::UserOperation, || {
        run_hidden_command(
            log_ring,
            "wsl",
            &wsl,
            &args,
            None,
            None,
            Duration::from_secs(20),
            None,
            None,
        )
    })?;

    if was_stopped {
        terminate_guest_after_config(log_ring, &wsl, &req.name)?;
    }

    let read_only = is_managed && !req.unlock_managed.unwrap_or(false);
    let label = format!("{}:/etc/wsl.conf", req.name);
    match out.exit_code {
        0 => Ok(snapshot_from_bytes(
            "wslConf",
            &label,
            true,
            out.stdout.as_bytes(),
            read_only,
        )),
        42 => Ok(snapshot_from_bytes(
            "wslConf",
            &label,
            false,
            &[],
            read_only,
        )),
        43 => Err("ERR_SYMLINK_REJECTED: /etc/wsl.conf is a symbolic link".to_owned()),
        44 => Err("ERR_INVALID_ARGUMENT: /etc/wsl.conf is not a regular file".to_owned()),
        45 => Err("ERR_TOO_LARGE: /etc/wsl.conf exceeds 256 KiB".to_owned()),
        _ => Err(format!(
            "ERR_COMMAND_FAILED: failed to read /etc/wsl.conf (exit {}): {}",
            out.exit_code,
            out.stderr.trim()
        )),
    }
}

/// Saves `/etc/wsl.conf` safely with hash verification, user check, backup rotation, and atomic rename.
pub fn save_guest_config(
    data_dir: &Path,
    log_ring: &CommandLogRing,
    req: &GuestConfigRequest,
    source: &str,
    approvals: &ConfigApprovals,
    was_stopped: bool,
    is_managed: bool,
) -> Result<ConfigSnapshot, String> {
    if is_managed && !req.unlock_managed.unwrap_or(false) {
        return Err(
            "ERR_APPROVAL_REQUIRED: managed distro config is read-only until unlocked".to_owned(),
        );
    }
    verify_guest_identity(req)?;
    if source.len() > MAX_CONFIG_BYTES {
        return Err("ERR_TOO_LARGE: /etc/wsl.conf exceeds 256 KiB".to_owned());
    }
    let label = format!("{}:/etc/wsl.conf", req.name);
    let preview = snapshot_from_bytes("wslConf", &label, true, source.as_bytes(), false);
    if let Some(err) = preview.diagnostics.iter().find(|d| d.severity == "error") {
        return Err(format!(
            "ERR_INVALID_ARGUMENT: line {}, col {}: {}",
            err.line, err.column, err.message
        ));
    }
    if !preview.unknown_keys.is_empty() && !approvals.approve_unknown_keys.unwrap_or(false) {
        return Err(format!(
            "ERR_APPROVAL_REQUIRED: unknown keys require confirmation: {}",
            preview.unknown_keys.join(", ")
        ));
    }

    let wsl = system32_path("wsl.exe").display().to_string();

    // Verify user.default if set.
    if let Some(user_entry) = preview
        .values
        .iter()
        .find(|v| v.key.eq_ignore_ascii_case("user.default"))
    {
        let user = user_entry.value.trim();
        if !user.is_empty() && approvals.approve_unverified_user.as_deref() != Some(user) {
            let args = vec![
                "-d".to_owned(),
                req.name.clone(),
                "-u".to_owned(),
                "root".to_owned(),
                "--".to_owned(),
                "id".to_owned(),
                "-u".to_owned(),
                user.to_owned(),
            ];
            let check = run_hidden_command(
                log_ring,
                "wsl",
                &wsl,
                &args,
                None,
                None,
                Duration::from_secs(15),
                None,
                None,
            )?;
            if !check.success() {
                if was_stopped {
                    let _ = run_hidden_command(
                        log_ring,
                        "wsl",
                        &wsl,
                        &["--terminate".to_owned(), req.name.clone()],
                        None,
                        None,
                        Duration::from_secs(15),
                        None,
                        None,
                    );
                }
                return Err(format!(
                    "ERR_DEFAULT_USER_UNVERIFIED: user `{user}` could not be verified inside `{}`",
                    req.name
                ));
            }
        }
    }

    let backup_key = format!("guest_{}", req.name);
    let current = load_guest_config(log_ring, req, false, is_managed)?;
    if let Some(expected_fp) = req.expected_fingerprint.as_deref()
        && !expected_fp.is_empty()
        && current.fingerprint != expected_fp
    {
        if was_stopped {
            let _ = run_hidden_command(
                log_ring,
                "wsl",
                &wsl,
                &["--terminate".to_owned(), req.name.clone()],
                None,
                None,
                Duration::from_secs(15),
                None,
                None,
            );
        }
        return Err("ERR_CONFIG_CONFLICT: /etc/wsl.conf changed inside the distro".to_owned());
    }
    if current.exists {
        let _ = write_backup(data_dir, &backup_key, current.source.as_bytes())?;
    }

    let expected_hash = current.fingerprint.clone();
    let new_hash = sha256_hex(source.as_bytes());
    let write_script = format!(
        r#"set -eu
umask 022
if [ -L /etc/wsl.conf ]; then exit 43; fi
if [ -e /etc/wsl.conf ] && [ ! -f /etc/wsl.conf ]; then exit 44; fi
if [ -e /etc/wsl.conf ]; then
  cur=$(sha256sum /etc/wsl.conf | awk '{{print $1}}')
else
  cur="e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
fi
if [ "$cur" != "{expected_hash}" ]; then exit 46; fi
tmp=/etc/wsl.conf.wsldesktop.tmp
rm -f "$tmp"
(set -C; cat > "$tmp")
got=$(sha256sum "$tmp" | awk '{{print $1}}')
if [ "$got" != "{new_hash}" ]; then rm -f "$tmp"; exit 47; fi
mv -fT "$tmp" /etc/wsl.conf"#
    );
    let args = vec![
        "-d".to_owned(),
        req.name.clone(),
        "-u".to_owned(),
        "root".to_owned(),
        "--".to_owned(),
        "sh".to_owned(),
        "-c".to_owned(),
        write_script,
    ];
    let write_out = run_hidden_command(
        log_ring,
        "wsl",
        &wsl,
        &args,
        None,
        Some(source.as_bytes()),
        Duration::from_secs(20),
        None,
        None,
    )?;

    if was_stopped {
        terminate_guest_after_config(log_ring, &wsl, &req.name)?;
    }

    match write_out.exit_code {
        0 => Ok(snapshot_from_bytes(
            "wslConf",
            &label,
            true,
            source.as_bytes(),
            false,
        )),
        43 => Err("ERR_SYMLINK_REJECTED: /etc/wsl.conf is a symbolic link".to_owned()),
        46 => Err("ERR_CONFIG_CONFLICT: /etc/wsl.conf changed concurrently".to_owned()),
        47 => Err("ERR_IO: checksum mismatch writing /etc/wsl.conf".to_owned()),
        _ => Err(format!(
            "ERR_COMMAND_FAILED: failed to save /etc/wsl.conf (exit {}): {}",
            write_out.exit_code,
            write_out.stderr.trim()
        )),
    }
}
