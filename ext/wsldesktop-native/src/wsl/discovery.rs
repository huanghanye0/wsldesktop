//! WSL discovery and snapshot construction.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use semver::Version;

use crate::api::{WslDistro, WslSnapshot};
use crate::platform::virtual_disk::{VirtualDiskInfo, inspect_virtual_disk};
use crate::platform::{run_hidden_command, system32_path};
use crate::runtime::command::{CommandLogRing, CommandOrigin, with_origin};
use crate::runtime::settings::unix_now_ms;
use crate::wsl::migrations::list_migrations;
use crate::wsl::registry::{LxssRegistryEntry, read_lxss_registry};

use super::is_managed_distro;

/// Parsed row from `wsl.exe --list --verbose`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedWslRow {
    /// Distro name.
    pub name: String,
    /// State text (`Running`, `Stopped`, etc.).
    pub state: String,
    /// WSL architecture version (1 or 2).
    pub version: u32,
    /// Marked with leading `*`.
    pub is_default: bool,
}

/// Disk probe precomputed off the CLI-probe critical path.
#[derive(Default)]
struct DiskProbe {
    base_path: Option<String>,
    disk_path: Option<String>,
    base_exists: bool,
    disk_exists: bool,
    info: Option<VirtualDiskInfo>,
}

fn probe_registry_disk(entry: &LxssRegistryEntry) -> DiskProbe {
    let base_path = entry.base_path.clone();
    let disk_path = base_path.as_deref().map(|bp| {
        let vhd_name = entry.vhd_file_name.as_deref().unwrap_or("ext4.vhdx");
        Path::new(bp).join(vhd_name).display().to_string()
    });
    let base_exists = base_path
        .as_deref()
        .is_some_and(|bp| Path::new(bp).exists());
    let disk_exists = disk_path
        .as_deref()
        .is_some_and(|dp| Path::new(dp).exists());
    let info = if disk_exists {
        disk_path
            .as_deref()
            .and_then(|dp| inspect_virtual_disk(Path::new(dp)).ok())
    } else {
        None
    };
    DiskProbe {
        base_path,
        disk_path,
        base_exists,
        disk_exists,
        info,
    }
}

/// Parses `wsl.exe --list --verbose` output cleanly into structured rows.
pub fn parse_wsl_list(output: &str) -> Vec<ParsedWslRow> {
    let mut rows =
        Vec::with_capacity(output.as_bytes().iter().filter(|&&b| b == b'\n').count() + 1);
    let mut header_seen = false;
    for raw in output.lines() {
        let cleaned;
        let line = if raw.contains('\0') {
            cleaned = raw.replace('\0', "");
            cleaned.as_str()
        } else {
            raw
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !header_seen {
            header_seen = true;
            // Skip header row (localized or English "NAME STATE VERSION").
            let upper = trimmed.to_ascii_uppercase();
            if upper.contains("NAME") && upper.contains("VERSION") {
                continue;
            }
        }
        let (is_default, rest) = if let Some(after) = trimmed.strip_prefix('*') {
            (true, after.trim_start())
        } else {
            (false, trimmed)
        };
        let Some((name, state_raw, version)) = split_wsl_row(rest) else {
            continue;
        };
        rows.push(ParsedWslRow {
            name: name.to_owned(),
            state: normalize_wsl_state(state_raw).to_owned(),
            version,
            is_default,
        });
    }
    rows
}

/// Splits `<name...> <state> <version>` from the right without intermediate allocations.
fn split_wsl_row(rest: &str) -> Option<(&str, &str, u32)> {
    let bytes = rest.as_bytes();
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    let version_end = end;
    while end > 0 && !bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    let version = rest[end..version_end].parse::<u32>().ok()?;
    while end > 0 && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    let state_end = end;
    while end > 0 && !bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    let state = &rest[end..state_end];
    let name = rest[..end].trim_end();
    if state.is_empty() || name.is_empty() {
        return None;
    }
    Some((name, state, version))
}

fn normalize_wsl_state(raw: &str) -> &str {
    if raw.eq_ignore_ascii_case("running") {
        "Running"
    } else if raw.eq_ignore_ascii_case("stopped") {
        "Stopped"
    } else if raw.eq_ignore_ascii_case("installing") {
        "Installing"
    } else if raw.eq_ignore_ascii_case("uninstalling") {
        "Uninstalling"
    } else if raw.eq_ignore_ascii_case("converting") {
        "Converting"
    } else if raw.eq_ignore_ascii_case("exporting") {
        "Exporting"
    } else if raw.eq_ignore_ascii_case("compacting") {
        "Compacting"
    } else {
        raw
    }
}

/// Parses `wsl.exe --version` key/value lines (language-agnostic numeric extraction).
pub fn parse_wsl_version(
    output: &str,
) -> (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
) {
    let mut vals = Vec::new();
    for raw in output.lines() {
        let clean = raw.replace('\0', "");
        let trimmed = clean.trim();
        if let Some((_, rhs)) = trimmed.split_once(':') {
            let v = rhs.trim();
            if !v.is_empty() {
                vals.push(v.to_owned());
            }
        }
    }
    // Standard line order from Microsoft WSL:
    // 0: WSL version, 1: Kernel version, 2: WSLg version, 3: MSRDC, 4: Direct3D, 5: DXCore, 6: Windows version
    let wsl_ver = vals.first().cloned();
    let kernel_ver = vals.get(1).cloned();
    let wslg_ver = vals.get(2).cloned();
    let win_ver = vals
        .get(6)
        .cloned()
        .or_else(|| vals.last().cloned().filter(|_| vals.len() >= 4));
    (wsl_ver, kernel_ver, wslg_ver, win_ver)
}

/// Parses `wsl.exe --status` output for default version (`1` or `2`).
pub fn parse_wsl_status(output: &str) -> Option<u32> {
    for raw in output.lines() {
        let clean = raw.replace('\0', "");
        if let Some((_, rhs)) = clean.split_once(':') {
            let v = rhs.trim();
            if v == "1" || v == "2" {
                return v.parse().ok();
            }
        }
    }
    None
}

/// Parses a semantic version prefix (e.g. `"3.0.5.0"` -> `3.0.5`).
pub fn parse_loose_semver(ver: Option<&str>) -> Option<Version> {
    let s = ver?.trim();
    let parts: Vec<&str> = s.split('.').collect();
    if parts.len() >= 3 {
        let triple = format!("{}.{}.{}", parts[0], parts[1], parts[2]);
        Version::parse(&triple).ok()
    } else if parts.len() == 2 {
        let triple = format!("{}.{}.0", parts[0], parts[1]);
        Version::parse(&triple).ok()
    } else {
        None
    }
}

/// Executes a command closure or injectable runner for WSL discovery (`--list`, `--version`, `--status`).
pub fn discover_with_runner<F>(
    data_dir: &Path,
    keepalive_names: &[String],
    runner: F,
) -> WslSnapshot
where
    F: Fn(&[String]) -> Result<(i32, String, String), String> + Sync,
{
    let list_args = vec!["--list".to_owned(), "--verbose".to_owned()];
    let ver_args = vec!["--version".to_owned()];
    let status_args = vec!["--status".to_owned()];

    // Registry lookup is fast; VHDX metadata probes then overlap with the CLI probes.
    let reg_entries = read_lxss_registry();
    let (list_res, ver_res, status_res, migrations, disk_probes) = std::thread::scope(|s| {
        let h1 = s.spawn(|| runner(&list_args));
        let h2 = s.spawn(|| runner(&ver_args));
        let h3 = s.spawn(|| runner(&status_args));
        let h5 = s.spawn(|| list_migrations(data_dir));
        let probe_handles: Vec<_> = reg_entries
            .iter()
            .map(|entry| s.spawn(move || probe_registry_disk(entry)))
            .collect();
        let disk_probes: Vec<DiskProbe> = probe_handles
            .into_iter()
            .map(|h| h.join().unwrap_or_default())
            .collect();
        (
            h1.join()
                .unwrap_or_else(|_| Err("probe panicked".to_owned())),
            h2.join()
                .unwrap_or_else(|_| Err("probe panicked".to_owned())),
            h3.join()
                .unwrap_or_else(|_| Err("probe panicked".to_owned())),
            h5.join().unwrap_or_default(),
            disk_probes,
        )
    });

    let mut snap = WslSnapshot {
        status: "ready".to_owned(),
        updated_at: unix_now_ms(),
        migrations,
        ..Default::default()
    };

    let mut probe_warnings = Vec::new();
    match &ver_res {
        Ok((0, out, _)) => {
            let (wsl_v, kernel_v, wslg_v, win_v) = parse_wsl_version(out);
            snap.wsl_version = wsl_v;
            snap.kernel_version = kernel_v;
            snap.wslg_version = wslg_v;
            snap.windows_version = win_v;
        }
        Ok((code, _, err)) => {
            probe_warnings.push(format!("wsl --version exited {code}: {}", err.trim()))
        }
        Err(err) => probe_warnings.push(format!("wsl --version failed: {err}")),
    }
    match &status_res {
        Ok((0, out, _)) => {
            snap.default_version = parse_wsl_status(out);
        }
        Ok((code, _, err)) => {
            probe_warnings.push(format!("wsl --status exited {code}: {}", err.trim()))
        }
        Err(err) => probe_warnings.push(format!("wsl --status failed: {err}")),
    }

    let reg_by_name: HashMap<String, usize> = reg_entries
        .iter()
        .enumerate()
        .map(|(idx, e)| (e.name.to_ascii_lowercase(), idx))
        .collect();

    let mut parsed_rows = Vec::new();
    match list_res {
        Ok((0, out, _)) => {
            parsed_rows = parse_wsl_list(&out);
        }
        Ok((code, out, err)) => {
            let combined = format!("{out}\n{err}").to_ascii_lowercase();
            // WSL returns non-zero when no distributions are installed yet; still "ready" if --version succeeded.
            if combined.contains("no installed distributions")
                || combined.contains("has no installed distributions")
                || (snap.wsl_version.is_some() && code != 0 && reg_entries.is_empty())
            {
                snap.status = "ready".to_owned();
            } else if combined.contains("not recognized")
                || combined.contains("not installed")
                || combined.contains("enable-feature")
            {
                snap.status = "notInstalled".to_owned();
                snap.diagnostic = Some(format!("{out} {err}").trim().to_owned());
            } else if combined.contains("service") || combined.contains("rpc") {
                snap.status = "serviceUnavailable".to_owned();
                snap.diagnostic = Some(format!("{out} {err}").trim().to_owned());
            } else {
                snap.status = "error".to_owned();
                snap.diagnostic = Some(format!("exit {code}: {}", err.trim()));
            }
        }
        Err(err) => {
            if err.contains("failed to launch") || err.contains("ERR_UNSUPPORTED_PLATFORM") {
                snap.status = "notInstalled".to_owned();
            } else {
                snap.status = "serviceUnavailable".to_owned();
            }
            snap.diagnostic = Some(err);
        }
    }
    if !probe_warnings.is_empty() {
        let warning = probe_warnings.join("; ");
        snap.diagnostic = Some(match snap.diagnostic.take() {
            Some(existing) => format!("{existing}; {warning}"),
            None => warning,
        });
    }

    let mut distros = Vec::with_capacity(parsed_rows.len().max(reg_entries.len()));
    let mut seen_lower = std::collections::HashSet::new();

    for row in parsed_rows {
        let lower = row.name.to_ascii_lowercase();
        seen_lower.insert(lower.clone());
        let reg_idx = reg_by_name.get(&lower).copied();
        let reg = reg_idx.map(|idx| &reg_entries[idx]);
        let probe = reg_idx.map(|idx| &disk_probes[idx]);
        let mut d =
            build_distro_from_parts(row.name, row.state, row.version, row.is_default, reg, probe);
        d.keepalive_active = keepalive_names
            .iter()
            .any(|k| k.eq_ignore_ascii_case(&d.name));
        if d.is_default {
            snap.default_distro = Some(d.name.clone());
        }
        distros.push(d);
    }

    // Add registry-only entries (potential orphaned registrations).
    for (idx, reg) in reg_entries.iter().enumerate() {
        if reg.name.is_empty() || seen_lower.contains(&reg.name.to_ascii_lowercase()) {
            continue;
        }
        let mut d = build_distro_from_parts(
            reg.name.clone(),
            "Stopped".to_owned(),
            reg.version.unwrap_or(2),
            false,
            Some(reg),
            Some(&disk_probes[idx]),
        );
        d.keepalive_active = keepalive_names
            .iter()
            .any(|k| k.eq_ignore_ascii_case(&d.name));
        distros.push(d);
    }

    // Sort: default first, regular before managed/orphaned, then alphabetical by name.
    distros.sort_by(|a, b| {
        let rank = |d: &WslDistro| -> (u8, u8, String) {
            let group = if d.is_default {
                0
            } else if !d.is_managed && !d.is_orphaned {
                1
            } else if d.is_managed {
                2
            } else {
                3
            };
            (
                group,
                if d.state == "Running" { 0 } else { 1 },
                d.name.to_ascii_lowercase(),
            )
        };
        rank(a).cmp(&rank(b))
    });

    snap.distros = distros;
    snap
}

fn build_distro_from_parts(
    name: String,
    state: String,
    version: u32,
    is_default: bool,
    reg: Option<&LxssRegistryEntry>,
    probe: Option<&DiskProbe>,
) -> WslDistro {
    let base_path = probe.and_then(|p| p.base_path.clone());
    let disk_path = if version == 2 {
        probe.and_then(|p| p.disk_path.clone())
    } else {
        None
    };
    let mut d = WslDistro {
        is_managed: is_managed_distro(&name),
        name,
        state: state.clone(),
        version,
        is_default,
        registry_id: reg.map(|r| r.registry_id.clone()),
        base_path: base_path.clone(),
        disk_path: disk_path.clone(),
        default_uid: reg.and_then(|r| r.default_uid),
        flags: reg.and_then(|r| r.flags),
        flavor: reg.and_then(|r| r.flavor.clone()),
        os_version: reg.and_then(|r| r.os_version.clone()),
        ..Default::default()
    };

    if disk_path.is_some() {
        if let Some(p) = probe {
            if p.disk_exists {
                if let Some(info) = &p.info {
                    d.allocated_bytes = info.allocated_bytes;
                    d.logical_bytes = info.logical_bytes;
                    d.capacity_bytes = info.capacity_bytes;
                    d.is_sparse = info.is_sparse;
                    d.is_fixed = info.is_fixed;
                }
            } else if !matches!(state.as_str(), "Installing" | "Uninstalling") {
                d.is_orphaned = true;
            }
        }
    } else if let Some(bp) = &base_path {
        let base_exists = probe
            .map(|p| p.base_exists)
            .unwrap_or_else(|| Path::new(bp).exists());
        if !base_exists && !matches!(state.as_str(), "Installing" | "Uninstalling") {
            d.is_orphaned = true;
        }
    }

    d
}

/// Performs a live zero-wake WSL discovery using `wsl.exe` + Registry + VHDX headers.
pub fn discover(
    data_dir: &Path,
    log_ring: &CommandLogRing,
    keepalive_names: &[String],
) -> WslSnapshot {
    let wsl_exe = system32_path("wsl.exe").display().to_string();
    discover_with_runner(data_dir, keepalive_names, |args| {
        let out = with_origin(CommandOrigin::BackgroundProbe, || {
            run_hidden_command(
                log_ring,
                "wsl",
                &wsl_exe,
                args,
                None,
                None,
                Duration::from_secs(15),
                None,
                None,
            )
        })?;
        Ok((out.exit_code, out.stdout, out.stderr))
    })
}
