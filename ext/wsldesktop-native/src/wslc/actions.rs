//! WSLC action validation and background execution.

use std::fs;
use std::path::Path;
use std::time::Duration;

use super::locate_wslc;
use super::resources::{
    build_run_args, network_has_containers, parse_layer_progress_line, prune_candidates,
};
use crate::api::WslcActionRequest;
use crate::platform::{run_hidden_command, run_hidden_command_streaming};
use crate::runtime::command::{CommandLogRing, CommandOrigin, with_origin};
use crate::runtime::tasks::{CancellationToken, ResourceLock, TaskEngine};

/// Validates and maps a [`WslcActionRequest`] into task metadata and resource locks.
pub fn prepare_wslc_action(
    req: &WslcActionRequest,
) -> Result<(String, String, Vec<ResourceLock>, bool), String> {
    let session = req.session.as_deref().unwrap_or("default").to_owned();
    let kind = req.kind.as_str();
    match kind {
        "sessionStart" => Ok((
            "wslc_session_start".to_owned(),
            session.clone(),
            vec![ResourceLock::WslcSessionExclusive(session)],
            false,
        )),
        "sessionStop" => Ok((
            "wslc_session_terminate".to_owned(),
            session.clone(),
            vec![ResourceLock::WslcSessionExclusive(session)],
            false,
        )),
        "run" => {
            let opts = req
                .run_options
                .as_ref()
                .ok_or_else(|| "ERR_INVALID_ARGUMENT: runOptions required".to_owned())?;
            let _ = build_run_args(&session, opts)?;
            Ok((
                "wslc_run".to_owned(),
                opts.name.clone().unwrap_or_else(|| opts.image.clone()),
                vec![ResourceLock::WslcSessionShared(session)],
                false,
            ))
        }
        "start" | "stop" | "restart" => {
            let id = req
                .id
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "ERR_INVALID_ARGUMENT: container id required".to_owned())?;
            Ok((
                format!("wslc_{kind}"),
                id.to_owned(),
                vec![ResourceLock::WslcResourceExclusive(
                    session,
                    "container".to_owned(),
                    id.to_owned(),
                )],
                false,
            ))
        }
        "remove" => {
            let rk = req.resource_kind.as_deref().unwrap_or("container");
            let id = req
                .id
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "ERR_INVALID_ARGUMENT: resource id required".to_owned())?;
            Ok((
                "wslc_resource_remove".to_owned(),
                format!("{rk}:{id}"),
                vec![ResourceLock::WslcResourceExclusive(
                    session,
                    rk.to_owned(),
                    id.to_owned(),
                )],
                false,
            ))
        }
        "pull" | "push" | "save" | "load" => {
            let target = req
                .images
                .as_ref()
                .and_then(|v| v.first())
                .cloned()
                .or_else(|| req.path.clone())
                .unwrap_or_else(|| kind.to_owned());
            Ok((
                format!("wslc_{kind}"),
                target,
                vec![ResourceLock::WslcSessionShared(session)],
                false,
            ))
        }
        "volumeCreate" | "networkCreate" => {
            let target = req.id.clone().unwrap_or_else(|| kind.to_owned());
            Ok((
                "wslc_resource_create".to_owned(),
                target,
                vec![ResourceLock::WslcSessionShared(session)],
                false,
            ))
        }
        "prune" => {
            let rk = req.resource_kind.as_deref().unwrap_or("image");
            Ok((
                "wslc_prune".to_owned(),
                rk.to_owned(),
                vec![ResourceLock::WslcSessionExclusive(session)],
                false,
            ))
        }
        "login" => {
            let server = req
                .server
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| "ERR_INVALID_ARGUMENT: registry server required".to_owned())?;
            Ok((
                "wslc_registry_login".to_owned(),
                server.to_owned(),
                vec![ResourceLock::Configuration("wslc-registry".to_owned())],
                false,
            ))
        }
        "logout" => {
            let server = req
                .server
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| "ERR_INVALID_ARGUMENT: registry server required".to_owned())?;
            Ok((
                "wslc_registry_logout".to_owned(),
                server.to_owned(),
                vec![ResourceLock::Configuration("wslc-registry".to_owned())],
                false,
            ))
        }
        other => Err(format!(
            "ERR_INVALID_ARGUMENT: unknown WSLC action `{other}`"
        )),
    }
}

/// Executes a validated WSLC action on a background worker thread.
pub fn execute_wslc_action(
    task_id: u64,
    token: &CancellationToken,
    log_ring: &CommandLogRing,
    tasks: &TaskEngine,
    req: &WslcActionRequest,
) -> Result<String, String> {
    let exe = locate_wslc()
        .ok_or_else(|| "ERR_WSLC_NOT_INSTALLED: wslc.exe not found".to_owned())?
        .display()
        .to_string();
    let raw_session = req.session.as_deref().unwrap_or("");
    let session = if raw_session.is_empty() {
        "default"
    } else {
        raw_session
    };
    let run = |args: &[String], stdin: Option<&[u8]>, timeout: Duration| {
        with_origin(CommandOrigin::UserOperation, || {
            run_hidden_command(
                log_ring,
                "wslc",
                &exe,
                args,
                None,
                stdin,
                timeout,
                Some(token.flag()),
                Some(task_id),
            )
        })
    };

    match req.kind.as_str() {
        "sessionStart" => {
            let args = vec![
                "list".to_owned(),
                "--all".to_owned(),
                "--format".to_owned(),
                "json".to_owned(),
            ];
            let out = run(&args, None, Duration::from_secs(60))?;
            if !out.success() {
                return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
            }
            Ok("Default WSLC session started".to_owned())
        }
        "sessionStop" => {
            let mut args = Vec::new();
            if !raw_session.is_empty() {
                args.push("--session".to_owned());
                args.push(raw_session.to_owned());
            }
            args.extend([
                "system".to_owned(),
                "session".to_owned(),
                "terminate".to_owned(),
            ]);
            let out = run(&args, None, Duration::from_secs(60))?;
            if !out.success() {
                return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
            }
            Ok(format!("Terminated WSLC session {session}"))
        }
        "run" => {
            let opts = req
                .run_options
                .as_ref()
                .ok_or("ERR_INVALID_ARGUMENT: missing runOptions")?;
            let args = build_run_args(session, opts)?;
            let out = run(&args, None, Duration::from_secs(300))?;
            if !out.success() {
                return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
            }
            Ok(format!(
                "Started container {}",
                opts.name.as_deref().unwrap_or(&opts.image)
            ))
        }
        "start" | "stop" | "restart" => {
            let id = req.id.as_deref().unwrap_or("");
            let args = vec![
                "--session".to_owned(),
                session.to_owned(),
                req.kind.clone(),
                id.to_owned(),
            ];
            let out = run(&args, None, Duration::from_secs(60))?;
            if !out.success() {
                return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
            }
            Ok(format!("{} {id}", req.kind))
        }
        "remove" => {
            let rk = req.resource_kind.as_deref().unwrap_or("container");
            let id = req.id.as_deref().unwrap_or("");
            if rk == "network" && network_has_containers(log_ring, session, id).unwrap_or(false) {
                return Err(
                    "ERR_RESOURCE_LOCKED: network has connected containers; disconnect them first"
                        .to_owned(),
                );
            }
            let args = match rk {
                "container" => {
                    let mut a = vec!["--session".to_owned(), session.to_owned(), "rm".to_owned()];
                    if req.force.unwrap_or(false) {
                        a.push("-f".to_owned());
                    }
                    a.push(id.to_owned());
                    a
                }
                _ => vec![
                    "--session".to_owned(),
                    session.to_owned(),
                    rk.to_owned(),
                    "remove".to_owned(),
                    id.to_owned(),
                ],
            };
            let out = run(&args, None, Duration::from_secs(60))?;
            if !out.success() {
                return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
            }
            Ok(format!("Removed {rk} {id}"))
        }
        "pull" | "push" => {
            let image = req
                .images
                .as_ref()
                .and_then(|v| v.first())
                .ok_or("ERR_INVALID_ARGUMENT: image reference required")?;
            let args = vec![
                "--session".to_owned(),
                session.to_owned(),
                req.kind.clone(),
                image.clone(),
            ];
            let out = with_origin(CommandOrigin::UserOperation, || {
                run_hidden_command_streaming(
                    log_ring,
                    "wslc",
                    &exe,
                    &args,
                    None,
                    None,
                    Duration::from_secs(1800),
                    Some(token.flag()),
                    Some(task_id),
                    &mut |line| {
                        if let Some(lp) = parse_layer_progress_line(line) {
                            tasks.update_layer(task_id, lp);
                        }
                    },
                )
            })?;
            if out.cancelled || token.is_cancelled() {
                return Err("ERR_CANCELLED: image transfer cancelled".to_owned());
            }
            if !out.success() {
                return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
            }
            Ok(format!("{} {image}", req.kind))
        }
        "save" => {
            let images = req
                .images
                .as_ref()
                .ok_or("ERR_INVALID_ARGUMENT: images required")?;
            let dest = Path::new(
                req.path
                    .as_deref()
                    .ok_or("ERR_INVALID_ARGUMENT: output path required")?,
            );
            let part = dest.with_file_name(format!(
                ".{}.part",
                dest.file_name().and_then(|s| s.to_str()).unwrap_or("image")
            ));
            let mut args = vec![
                "--session".to_owned(),
                session.to_owned(),
                "image".to_owned(),
                "save".to_owned(),
                "-o".to_owned(),
                part.display().to_string(),
            ];
            args.extend(images.iter().cloned());
            let out = run(&args, None, Duration::from_secs(1800))?;
            if !out.success() {
                let _ = fs::remove_file(&part);
                if out.cancelled || token.is_cancelled() {
                    return Err("ERR_CANCELLED: image save cancelled".to_owned());
                }
                return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
            }
            fs::rename(&part, dest).map_err(|e| format!("ERR_IO: {e}"))?;
            Ok(format!("Saved image archive to {}", dest.display()))
        }
        "load" => {
            let src = Path::new(
                req.path
                    .as_deref()
                    .ok_or("ERR_INVALID_ARGUMENT: input path required")?,
            );
            if !src.exists() {
                return Err("ERR_NOT_FOUND: image archive not found".to_owned());
            }
            let args = vec![
                "--session".to_owned(),
                session.to_owned(),
                "image".to_owned(),
                "load".to_owned(),
                "-i".to_owned(),
                src.display().to_string(),
            ];
            let out = run(&args, None, Duration::from_secs(1800))?;
            if !out.success() {
                return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
            }
            Ok(format!("Loaded images from {}", src.display()))
        }
        "volumeCreate" => {
            let driver = req.volume_driver.as_deref().unwrap_or("guest");
            let mut args = vec![
                "--session".to_owned(),
                session.to_owned(),
                "volume".to_owned(),
                "create".to_owned(),
                format!("--driver={driver}"),
            ];
            if driver == "vhd" {
                if let Some(gib) = req.volume_size_gib.filter(|g| *g > 0) {
                    args.push(format!(
                        "--opt=SizeBytes={}",
                        gib.saturating_mul(1024 * 1024 * 1024)
                    ));
                }
                if let Some(fixed) = req.volume_fixed {
                    args.push(format!("--opt=Fixed={fixed}"));
                }
            }
            if let Some(name) = req.id.as_deref().filter(|s| !s.trim().is_empty()) {
                args.push(name.trim().to_owned());
            }
            let out = run(&args, None, Duration::from_secs(60))?;
            if !out.success() {
                return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
            }
            Ok("Volume created".to_owned())
        }
        "networkCreate" => {
            let name = req
                .id
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .ok_or("ERR_INVALID_ARGUMENT: network name required")?;
            let mut args = vec![
                "--session".to_owned(),
                session.to_owned(),
                "network".to_owned(),
                "create".to_owned(),
                "--driver=bridge".to_owned(),
            ];
            if req.ipv6.unwrap_or(false) {
                args.push("--ipv6".to_owned());
            }
            if let Some(sub) = req.subnet.as_deref().filter(|s| !s.trim().is_empty()) {
                args.push(format!("--subnet={}", sub.trim()));
            }
            if let Some(gw) = req.gateway.as_deref().filter(|s| !s.trim().is_empty()) {
                args.push(format!("--gateway={}", gw.trim()));
            }
            if req.internal.unwrap_or(false) {
                args.push("--internal".to_owned());
            }
            args.push(name.trim().to_owned());
            let out = run(&args, None, Duration::from_secs(60))?;
            if !out.success() {
                return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
            }
            Ok(format!("Created network {name}"))
        }
        "prune" => {
            let rk = req.resource_kind.as_deref().unwrap_or("image");
            let candidates = prune_candidates(log_ring, session, rk)?;
            let mut removed = 0usize;
            for resource in candidates {
                let id = if resource.id.is_empty() {
                    resource.name.clone()
                } else {
                    resource.id.clone()
                };
                let args = vec![
                    "--session".to_owned(),
                    session.to_owned(),
                    rk.to_owned(),
                    "remove".to_owned(),
                    id.clone(),
                ];
                let out = run(&args, None, Duration::from_secs(120))?;
                if !out.success() {
                    return Err(format!(
                        "ERR_COMMAND_FAILED: failed to prune {rk} {id}: {}",
                        out.stderr.trim()
                    ));
                }
                removed += 1;
            }
            Ok(format!("Pruned {removed} unused {rk} resource(s)"))
        }
        "login" => {
            let server = req.server.as_deref().unwrap_or("");
            let user = req.username.as_deref().unwrap_or("");
            let mut secret = req.password.clone().unwrap_or_default();
            secret.push('\n');
            let args = vec![
                "login".to_owned(),
                format!("--username={user}"),
                "--password-stdin".to_owned(),
                server.to_owned(),
            ];
            let out = run(&args, Some(secret.as_bytes()), Duration::from_secs(60))?;
            if !out.success() {
                return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
            }
            Ok(format!("Signed in to {server}"))
        }
        "logout" => {
            let server = req.server.as_deref().unwrap_or("");
            let out = run(
                &["logout".to_owned(), server.to_owned()],
                None,
                Duration::from_secs(30),
            )?;
            if !out.success() {
                return Err(format!("ERR_COMMAND_FAILED: {}", out.stderr.trim()));
            }
            Ok(format!("Signed out from {server}"))
        }
        other => Err(format!(
            "ERR_INVALID_ARGUMENT: unknown WSLC action `{other}`"
        )),
    }
}
