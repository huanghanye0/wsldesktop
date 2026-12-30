//! WSL lifecycle action validation and execution.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use semver::Version;

use crate::api::{MigrationRecord, TaskProgress, WslActionRequest, WslSnapshot};
use crate::platform::{
    ElevatedAction, free_disk_bytes, run_elevated, run_hidden_command, system32_path, unique_id,
};
use crate::runtime::command::{CommandLogRing, CommandOrigin, with_origin};
use crate::runtime::settings::unix_now_ms;
use crate::runtime::tasks::{CancellationToken, ResourceLock, TaskEngine};
use crate::wsl::catalog::validate_allowlisted_https_url;
use crate::wsl::migrations::{load_migration, resume_migration_from_journal, save_migration};
use crate::wsl::read_lxss_registry;
use crate::wsl::registry::write_lxss_metadata;
use crate::wsl::transfer::{download_with_verify, stream_gzip};

use super::{parse_loose_semver, validate_distro_name};

/// Validates and maps a [`WslActionRequest`] into task locks and non-interruptible flag.
pub fn prepare_wsl_action(
    req: &WslActionRequest,
) -> Result<(String, String, Vec<ResourceLock>, bool), String> {
    let kind = req.kind.as_str();
    match kind {
        "start" | "stop" | "restart" | "setDefault" | "unregister" => {
            let name = req
                .name
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "ERR_INVALID_ARGUMENT: distro name is required".to_owned())?;
            validate_distro_name(name)?;
            Ok((
                format!("wsl_{kind}"),
                name.to_owned(),
                vec![ResourceLock::WslDistroExclusive(name.to_owned())],
                false,
            ))
        }
        "shutdown" => Ok((
            "wsl_shutdown".to_owned(),
            "all".to_owned(),
            vec![ResourceLock::WslGlobalExclusive],
            false,
        )),
        "updateWsl" => Ok((
            "wsl_update".to_owned(),
            "wsl".to_owned(),
            vec![ResourceLock::WslGlobalExclusive, ResourceLock::Elevation],
            true,
        )),
        "enableFeatures" => Ok((
            "enable_features".to_owned(),
            "Windows Features".to_owned(),
            vec![ResourceLock::Elevation],
            true,
        )),
        "export" => {
            let name = req
                .name
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "ERR_INVALID_ARGUMENT: distro name is required".to_owned())?;
            let _loc = req
                .location
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| {
                    "ERR_INVALID_ARGUMENT: export destination path is required".to_owned()
                })?;
            if let Some(format) = req.format.as_deref().filter(|s| !s.trim().is_empty())
                && !matches!(
                    format.to_ascii_lowercase().as_str(),
                    "tar" | "targz" | "vhd"
                )
            {
                return Err(
                    "ERR_INVALID_ARGUMENT: export format must be tar, tarGz, or vhd".to_owned(),
                );
            }
            Ok((
                "wsl_export".to_owned(),
                name.to_owned(),
                vec![ResourceLock::WslDistroExclusive(name.to_owned())],
                false,
            ))
        }
        "import" => {
            let name = req
                .name
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "ERR_INVALID_ARGUMENT: distro name is required".to_owned())?;
            validate_distro_name(name)?;
            let src = req
                .source_path
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| {
                    "ERR_INVALID_ARGUMENT: source archive path is required".to_owned()
                })?;
            let lower = src.to_ascii_lowercase();
            if !(lower.ends_with(".wsl")
                || lower.ends_with(".tar")
                || lower.ends_with(".tar.gz")
                || lower.ends_with(".vhdx"))
            {
                return Err(
                    "ERR_INVALID_ARGUMENT: source must be .wsl, .tar, .tar.gz, or .vhdx".to_owned(),
                );
            }
            if req.in_place.unwrap_or(false) && !lower.ends_with(".vhdx") {
                return Err(
                    "ERR_INVALID_ARGUMENT: in-place registration only supports .vhdx".to_owned(),
                );
            }
            Ok((
                "wsl_import".to_owned(),
                name.to_owned(),
                vec![ResourceLock::WslDistroExclusive(name.to_owned())],
                true,
            ))
        }
        "installOnline" => {
            let name = req
                .name
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "ERR_INVALID_ARGUMENT: distro name is required".to_owned())?;
            validate_distro_name(name)?;
            if let Some(url) = req.url.as_deref() {
                validate_allowlisted_https_url(url)?;
            }
            Ok((
                "wsl_install".to_owned(),
                name.to_owned(),
                vec![ResourceLock::WslDistroExclusive(name.to_owned())],
                false,
            ))
        }
        "clone" => {
            let src = req
                .name
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "ERR_INVALID_ARGUMENT: source distro name is required".to_owned())?;
            let dst = req
                .target_name
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    "ERR_INVALID_ARGUMENT: clone destination name is required".to_owned()
                })?;
            validate_distro_name(dst)?;
            Ok((
                "wsl_clone".to_owned(),
                format!("{src} -> {dst}"),
                vec![
                    ResourceLock::WslDistroExclusive(src.to_owned()),
                    ResourceLock::WslDistroExclusive(dst.to_owned()),
                ],
                false,
            ))
        }
        "move" => {
            let name = req
                .name
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "ERR_INVALID_ARGUMENT: distro name is required".to_owned())?;
            let _loc = req
                .location
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| "ERR_INVALID_ARGUMENT: target directory is required".to_owned())?;
            Ok((
                "wsl_migration".to_owned(),
                name.to_owned(),
                vec![ResourceLock::WslDistroExclusive(name.to_owned())],
                true,
            ))
        }
        "resumeMigration" | "rollbackMigration" | "cleanupMigration" => {
            let id = req
                .name
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "ERR_INVALID_ARGUMENT: migration id is required".to_owned())?;
            Ok((
                "wsl_migration".to_owned(),
                id.to_owned(),
                vec![ResourceLock::WslGlobalExclusive],
                true,
            ))
        }
        "compact" => {
            let name = req
                .name
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "ERR_INVALID_ARGUMENT: distro name is required".to_owned())?;
            Ok((
                "wsl_compact".to_owned(),
                name.to_owned(),
                vec![ResourceLock::WslDistroExclusive(name.to_owned())],
                true,
            ))
        }
        "setSparse" => {
            let name = req
                .name
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "ERR_INVALID_ARGUMENT: distro name is required".to_owned())?;
            Ok((
                "wsl_sparse".to_owned(),
                name.to_owned(),
                vec![ResourceLock::WslDistroExclusive(name.to_owned())],
                false,
            ))
        }
        _ => Err(format!("ERR_INVALID_ARGUMENT: unknown WSL action `{kind}`")),
    }
}

/// Estimates the disk space required to move/migrate a distribution.
pub fn estimate_move_space(
    wsl_snap: &WslSnapshot,
    name: &str,
    target_dir: &str,
    staging_dir: Option<&str>,
) -> Result<crate::api::MoveSpacePlan, String> {
    let target = PathBuf::from(target_dir.trim());
    if target_dir.trim().is_empty() || !target.is_absolute() {
        return Err("ERR_INVALID_ARGUMENT: target directory must be an absolute path".to_owned());
    }
    let distro = wsl_snap
        .distros
        .iter()
        .find(|d| d.name.eq_ignore_ascii_case(name))
        .ok_or_else(|| format!("ERR_NOT_FOUND: distro `{name}` not found"))?;
    let wsl_ver = parse_loose_semver(wsl_snap.wsl_version.as_deref());
    let native = wsl_ver
        .as_ref()
        .is_some_and(|v| *v >= Version::new(2, 7, 12))
        && distro.version == 2
        && distro.state == "Stopped";
    let target_free = free_disk_bytes(&target);
    if native {
        return Ok(crate::api::MoveSpacePlan {
            strategy: "native".to_owned(),
            target_needed_bytes: 0,
            staging_needed_bytes: 0,
            free_bytes: target_free,
            sufficient: true,
        });
    }
    let estimate = distro.allocated_bytes.or(distro.logical_bytes).unwrap_or(0);
    let one_copy = estimate.saturating_add(estimate / 10);
    let staging = staging_dir
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let (target_needed_bytes, staging_needed_bytes, sufficient) = match staging {
        Some(staging_path) => {
            let staging_free = free_disk_bytes(&staging_path);
            let ok = target_free.is_none_or(|free| free >= one_copy)
                && staging_free.is_none_or(|free| free >= one_copy);
            (one_copy, one_copy, ok)
        }
        None => {
            let double_copy = estimate.saturating_mul(2).saturating_add(estimate / 5);
            let ok = target_free.is_none_or(|free| free >= double_copy);
            (double_copy, 0, ok)
        }
    };
    Ok(crate::api::MoveSpacePlan {
        strategy: "exportImport".to_owned(),
        target_needed_bytes,
        staging_needed_bytes,
        free_bytes: target_free,
        sufficient,
    })
}

/// Executes a validated WSL action on a background worker thread.
#[allow(clippy::too_many_arguments)]
pub fn execute_wsl_action(
    task_id: u64,
    token: &CancellationToken,
    data_dir: &Path,
    log_ring: &CommandLogRing,
    tasks: &TaskEngine,
    wsl_snap: &WslSnapshot,
    req: &WslActionRequest,
) -> Result<String, String> {
    let wsl_exe = system32_path("wsl.exe").display().to_string();
    let run = |args: &[String], timeout: Duration| {
        with_origin(CommandOrigin::UserOperation, || {
            run_hidden_command(
                log_ring,
                "wsl",
                &wsl_exe,
                args,
                None,
                None,
                timeout,
                Some(token.flag()),
                Some(task_id),
            )
        })
    };
    let run_program = |program: &str, args: &[String], timeout: Duration| {
        with_origin(CommandOrigin::UserOperation, || {
            run_hidden_command(
                log_ring,
                "wsl",
                program,
                args,
                None,
                None,
                timeout,
                Some(token.flag()),
                Some(task_id),
            )
        })
    };

    let wsl_ver = parse_loose_semver(wsl_snap.wsl_version.as_deref());

    match req.kind.as_str() {
        "start" => {
            let name = req.name.as_deref().unwrap_or("");
            let args = vec![
                "--distribution".to_owned(),
                name.to_owned(),
                "--exec".to_owned(),
                "/bin/true".to_owned(),
            ];
            let out = run(&args, Duration::from_secs(60))?;
            if out.cancelled {
                return Err("ERR_CANCELLED: cancelled".to_owned());
            }
            if !out.success() {
                return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
            }
            Ok(format!("Started {name}"))
        }
        "stop" => {
            let name = req.name.as_deref().unwrap_or("");
            let out = run(
                &["--terminate".to_owned(), name.to_owned()],
                Duration::from_secs(30),
            )?;
            if !out.success() {
                return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
            }
            Ok(format!("Stopped {name}"))
        }
        "restart" => {
            let name = req.name.as_deref().unwrap_or("");
            let term = run(
                &["--terminate".to_owned(), name.to_owned()],
                Duration::from_secs(30),
            )?;
            if !term.success() {
                return Err(format!("ERR_COMMAND_FAILED: {}", term.stderr.trim()));
            }
            let args = vec![
                "--distribution".to_owned(),
                name.to_owned(),
                "--exec".to_owned(),
                "/bin/true".to_owned(),
            ];
            let out = run(&args, Duration::from_secs(60))?;
            if !out.success() {
                return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
            }
            Ok(format!("Restarted {name}"))
        }
        "shutdown" => {
            let out = run(&["--shutdown".to_owned()], Duration::from_secs(60))?;
            if !out.success() {
                return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
            }
            Ok("WSL shut down".to_owned())
        }
        "setDefault" => {
            let name = req.name.as_deref().unwrap_or("");
            let out = run(
                &["--set-default".to_owned(), name.to_owned()],
                Duration::from_secs(30),
            )?;
            if !out.success() {
                return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
            }
            Ok(format!("Default set to {name}"))
        }
        "unregister" => {
            let name = req.name.as_deref().unwrap_or("");
            let out = run(
                &["--unregister".to_owned(), name.to_owned()],
                Duration::from_secs(120),
            )?;
            if !out.success() {
                return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
            }
            Ok(format!("Unregistered {name}"))
        }
        "enableFeatures" => {
            let out = run_elevated(
                data_dir,
                log_ring,
                ElevatedAction::EnableWslFeatures,
                Some(task_id),
            )?;
            if out.exit_code == 3010 {
                return Ok("Features enabled (reboot required)".to_owned());
            }
            if !out.success() {
                return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
            }
            Ok("Windows features enabled".to_owned())
        }
        "updateWsl" => {
            let out = run_elevated(data_dir, log_ring, ElevatedAction::UpdateWsl, Some(task_id))?;
            if !out.success() {
                return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
            }
            Ok("WSL updated".to_owned())
        }
        "export" => {
            let name = req.name.as_deref().unwrap_or("");
            let dest = PathBuf::from(req.location.as_deref().unwrap_or(""));
            let format = req.format.as_deref().unwrap_or("tar");
            // Refuse overwriting a registered distro's base/disk path.
            for d in &wsl_snap.distros {
                if let Some(dp) = &d.disk_path
                    && Path::new(dp) == dest.as_path()
                {
                    return Err(
                        "ERR_INVALID_ARGUMENT: cannot overwrite an active distro disk".to_owned(),
                    );
                }
            }
            let raw_part = dest.with_file_name(format!(
                ".{}.part",
                dest.file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("export")
            ));
            let mut args = vec![
                "--export".to_owned(),
                name.to_owned(),
                raw_part.display().to_string(),
            ];
            if format.eq_ignore_ascii_case("vhd") {
                args.push("--vhd".to_owned());
            }

            let expected_bytes = wsl_snap
                .distros
                .iter()
                .find(|d| d.name.eq_ignore_ascii_case(name))
                .and_then(|d| d.allocated_bytes.or(d.logical_bytes))
                .unwrap_or(0);
            let stop_poll = AtomicBool::new(false);
            let raw_part_ref = raw_part.clone();
            let out = std::thread::scope(|scope| {
                let stop_ref = &stop_poll;
                let poller = scope.spawn(move || {
                    while !stop_ref.load(Ordering::Relaxed) {
                        if let Ok(meta) = fs::metadata(&raw_part_ref) {
                            tasks.update_progress(
                                task_id,
                                TaskProgress {
                                    kind: "bytes".to_owned(),
                                    completed: None,
                                    total: None,
                                    transferred_bytes: Some(meta.len()),
                                    total_bytes: (expected_bytes > 0).then_some(expected_bytes),
                                    layers: Vec::new(),
                                },
                            );
                        }
                        std::thread::sleep(Duration::from_millis(250));
                    }
                });
                let res = run(&args, Duration::from_secs(3600));
                stop_ref.store(true, Ordering::Relaxed);
                let _ = poller.join();
                res
            })?;
            if out.cancelled || token.is_cancelled() {
                let _ = fs::remove_file(&raw_part);
                return Err("ERR_CANCELLED: export cancelled".to_owned());
            }
            if !out.success() {
                let _ = fs::remove_file(&raw_part);
                return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
            }

            if format.eq_ignore_ascii_case("tarGz") {
                let gz_part = dest.with_file_name(format!(
                    ".{}.gz.part",
                    dest.file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("export")
                ));
                stream_gzip(&raw_part, &gz_part, token, task_id, tasks)?;
                let _ = fs::remove_file(&raw_part);
                fs::rename(&gz_part, &dest)
                    .map_err(|e| format!("ERR_IO: failed to finalize export: {e}"))?;
            } else {
                fs::rename(&raw_part, &dest)
                    .map_err(|e| format!("ERR_IO: failed to finalize export: {e}"))?;
            }
            let size = fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
            Ok(format!("Exported {name} ({size} bytes)"))
        }
        "import" => {
            let name = req.name.as_deref().unwrap_or("");
            let src = PathBuf::from(req.source_path.as_deref().unwrap_or(""));
            if !src.exists() {
                return Err("ERR_NOT_FOUND: source file does not exist".to_owned());
            }
            let loc = PathBuf::from(req.location.as_deref().unwrap_or(""));
            let in_place = req.in_place.unwrap_or(false);
            let version = req.version.unwrap_or(2);
            let src_size = fs::metadata(&src).map(|m| m.len()).unwrap_or(0);
            let lower = src.display().to_string().to_ascii_lowercase();

            if !in_place {
                if let Some(free) = free_disk_bytes(&loc) {
                    let needed = if lower.ends_with(".vhdx") {
                        src_size
                            .saturating_add(src_size / 10)
                            .saturating_add(1024 * 1024 * 1024)
                    } else {
                        src_size.max(1024 * 1024 * 1024)
                    };
                    if free < needed {
                        return Err(format!(
                            "ERR_DISK_SPACE: need at least {needed} bytes free, only {free} bytes available"
                        ));
                    }
                }
                fs::create_dir_all(&loc)
                    .map_err(|e| format!("ERR_IO: failed to create install directory: {e}"))?;
            }

            let args = if in_place {
                vec![
                    "--import-in-place".to_owned(),
                    name.to_owned(),
                    src.display().to_string(),
                ]
            } else if lower.ends_with(".wsl") {
                let mut a = vec![
                    "--install".to_owned(),
                    "--from-file".to_owned(),
                    src.display().to_string(),
                    "--name".to_owned(),
                    name.to_owned(),
                    "--location".to_owned(),
                    loc.display().to_string(),
                    "--version".to_owned(),
                    version.to_string(),
                    "--no-launch".to_owned(),
                ];
                if let Some(gib) = req.vhd_size_gib.filter(|g| *g > 0) {
                    a.push("--vhd-size".to_owned());
                    a.push(format!("{gib}GB"));
                }
                a
            } else {
                let mut a = vec![
                    "--import".to_owned(),
                    name.to_owned(),
                    loc.display().to_string(),
                    src.display().to_string(),
                    "--version".to_owned(),
                    version.to_string(),
                ];
                if lower.ends_with(".vhdx") {
                    a.push("--vhd".to_owned());
                }
                a
            };
            let out = run(&args, Duration::from_secs(3600))?;
            if !out.success() {
                return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
            }
            Ok(format!("Imported {name}"))
        }
        "installOnline" => {
            let name = req.name.as_deref().unwrap_or("");
            let url = req
                .url
                .as_deref()
                .ok_or_else(|| "ERR_INVALID_ARGUMENT: missing catalog URL".to_owned())?;
            validate_allowlisted_https_url(url)?;
            let dl_dir = data_dir.join("downloads");
            fs::create_dir_all(&dl_dir).map_err(|e| format!("ERR_IO: {e}"))?;
            let ext = if req.package_kind.as_deref() == Some("legacy") {
                "appx"
            } else {
                "wsl"
            };
            let tmp_file = dl_dir.join(format!("{}-{}.{ext}", name, unique_id()));
            download_with_verify(url, req.sha256.as_deref(), &tmp_file, token, task_id, tasks)?;
            tasks.set_non_interruptible(task_id, true);

            if req.package_kind.as_deref() == Some("legacy") {
                let family = req
                    .package_family_name
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        "ERR_INVALID_ARGUMENT: packageFamilyName is required for legacy installation"
                            .to_owned()
                    })?;
                if family.len() > 255
                    || !family
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
                {
                    return Err("ERR_INVALID_ARGUMENT: invalid packageFamilyName".to_owned());
                }
                let list_names = |out: &crate::platform::CommandOutput| -> Vec<String> {
                    out.stdout
                        .lines()
                        .map(|line| {
                            line.trim_matches(|c: char| c == '\0' || c.is_whitespace())
                                .to_owned()
                        })
                        .filter(|line| !line.is_empty())
                        .collect()
                };
                let before = run(
                    &["--list".to_owned(), "--quiet".to_owned()],
                    Duration::from_secs(30),
                )?;
                if !before.success() {
                    return Err(format!("ERR_COMMAND_FAILED: {}", before.stderr.trim()));
                }
                let before_names = list_names(&before);
                let out = run_elevated(
                    data_dir,
                    log_ring,
                    ElevatedAction::AddAppxPackage(tmp_file.clone()),
                    Some(task_id),
                )?;
                let _ = fs::remove_file(&tmp_file);
                if !out.success() {
                    return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
                }
                let local = std::env::var_os("LOCALAPPDATA")
                    .ok_or_else(|| "ERR_NOT_FOUND: LOCALAPPDATA is not set".to_owned())?;
                let family_dir = PathBuf::from(local)
                    .join("Microsoft\\WindowsApps")
                    .join(family);
                let mut aliases: Vec<PathBuf> = fs::read_dir(&family_dir)
                    .map_err(|e| {
                        format!(
                            "ERR_NOT_FOUND: legacy package alias directory {} is unavailable: {e}",
                            family_dir.display()
                        )
                    })?
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| {
                        path.extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
                    })
                    .collect();
                if aliases.len() != 1 {
                    return Err(format!(
                        "ERR_NOT_FOUND: expected one legacy alias executable for {family}, found {}",
                        aliases.len()
                    ));
                }
                let alias = aliases.remove(0);
                let alias_out = run_program(
                    &alias.display().to_string(),
                    &["install".to_owned(), "--root".to_owned()],
                    Duration::from_secs(3600),
                )?;
                if !alias_out.success() {
                    return Err(format!(
                        "ERR_COMMAND_FAILED: legacy installer failed: {}",
                        alias_out.stderr.trim()
                    ));
                }
                let after = run(
                    &["--list".to_owned(), "--quiet".to_owned()],
                    Duration::from_secs(30),
                )?;
                if !after.success() {
                    return Err(format!("ERR_COMMAND_FAILED: {}", after.stderr.trim()));
                }
                let installed = list_names(&after)
                    .into_iter()
                    .find(|candidate| {
                        !before_names
                            .iter()
                            .any(|prev| prev.eq_ignore_ascii_case(candidate))
                    })
                    .ok_or_else(|| {
                        "ERR_COMMAND_FAILED: legacy installation did not register a distribution"
                            .to_owned()
                    })?;
                let desired_loc = req
                    .location
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(PathBuf::from);
                if installed.eq_ignore_ascii_case(name) && desired_loc.is_none() {
                    return Ok(format!("Installed {installed}"));
                }
                let target_loc = desired_loc.unwrap_or_else(|| data_dir.join("distros").join(name));
                fs::create_dir_all(&target_loc).map_err(|e| format!("ERR_IO: {e}"))?;
                let tmp_tar = dl_dir.join(format!("install-{name}-{}.tar", unique_id()));
                let installed_entry = read_lxss_registry()
                    .into_iter()
                    .find(|entry| entry.name.eq_ignore_ascii_case(&installed));
                let exp = run(
                    &[
                        "--export".to_owned(),
                        installed.clone(),
                        tmp_tar.display().to_string(),
                    ],
                    Duration::from_secs(3600),
                )?;
                if !exp.success() {
                    let _ = fs::remove_file(&tmp_tar);
                    return Err(format!("ERR_COMMAND_FAILED: {}", exp.stderr.trim()));
                }
                let version = req.version.unwrap_or(2);
                let mut journal = MigrationRecord {
                    id: unique_id(),
                    source_name: installed.clone(),
                    target_name: name.to_owned(),
                    target_location: target_loc.display().to_string(),
                    source_location: installed_entry
                        .as_ref()
                        .and_then(|entry| entry.base_path.clone()),
                    staging_archive: Some(tmp_tar.display().to_string()),
                    registry_id: installed_entry
                        .as_ref()
                        .map(|entry| entry.registry_id.clone()),
                    default_uid: installed_entry.as_ref().and_then(|entry| entry.default_uid),
                    flags: installed_entry.as_ref().and_then(|entry| entry.flags),
                    version: Some(version),
                    phase: "Unregistering".to_owned(),
                    error: None,
                    created_at: unix_now_ms(),
                    updated_at: unix_now_ms(),
                };
                save_migration(data_dir, &journal)?;
                let unreg = run(
                    &["--unregister".to_owned(), installed.clone()],
                    Duration::from_secs(120),
                )?;
                if !unreg.success() {
                    journal.phase = "NeedsManualIntervention".to_owned();
                    journal.error = Some(unreg.stderr.trim().to_owned());
                    journal.updated_at = unix_now_ms();
                    let _ = save_migration(data_dir, &journal);
                    return Err(format!(
                        "ERR_COMMAND_FAILED: {}; archive kept at {}",
                        unreg.stderr.trim(),
                        tmp_tar.display()
                    ));
                }
                journal.phase = "Importing".to_owned();
                journal.updated_at = unix_now_ms();
                save_migration(data_dir, &journal)?;
                let imp = run(
                    &[
                        "--import".to_owned(),
                        name.to_owned(),
                        target_loc.display().to_string(),
                        tmp_tar.display().to_string(),
                        "--version".to_owned(),
                        version.to_string(),
                    ],
                    Duration::from_secs(3600),
                )?;
                if !imp.success() {
                    journal.phase = "NeedsManualIntervention".to_owned();
                    journal.error = Some(imp.stderr.trim().to_owned());
                    journal.updated_at = unix_now_ms();
                    let _ = save_migration(data_dir, &journal);
                    return Err(format!(
                        "ERR_COMMAND_FAILED: {}; recovery archive kept at {}",
                        imp.stderr.trim(),
                        tmp_tar.display()
                    ));
                }
                write_lxss_metadata(name, journal.default_uid, journal.flags)?;
                journal.phase = "Completed".to_owned();
                journal.error = None;
                journal.updated_at = unix_now_ms();
                save_migration(data_dir, &journal)?;
                let _ = fs::remove_file(&tmp_tar);
                return Ok(format!("Installed {name}"));
            }

            let loc = req
                .location
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| data_dir.join("distros").join(name));
            fs::create_dir_all(&loc).map_err(|e| format!("ERR_IO: {e}"))?;
            let mut args = vec![
                "--install".to_owned(),
                "--from-file".to_owned(),
                tmp_file.display().to_string(),
                "--name".to_owned(),
                name.to_owned(),
                "--location".to_owned(),
                loc.display().to_string(),
                "--version".to_owned(),
                req.version.unwrap_or(2).to_string(),
                "--no-launch".to_owned(),
            ];
            if let Some(gib) = req.vhd_size_gib.filter(|g| *g > 0) {
                args.push("--vhd-size".to_owned());
                args.push(format!("{gib}GB"));
            }
            let out = run(&args, Duration::from_secs(3600))?;
            let _ = fs::remove_file(&tmp_file);
            if !out.success() {
                return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
            }
            Ok(format!("Installed {name}"))
        }
        "clone" => {
            let src_name = req.name.as_deref().unwrap_or("");
            let dst_name = req.target_name.as_deref().unwrap_or("");
            let target_dir = PathBuf::from(req.location.as_deref().unwrap_or(""));
            fs::create_dir_all(&target_dir).map_err(|e| format!("ERR_IO: {e}"))?;
            let mut entries = fs::read_dir(&target_dir)
                .map_err(|e| format!("ERR_IO: failed to inspect target directory: {e}"))?;
            if entries.next().is_some() {
                return Err("ERR_INVALID_ARGUMENT: target directory must be empty".to_owned());
            }
            let src_meta = wsl_snap
                .distros
                .iter()
                .find(|d| d.name.eq_ignore_ascii_case(src_name));
            let tmp_tar = data_dir
                .join("downloads")
                .join(format!("clone-{}.tar", unique_id()));
            if let Some(p) = tmp_tar.parent() {
                let _ = fs::create_dir_all(p);
            }
            let exp = run(
                &[
                    "--export".to_owned(),
                    src_name.to_owned(),
                    tmp_tar.display().to_string(),
                ],
                Duration::from_secs(3600),
            )?;
            if exp.cancelled || token.is_cancelled() {
                let _ = fs::remove_file(&tmp_tar);
                return Err("ERR_CANCELLED: clone cancelled".to_owned());
            }
            if !exp.success() {
                let _ = fs::remove_file(&tmp_tar);
                return Err(format!("ERR_COMMAND_FAILED: {}", exp.stderr.trim()));
            }
            tasks.set_non_interruptible(task_id, true);
            let imp = run(
                &[
                    "--import".to_owned(),
                    dst_name.to_owned(),
                    target_dir.display().to_string(),
                    tmp_tar.display().to_string(),
                    "--version".to_owned(),
                    src_meta.map(|m| m.version).unwrap_or(2).to_string(),
                ],
                Duration::from_secs(3600),
            )?;
            let _ = fs::remove_file(&tmp_tar);
            if !imp.success() {
                return Err(format!("ERR_COMMAND_FAILED: {}", imp.stderr.trim()));
            }
            if let Some(m) = src_meta {
                write_lxss_metadata(dst_name, m.default_uid, m.flags)?;
            }
            Ok(format!("Cloned {src_name} to {dst_name}"))
        }
        "move" => {
            let name = req.name.as_deref().unwrap_or("");
            let target_dir = req.location.as_deref().unwrap_or("");
            let distro = wsl_snap
                .distros
                .iter()
                .find(|d| d.name.eq_ignore_ascii_case(name))
                .ok_or_else(|| format!("ERR_NOT_FOUND: distro `{name}` not found"))?;
            let supports_native = wsl_ver
                .as_ref()
                .is_some_and(|v| *v >= Version::new(2, 7, 12))
                && distro.version == 2
                && distro.state == "Stopped";
            let plan = estimate_move_space(wsl_snap, name, target_dir, req.staging_dir.as_deref())?;
            if !plan.sufficient {
                let free = plan.free_bytes.unwrap_or(0);
                return Err(format!(
                    "ERR_DISK_SPACE: move needs up to {} bytes free in the target, only {free} bytes available",
                    plan.target_needed_bytes
                ));
            }
            if supports_native {
                let out = run(
                    &[
                        "--manage".to_owned(),
                        name.to_owned(),
                        "--move".to_owned(),
                        target_dir.to_owned(),
                    ],
                    Duration::from_secs(3600),
                )?;
                if !out.success() {
                    return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
                }
                return Ok(format!("Moved {name} to {target_dir}"));
            }

            // Export/import transactional migration with recovery journal.
            let staging_root = req
                .staging_dir
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(target_dir));
            fs::create_dir_all(&staging_root).map_err(|e| {
                format!(
                    "ERR_IO: failed to create staging directory {}: {e}",
                    staging_root.display()
                )
            })?;
            let id = unique_id();
            let archive = staging_root.join(format!("migration-{name}-{id}.tar"));
            let mut journal = MigrationRecord {
                id,
                source_name: name.to_owned(),
                target_name: name.to_owned(),
                target_location: target_dir.to_owned(),
                source_location: distro.base_path.clone(),
                staging_archive: Some(archive.display().to_string()),
                registry_id: distro.registry_id.clone(),
                default_uid: distro.default_uid,
                flags: distro.flags,
                version: Some(distro.version),
                phase: "Exporting".to_owned(),
                error: None,
                created_at: unix_now_ms(),
                updated_at: unix_now_ms(),
            };
            save_migration(data_dir, &journal)?;
            let exp = run(
                &[
                    "--export".to_owned(),
                    name.to_owned(),
                    archive.display().to_string(),
                ],
                Duration::from_secs(3600),
            )?;
            if !exp.success() {
                journal.error = Some(exp.stderr.trim().to_owned());
                journal.updated_at = unix_now_ms();
                save_migration(data_dir, &journal)?;
                return Err(format!(
                    "ERR_COMMAND_FAILED: export step failed: {}",
                    exp.stderr.trim()
                ));
            }
            resume_migration_from_journal(data_dir, &mut journal, distro.version, &run)
        }
        "resumeMigration" => {
            let id = req.name.as_deref().unwrap_or("");
            let mut journal = load_migration(data_dir, id)?;
            let version = journal.version.unwrap_or(2);
            resume_migration_from_journal(data_dir, &mut journal, version, &run)
        }
        "rollbackMigration" => {
            let id = req.name.as_deref().unwrap_or("");
            let mut journal = load_migration(data_dir, id)?;
            let archive = journal
                .staging_archive
                .as_deref()
                .ok_or_else(|| "ERR_NOT_FOUND: staging archive missing from journal".to_owned())?;
            if !Path::new(archive).exists() {
                return Err("ERR_NOT_FOUND: staging archive no longer exists".to_owned());
            }
            let orig_dir = wsl_snap
                .distros
                .iter()
                .find(|d| d.name.eq_ignore_ascii_case(&journal.source_name))
                .and_then(|d| d.base_path.clone())
                .or_else(|| {
                    read_lxss_registry()
                        .into_iter()
                        .find(|entry| entry.name.eq_ignore_ascii_case(&journal.source_name))
                        .and_then(|entry| entry.base_path)
                })
                .or_else(|| journal.source_location.clone())
                .ok_or_else(|| {
                    "ERR_NOT_FOUND: original distribution location is unknown".to_owned()
                })?;
            let version = journal.version.unwrap_or(2);
            let imp = run(
                &[
                    "--import".to_owned(),
                    journal.source_name.clone(),
                    orig_dir,
                    archive.to_owned(),
                    "--version".to_owned(),
                    version.to_string(),
                ],
                Duration::from_secs(3600),
            )?;
            if !imp.success() {
                journal.phase = "NeedsManualIntervention".to_owned();
                journal.error = Some(imp.stderr.trim().to_owned());
                journal.updated_at = unix_now_ms();
                save_migration(data_dir, &journal)?;
                return Err(format!(
                    "ERR_COMMAND_FAILED: rollback import failed: {}",
                    imp.stderr.trim()
                ));
            }
            write_lxss_metadata(&journal.source_name, journal.default_uid, journal.flags)?;
            journal.phase = "Completed".to_owned();
            journal.error = None;
            journal.updated_at = unix_now_ms();
            save_migration(data_dir, &journal)?;
            Ok(format!("Rolled back migration {id}"))
        }
        "cleanupMigration" => {
            let id = req.name.as_deref().unwrap_or("");
            let mut journal = load_migration(data_dir, id)?;
            if let Some(archive) = journal.staging_archive.as_deref()
                && let Err(err) = fs::remove_file(archive)
                && err.kind() != std::io::ErrorKind::NotFound
            {
                return Err(format!(
                    "ERR_IO: failed to remove staging archive {archive}: {err}"
                ));
            }
            journal.phase = "Completed".to_owned();
            journal.error = None;
            journal.updated_at = unix_now_ms();
            save_migration(data_dir, &journal)?;
            Ok(format!("Cleaned up migration {id}"))
        }
        "compact" => {
            let name = req.name.as_deref().unwrap_or("");
            let distro = wsl_snap
                .distros
                .iter()
                .find(|d| d.name.eq_ignore_ascii_case(name))
                .ok_or_else(|| format!("ERR_NOT_FOUND: distro `{name}` not found"))?;
            let before = distro
                .disk_path
                .as_deref()
                .and_then(|p| crate::platform::virtual_disk::host_file_allocation(Path::new(p)).0)
                .or(distro.allocated_bytes)
                .unwrap_or(0);
            let supports_native = wsl_ver
                .as_ref()
                .is_some_and(|v| *v >= Version::new(2, 9, 8));
            if supports_native {
                let out = run(
                    &[
                        "--manage".to_owned(),
                        name.to_owned(),
                        "--compact".to_owned(),
                    ],
                    Duration::from_secs(3600),
                )?;
                if !out.success() {
                    return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
                }
            } else {
                let disk = distro
                    .disk_path
                    .as_deref()
                    .ok_or_else(|| "ERR_NOT_FOUND: virtual disk path unknown".to_owned())?;
                let was_sparse = distro.is_sparse;
                if was_sparse {
                    let mut disable_args = vec![
                        "--manage".to_owned(),
                        name.to_owned(),
                        "--set-sparse".to_owned(),
                        "false".to_owned(),
                    ];
                    if wsl_ver
                        .as_ref()
                        .is_some_and(|v| *v >= Version::new(2, 5, 6) && *v < Version::new(3, 0, 2))
                    {
                        disable_args.push("--allow-unsafe".to_owned());
                    }
                    let dis = run(&disable_args, Duration::from_secs(60))?;
                    if !dis.success() {
                        return Err(format!(
                            "ERR_COMMAND_FAILED: failed to disable sparse mode before compaction: {}",
                            dis.stderr.trim()
                        ));
                    }
                }
                let opt = run_elevated(
                    data_dir,
                    log_ring,
                    ElevatedAction::OptimizeVhdx(PathBuf::from(disk)),
                    Some(task_id),
                )?;
                if was_sparse {
                    let mut restore_args = vec![
                        "--manage".to_owned(),
                        name.to_owned(),
                        "--set-sparse".to_owned(),
                        "true".to_owned(),
                    ];
                    if wsl_ver
                        .as_ref()
                        .is_some_and(|v| *v >= Version::new(2, 5, 6) && *v < Version::new(3, 0, 2))
                    {
                        restore_args.push("--allow-unsafe".to_owned());
                    }
                    let r = run(&restore_args, Duration::from_secs(60))?;
                    if !r.success() {
                        tasks.append_log(
                            task_id,
                            "WARN SparseRestoreFailed: unable to re-enable sparse mode",
                        );
                    }
                }
                if !opt.success() {
                    return Err(format!("ERR_COMMAND_FAILED: {}", opt.stderr.trim()));
                }
            }
            let after = distro
                .disk_path
                .as_deref()
                .and_then(|p| crate::platform::virtual_disk::host_file_allocation(Path::new(p)).0)
                .unwrap_or(before);
            Ok(format!("Compacted {name}: {before} -> {after} bytes"))
        }
        "setSparse" => {
            let name = req.name.as_deref().unwrap_or("");
            let sparse = req.sparse.unwrap_or(true);
            let mut args = vec![
                "--manage".to_owned(),
                name.to_owned(),
                "--set-sparse".to_owned(),
                if sparse { "true" } else { "false" }.to_owned(),
            ];
            if wsl_ver
                .as_ref()
                .is_some_and(|v| *v >= Version::new(2, 5, 6) && *v < Version::new(3, 0, 2))
            {
                args.push("--allow-unsafe".to_owned());
            }
            let out = run(&args, Duration::from_secs(60))?;
            if !out.success() {
                return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
            }
            Ok(format!("Sparse set to {sparse} for {name}"))
        }
        other => Err(format!(
            "ERR_INVALID_ARGUMENT: unknown WSL action `{other}`"
        )),
    }
}
