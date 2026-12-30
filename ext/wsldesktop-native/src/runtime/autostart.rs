//! Workload auto-start batch orchestration.

use std::sync::Arc;

use crate::api::{AppSettings, WslcActionRequest};
use crate::runtime::state::AppState;
use crate::runtime::tasks::CancellationToken;
use crate::wslc::actions::execute_wslc_action;

/// Finishes a child task and logs persistence failures.
fn finish_child(state: &Arc<AppState>, child_id: u64, result: Result<String, String>) {
    let outcome = match &result {
        Ok(summary) => state
            .tasks
            .finish_task(child_id, "succeeded", Some(summary.clone()), None),
        Err(err) => {
            let status = if err.starts_with("ERR_CANCELLED") {
                "cancelled"
            } else {
                "failed"
            };
            state
                .tasks
                .finish_task(child_id, status, None, Some(err.clone()))
        }
    };
    if let Err(err) = outcome {
        state.logger.log(
            "ERROR",
            &format!("Child task #{child_id} history write failed: {err}"),
        );
    }
}

/// Runs a WSLC auto-start workload as a child task linked to the parent batch.
fn run_wslc_child(
    state: &Arc<AppState>,
    parent_id: u64,
    parent_token: &CancellationToken,
    kind: &str,
    target: &str,
    request: &WslcActionRequest,
) -> Result<String, String> {
    let (child_id, child_token) =
        state
            .tasks
            .create_task(kind, target, &[], false, Some(parent_id))?;
    if parent_token.is_cancelled() {
        child_token.cancel();
    }
    let result = execute_wslc_action(
        child_id,
        &child_token,
        &state.command_log,
        &state.tasks,
        request,
    );
    finish_child(state, child_id, result.clone());
    result
}

/// Starts configured workload auto-start tasks, returning the parent task ID.
pub fn start_workload_autostart(state: &Arc<AppState>, cfg: AppSettings) -> Result<u64, String> {
    let (parent_id, token) =
        state
            .tasks
            .create_task("workload_autostart", "startup", &[], false, None)?;
    let state = state.clone();
    std::thread::Builder::new()
        .name("wsldesktop-autostart".to_owned())
        .spawn(move || {
            let mut succeeded = 0u32;
            let mut failed = 0u32;
            let mut skipped = 0u32;
            let mut started_keepalives: Vec<u64> = Vec::new();

            for distro in &cfg.autostart_wsl_distros {
                if token.is_cancelled() {
                    break;
                }
                let child =
                    state
                        .tasks
                        .create_task("wsl_start", distro, &[], false, Some(parent_id));
                let (child_id, child_token) = match child {
                    Ok(pair) => pair,
                    Err(err) => {
                        failed += 1;
                        state
                            .tasks
                            .append_log(parent_id, format!("WSL {distro}: {err}"));
                        continue;
                    }
                };
                if token.is_cancelled() {
                    child_token.cancel();
                }
                let result = state.keepalives.start(distro).map(|handle| {
                    started_keepalives.push(handle);
                    format!("Keepalive started for {distro}")
                });
                match &result {
                    Ok(_) => succeeded += 1,
                    Err(err) => {
                        failed += 1;
                        state
                            .tasks
                            .append_log(parent_id, format!("WSL {distro}: {err}"));
                    }
                }
                finish_child(&state, child_id, result);
            }
            if !token.is_cancelled() && cfg.autostart_wslc_default_session {
                let req = WslcActionRequest {
                    kind: "sessionStart".to_owned(),
                    ..Default::default()
                };
                match run_wslc_child(
                    &state,
                    parent_id,
                    &token,
                    "wslc_session_start",
                    "default",
                    &req,
                ) {
                    Ok(_) => succeeded += 1,
                    Err(err) => {
                        failed += 1;
                        state
                            .tasks
                            .append_log(parent_id, format!("WSLC session: {err}"));
                    }
                }
            }
            for c in &cfg.autostart_wslc_containers {
                if token.is_cancelled() {
                    break;
                }
                if c.session.trim().is_empty() || c.id.trim().is_empty() {
                    skipped += 1;
                    continue;
                }
                let req = WslcActionRequest {
                    kind: "start".to_owned(),
                    session: Some(c.session.clone()),
                    id: Some(c.id.clone()),
                    ..Default::default()
                };
                match run_wslc_child(&state, parent_id, &token, "wslc_start", &c.id, &req) {
                    Ok(_) => succeeded += 1,
                    Err(err) => {
                        failed += 1;
                        state.tasks.append_log(
                            parent_id,
                            format!("Container {}:{}: {err}", c.session, c.id),
                        );
                    }
                }
            }

            let cancelled = token.is_cancelled();
            if cancelled {
                for handle in started_keepalives {
                    state.keepalives.release(handle);
                }
            }
            let summary = format!("succeeded={succeeded}, failed={failed}, skipped={skipped}");
            let _ = state.refresh_wsl();
            let _ = state.refresh_wslc();
            let finish = if cancelled {
                state.tasks.finish_task(
                    parent_id,
                    "cancelled",
                    Some(summary),
                    Some("ERR_CANCELLED: autostart cancelled".to_owned()),
                )
            } else {
                state.tasks.finish_task(
                    parent_id,
                    if failed > 0 && succeeded == 0 {
                        "failed"
                    } else {
                        "succeeded"
                    },
                    Some(summary),
                    None,
                )
            };
            if let Err(err) = finish {
                state.logger.log(
                    "ERROR",
                    &format!("Autostart task #{parent_id} history write failed: {err}"),
                );
            }
        })
        .map_err(|e| format!("ERR_INTERNAL: failed to spawn autostart worker: {e}"))?;
    Ok(parent_id)
}
