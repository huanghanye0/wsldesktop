//! `Backend` class exported to TSX.
//!
//! Domain logic lives in `runtime`, `config`, `platform`, `wsl`, `wslc`, and `terminal`;
//! this file only adapts those services to the NSH export boundary.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use nsh_core::prelude::*;
use serde_json::Value as JsonValue;

use crate::api::{
    AppSettings, CommandLogOutput, CommandLogSummary, ConfigApprovals, ConfigBackup,
    ConfigDiagnostic, ConfigSnapshot, ExportSummary, GuestConfigRequest, HostStatus,
    ImageSearchResult, InitInfo, KeyValueEntry, OnlineDistro, RegistryCredential, StreamMessage,
    TaskRecord, TelemetryRequest, TelemetrySnapshot, TerminalTarget, WslActionRequest, WslSnapshot,
    WslcActionRequest, WslcResource, WslcSnapshot, WslcStats,
};
use crate::config;
use crate::platform;
use crate::runtime::state::{AppState, UiEvent};
use crate::runtime::{autostart, diagnostics, events, host, settings, tasks};
use crate::terminal::{self, ConPtyInner};
use crate::wsl;
use crate::wslc;
use crate::wslc::{actions as wslc_actions, resources as wslc_resources};

use super::terminal_session::TerminalSession;

/// Core native backend instance owning WSL, WSLC, task engine, config I/O, and telemetry.
#[class]
pub struct Backend {
    state: Arc<AppState>,
}

impl Drop for Backend {
    fn drop(&mut self) {
        self.state.keepalives.release_all();
        self.state.ui_tx.close();
        events::detach_instance(self.state.instance_id);
    }
}

impl Default for Backend {
    fn default() -> Self {
        Self::new()
    }
}

/// Resolves `(was_stopped, is_managed)` flags for a guest distribution.
fn guest_context(state: &AppState, name: &str) -> (bool, bool) {
    let snap = state.wsl.lock().map(|g| g.clone()).unwrap_or_default();
    let distro = snap
        .distros
        .iter()
        .find(|d| d.name.eq_ignore_ascii_case(name));
    (
        distro.is_some_and(|d| d.state == "Stopped"),
        distro.is_some_and(|d| d.is_managed),
    )
}

#[class]
impl Backend {
    /// Creates a new backend instance without performing blocking I/O.
    pub fn new() -> Self {
        Self {
            state: AppState::new(),
        }
    }

    /// Initializes persistent storage, loads settings/history/migrations, and starts the event pump.
    pub async fn init(this: Instance<Self>) -> Result<InitInfo, String> {
        let state = this.with(|b| b.state.clone());
        events::ensure_engine_pump(&state);
        state.tasks.ensure_coalesce_ticker();

        let fallback_dir = nsh_core::data_dir();
        let (data_dir, run_mode) = platform::resolve_data_dir(fallback_dir);

        let st = state.clone();
        let dir_clone = data_dir.clone();
        let mode_clone = run_mode.clone();
        let info = blocking(move || {
            let mut warnings = Vec::new();
            if let Err(err) = std::fs::create_dir_all(&dir_clone) {
                warnings.push(format!(
                    "Unable to create data directory {}: {err}",
                    dir_clone.display()
                ));
            }
            st.logger.init(&dir_clone);
            st.logger
                .log("INFO", &format!("Backend init ({} mode)", mode_clone));
            diagnostics::install_panic_hook(dir_clone.clone());

            if let Ok(mut d) = st.data_dir.lock() {
                *d = dir_clone.clone();
            }
            if let Ok(mut m) = st.run_mode.lock() {
                *m = mode_clone.clone();
            }

            let (loaded_settings, s_warn) = settings::load_settings(&dir_clone);
            if let Some(w) = s_warn {
                warnings.push(w);
            }
            if let Ok(mut s) = st.settings.lock() {
                *s = loaded_settings;
            }
            if let Some(w) = st.tasks.load_history(&dir_clone) {
                warnings.push(w);
            }

            let pending_migrations: Vec<String> = wsl::list_migrations(&dir_clone)
                .into_iter()
                .map(|m| m.id)
                .collect();

            st.notify(UiEvent::SettingsDirty);
            st.notify(UiEvent::TasksDirty);

            InitInfo {
                version: env!("CARGO_PKG_VERSION").to_owned(),
                data_dir: dir_clone.display().to_string(),
                run_mode: mode_clone,
                is_windows: cfg!(windows),
                warnings,
                pending_migrations,
            }
        })
        .await
        .map_err(|e| format!("ERR_INTERNAL: init panicked: {e}"))?;

        Ok(info)
    }

    /// Returns the current application settings snapshot.
    pub async fn get_settings(this: Instance<Self>) -> Result<AppSettings, String> {
        let state = this.with(|b| b.state.clone());
        Ok(state.settings.lock().map(|g| g.clone()).unwrap_or_default())
    }

    /// Validates, atomically saves, and broadcasts updated application settings.
    pub async fn save_settings(
        this: Instance<Self>,
        next: AppSettings,
    ) -> Result<AppSettings, String> {
        let state = this.with(|b| b.state.clone());
        let saved = blocking(move || {
            let dir = state.data_dir();
            let validated = settings::save_settings(&dir, &next)?;
            if let Ok(mut g) = state.settings.lock() {
                *g = validated.clone();
            }
            state.notify(UiEvent::SettingsDirty);
            Ok::<_, String>(validated)
        })
        .await
        .map_err(|e| format!("ERR_INTERNAL: {e}"))??;
        Ok(saved)
    }

    /// Subscribes to settings snapshot updates; returns a stop callback.
    pub fn on_settings_change(&self, #[args(settings)] listener: Callback<AppSettings>) -> Stop {
        events::subscribe_settings(self.state.instance_id, listener)
    }

    /// Estimates space and strategy for moving/migrating a distro to `location`.
    pub async fn plan_move(
        this: Instance<Self>,
        name: String,
        location: String,
        staging_dir: Option<String>,
    ) -> Result<crate::api::MoveSpacePlan, String> {
        let state = this.with(|b| b.state.clone());
        let snap = state.wsl.lock().map(|g| g.clone()).unwrap_or_default();
        wsl::estimate_move_space(&snap, &name, &location, staging_dir.as_deref())
    }

    /// Opens a directory in the system file manager, creating the app logs directory on demand.
    pub fn open_directory(&self, path: String) -> Result<(), String> {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return Err("ERR_INVALID_ARGUMENT: path is required".to_owned());
        }
        let target = PathBuf::from(trimmed);
        if !target.is_absolute() {
            return Err(format!(
                "ERR_INVALID_ARGUMENT: path must be absolute: {trimmed}"
            ));
        }
        let data_dir = self.state.data_dir();
        let logs_dir = data_dir.join("logs");
        if !target.exists() && !trimmed.starts_with("\\\\") {
            if target == logs_dir || target == data_dir {
                std::fs::create_dir_all(&target).map_err(|e| {
                    let message = format!(
                        "ERR_IO: failed to create directory `{}`: {e}",
                        target.display()
                    );
                    self.state
                        .logger
                        .log("ERROR", &format!("open_directory: {message}"));
                    message
                })?;
            } else {
                let message = format!("ERR_NOT_FOUND: directory does not exist: {trimmed}");
                self.state
                    .logger
                    .log("ERROR", &format!("open_directory: {message}"));
                return Err(message);
            }
        }
        if let Err(err) = platform::open_in_file_manager(trimmed) {
            self.state
                .logger
                .log("ERROR", &format!("open_directory({trimmed}): {err}"));
            return Err(err);
        }
        Ok(())
    }

    /// Performs a single-flight, zero-wake WSL discovery refresh.
    pub async fn refresh_wsl(this: Instance<Self>) -> Result<WslSnapshot, String> {
        let state = this.with(|b| b.state.clone());
        blocking(move || state.refresh_wsl())
            .await
            .map_err(|e| format!("ERR_INTERNAL: {e}"))
    }

    /// Returns the cached WSL snapshot without running probes.
    pub async fn get_wsl(this: Instance<Self>) -> Result<WslSnapshot, String> {
        let state = this.with(|b| b.state.clone());
        Ok(state.wsl.lock().map(|g| g.clone()).unwrap_or_default())
    }

    /// Lists resources that `prune` would remove for the given session and resource kind.
    pub async fn prune_candidates(
        this: Instance<Self>,
        session: String,
        resource_kind: String,
    ) -> Result<Vec<WslcResource>, String> {
        let state = this.with(|b| b.state.clone());
        blocking(move || {
            wslc_resources::prune_candidates(&state.command_log, &session, &resource_kind)
        })
        .await
        .map_err(|e| format!("ERR_INTERNAL: {e}"))?
    }

    /// Fetches Microsoft's online WSL distribution catalog.
    pub async fn online_catalog(
        this: Instance<Self>,
        refresh: bool,
    ) -> Result<Vec<OnlineDistro>, String> {
        let state = this.with(|b| b.state.clone());
        if !refresh
            && let Ok(guard) = state.catalog.lock()
            && let Some(cached) = guard.as_ref()
            && !cached.is_empty()
        {
            return Ok(cached.clone());
        }
        let fetched = blocking(wsl::fetch_online_catalog)
            .await
            .map_err(|e| format!("ERR_INTERNAL: {e}"))??;
        if let Ok(mut guard) = state.catalog.lock() {
            *guard = Some(fetched.clone());
        }
        Ok(fetched)
    }

    /// Validates and queues a background WSL action, returning its task ID synchronously.
    pub fn wsl_action(&self, request: WslActionRequest) -> Result<u64, String> {
        let (task_kind, target, locks, non_interruptible) = wsl::prepare_wsl_action(&request)?;
        let (task_id, token) =
            self.state
                .tasks
                .create_task(&task_kind, &target, &locks, non_interruptible, None)?;
        let state = self.state.clone();
        state
            .tasks
            .append_log(task_id, format!("Starting {task_kind} · {target}"));
        if let Err(err) = tasks::spawn_task_worker(
            state,
            format!("wsldesktop-wsl-{task_id}"),
            task_id,
            |st| {
                let _ = st.refresh_wsl();
            },
            move |state| {
                let wsl_snap = state.wsl.lock().map(|g| g.clone()).unwrap_or_default();
                let dir = state.data_dir();
                wsl::execute_wsl_action(
                    task_id,
                    &token,
                    &dir,
                    &state.command_log,
                    &state.tasks,
                    &wsl_snap,
                    &request,
                )
            },
        ) {
            if let Err(persist_err) =
                self.state
                    .tasks
                    .finish_task(task_id, "failed", None, Some(err.clone()))
            {
                self.state.logger.log(
                    "ERROR",
                    &format!("Task #{task_id} history write failed: {persist_err}"),
                );
            }
            return Err(err);
        }
        Ok(task_id)
    }

    /// Subscribes to WSL snapshot updates; returns a stop callback.
    pub fn on_wsl_change(&self, #[args(snapshot)] listener: Callback<WslSnapshot>) -> Stop {
        events::subscribe_wsl(self.state.instance_id, listener)
    }

    /// Loads `/etc/wsl.conf` from a guest distribution (restoring stopped state afterwards).
    pub async fn load_guest_config(
        this: Instance<Self>,
        request: GuestConfigRequest,
    ) -> Result<ConfigSnapshot, String> {
        let state = this.with(|b| b.state.clone());
        blocking(move || {
            let (was_stopped, is_managed) = guest_context(&state, &request.name);
            config::load_guest_config(&state.command_log, &request, was_stopped, is_managed)
        })
        .await
        .map_err(|e| format!("ERR_INTERNAL: {e}"))?
    }

    /// Saves `/etc/wsl.conf` inside a guest distribution with hash verification and backups.
    pub async fn save_guest_config(
        this: Instance<Self>,
        request: GuestConfigRequest,
        source: String,
        approvals: ConfigApprovals,
    ) -> Result<ConfigSnapshot, String> {
        let state = this.with(|b| b.state.clone());
        blocking(move || {
            let dir = state.data_dir();
            let (was_stopped, is_managed) = guest_context(&state, &request.name);
            config::save_guest_config(
                &dir,
                &state.command_log,
                &request,
                &source,
                &approvals,
                was_stopped,
                is_managed,
            )
        })
        .await
        .map_err(|e| format!("ERR_INTERNAL: {e}"))?
    }

    /// Lists rotating backups for a guest distribution's `/etc/wsl.conf`.
    pub async fn guest_config_backups(
        this: Instance<Self>,
        request: GuestConfigRequest,
    ) -> Result<Vec<ConfigBackup>, String> {
        let state = this.with(|b| b.state.clone());
        Ok(config::list_backups(
            &state.data_dir(),
            &format!("guest_{}", request.name),
        ))
    }

    /// Previews a guest configuration backup snapshot.
    pub async fn preview_guest_config_backup(
        this: Instance<Self>,
        request: GuestConfigRequest,
        backup_id: String,
    ) -> Result<ConfigSnapshot, String> {
        let state = this.with(|b| b.state.clone());
        let bytes = config::read_backup_bytes(
            &state.data_dir(),
            &format!("guest_{}", request.name),
            &backup_id,
        )?;
        Ok(config::snapshot_from_bytes(
            "wslConf",
            &format!("{}:/etc/wsl.conf", request.name),
            true,
            &bytes,
            false,
        ))
    }

    /// Restores a guest configuration backup onto the distribution.
    pub async fn restore_guest_config_backup(
        this: Instance<Self>,
        request: GuestConfigRequest,
        expected: ConfigSnapshot,
        backup_id: String,
    ) -> Result<ConfigSnapshot, String> {
        let state = this.with(|b| b.state.clone());
        blocking(move || {
            let dir = state.data_dir();
            let bytes =
                config::read_backup_bytes(&dir, &format!("guest_{}", request.name), &backup_id)?;
            let (src, _) = config::decode_config_bytes(&bytes);
            let mut req = request;
            req.expected_fingerprint = Some(expected.fingerprint);
            let (was_stopped, is_managed) = guest_context(&state, &req.name);
            config::save_guest_config(
                &dir,
                &state.command_log,
                &req,
                &src,
                &ConfigApprovals {
                    approve_unknown_keys: Some(true),
                    ..Default::default()
                },
                was_stopped,
                is_managed,
            )
        })
        .await
        .map_err(|e| format!("ERR_INTERNAL: {e}"))?
    }

    /// Loads host `.wslconfig` or WSLC `settings.yaml`.
    pub async fn load_host_config(
        this: Instance<Self>,
        kind: String,
    ) -> Result<ConfigSnapshot, String> {
        let state = this.with(|b| b.state.clone());
        blocking(move || {
            let settings_file = state.wslc.lock().ok().and_then(|g| g.settings_file.clone());
            config::load_host_config(&kind, settings_file.as_deref())
        })
        .await
        .map_err(|e| format!("ERR_INTERNAL: {e}"))?
    }

    /// Saves host `.wslconfig` or WSLC `settings.yaml` with optimistic concurrency and backups.
    pub async fn save_host_config(
        this: Instance<Self>,
        kind: String,
        expected: ConfigSnapshot,
        source: String,
        approvals: ConfigApprovals,
    ) -> Result<ConfigSnapshot, String> {
        let state = this.with(|b| b.state.clone());
        blocking(move || {
            let settings_file = state.wslc.lock().ok().and_then(|g| g.settings_file.clone());
            config::save_host_config(
                &state.data_dir(),
                &kind,
                settings_file.as_deref(),
                &expected,
                &source,
                &approvals,
            )
        })
        .await
        .map_err(|e| format!("ERR_INTERNAL: {e}"))?
    }

    /// Losslessly patches a configuration source with dotted-key changes without writing it.
    pub fn patch_config_source(
        &self,
        kind: String,
        source: String,
        changes: Vec<KeyValueEntry>,
    ) -> Result<String, String> {
        config::patch_config_source(&kind, &source, &changes)
    }

    /// Parses a configuration source and returns diagnostics without writing it.
    pub fn validate_config_source(
        &self,
        kind: String,
        source: String,
    ) -> Result<Vec<ConfigDiagnostic>, String> {
        config::validate_config_source(&kind, &source)
    }

    /// Lists rotating backups for a host configuration target.
    pub async fn host_config_backups(
        this: Instance<Self>,
        kind: String,
    ) -> Result<Vec<ConfigBackup>, String> {
        let state = this.with(|b| b.state.clone());
        Ok(config::list_backups(&state.data_dir(), &kind))
    }

    /// Previews a host configuration backup snapshot.
    pub async fn preview_host_config_backup(
        this: Instance<Self>,
        kind: String,
        backup_id: String,
    ) -> Result<ConfigSnapshot, String> {
        let state = this.with(|b| b.state.clone());
        let bytes = config::read_backup_bytes(&state.data_dir(), &kind, &backup_id)?;
        Ok(config::snapshot_from_bytes(
            &kind, &backup_id, true, &bytes, false,
        ))
    }

    /// Restores a host configuration backup.
    pub async fn restore_host_config_backup(
        this: Instance<Self>,
        kind: String,
        expected: ConfigSnapshot,
        backup_id: String,
    ) -> Result<ConfigSnapshot, String> {
        let state = this.with(|b| b.state.clone());
        blocking(move || {
            let dir = state.data_dir();
            let bytes = config::read_backup_bytes(&dir, &kind, &backup_id)?;
            let (src, _) = config::decode_config_bytes(&bytes);
            let settings_file = state.wslc.lock().ok().and_then(|g| g.settings_file.clone());
            config::save_host_config(
                &dir,
                &kind,
                settings_file.as_deref(),
                &expected,
                &src,
                &ConfigApprovals {
                    approve_unknown_keys: Some(true),
                    approve_sparse_change: Some(true),
                    approve_credential_store_change: Some(true),
                    approve_storage_path_change: Some(true),
                    ..Default::default()
                },
            )
        })
        .await
        .map_err(|e| format!("ERR_INTERNAL: {e}"))?
    }

    /// Resets a host configuration file to defaults after saving a backup.
    pub async fn reset_host_config(
        this: Instance<Self>,
        kind: String,
        expected: ConfigSnapshot,
    ) -> Result<ConfigSnapshot, String> {
        let state = this.with(|b| b.state.clone());
        blocking(move || {
            let settings_file = state.wslc.lock().ok().and_then(|g| g.settings_file.clone());
            config::reset_host_config(
                &state.data_dir(),
                &kind,
                settings_file.as_deref(),
                &expected,
            )
        })
        .await
        .map_err(|e| format!("ERR_INTERNAL: {e}"))?
    }

    /// Performs a single-flight, zero-wake WSLC discovery refresh.
    pub async fn refresh_wslc(this: Instance<Self>) -> Result<WslcSnapshot, String> {
        let state = this.with(|b| b.state.clone());
        blocking(move || state.refresh_wslc())
            .await
            .map_err(|e| format!("ERR_INTERNAL: {e}"))
    }

    /// Returns the cached WSLC snapshot without running probes.
    pub async fn get_wslc(this: Instance<Self>) -> Result<WslcSnapshot, String> {
        let state = this.with(|b| b.state.clone());
        Ok(state.wslc.lock().map(|g| g.clone()).unwrap_or_default())
    }

    /// Lists containers, images, volumes, and networks in parallel for a WSLC session.
    pub async fn list_wslc_resources(
        this: Instance<Self>,
        session: String,
    ) -> Result<Vec<WslcResource>, String> {
        let state = this.with(|b| b.state.clone());
        blocking(move || wslc_resources::list_resources(&state.command_log, &session))
            .await
            .map_err(|e| format!("ERR_INTERNAL: {e}"))?
    }

    /// Returns whether a WSLC network currently has connected containers.
    pub async fn wslc_network_in_use(
        this: Instance<Self>,
        session: String,
        id: String,
    ) -> Result<bool, String> {
        let state = this.with(|b| b.state.clone());
        blocking(move || {
            wslc_resources::network_has_containers(&state.command_log, &session, &id)
                .ok_or_else(|| "ERR_COMMAND_FAILED: unable to inspect WSLC network".to_owned())
        })
        .await
        .map_err(|e| format!("ERR_INTERNAL: {e}"))?
    }

    /// Inspects a WSLC resource and returns raw JSON metadata.
    pub async fn inspect_wslc_resource(
        this: Instance<Self>,
        session: String,
        kind: String,
        id: String,
    ) -> Result<JsonValue, String> {
        let state = this.with(|b| b.state.clone());
        blocking(move || wslc_resources::inspect_resource(&state.command_log, &session, &kind, &id))
            .await
            .map_err(|e| format!("ERR_INTERNAL: {e}"))?
    }

    /// Samples a single stats snapshot for a WSLC container.
    pub async fn container_stats(
        this: Instance<Self>,
        session: String,
        id: String,
    ) -> Result<Vec<WslcStats>, String> {
        let state = this.with(|b| b.state.clone());
        blocking(move || wslc_resources::container_stats(&state.command_log, &session, &id))
            .await
            .map_err(|e| format!("ERR_INTERNAL: {e}"))?
    }

    /// Searches Docker Hub repositories via allowlisted HTTPS API.
    pub async fn search_images(
        this: Instance<Self>,
        query: String,
    ) -> Result<Vec<ImageSearchResult>, String> {
        let _ = this;
        blocking(move || wslc::search_images(&query))
            .await
            .map_err(|e| format!("ERR_INTERNAL: {e}"))?
    }

    /// Lists installed font family names for the UI font selector.
    pub async fn list_system_fonts(this: Instance<Self>) -> Result<Vec<String>, String> {
        let _ = this;
        blocking(crate::platform::fonts::list_system_fonts)
            .await
            .map_err(|e| format!("ERR_INTERNAL: {e}"))
    }

    /// Reads stored registry credential metadata without reading passwords or waking WSLC sessions.
    pub async fn registry_credentials(
        this: Instance<Self>,
    ) -> Result<Vec<RegistryCredential>, String> {
        let state = this.with(|b| b.state.clone());
        blocking(move || {
            let settings_file = state.wslc.lock().ok().and_then(|g| g.settings_file.clone());
            wslc::registry_credentials(settings_file.as_deref())
        })
        .await
        .map_err(|e| format!("ERR_INTERNAL: {e}"))
    }

    /// Validates and queues a background WSLC action, returning its task ID synchronously.
    pub fn wslc_action(&self, request: WslcActionRequest) -> Result<u64, String> {
        let (task_kind, target, locks, non_interruptible) =
            wslc_actions::prepare_wslc_action(&request)?;
        let (task_id, token) =
            self.state
                .tasks
                .create_task(&task_kind, &target, &locks, non_interruptible, None)?;
        let state = self.state.clone();
        state
            .tasks
            .append_log(task_id, format!("Starting {task_kind} · {target}"));
        if let Err(err) = tasks::spawn_task_worker(
            state,
            format!("wsldesktop-wslc-{task_id}"),
            task_id,
            |st| {
                let _ = st.refresh_wslc();
            },
            move |state| {
                wslc_actions::execute_wslc_action(
                    task_id,
                    &token,
                    &state.command_log,
                    &state.tasks,
                    &request,
                )
            },
        ) {
            if let Err(persist_err) =
                self.state
                    .tasks
                    .finish_task(task_id, "failed", None, Some(err.clone()))
            {
                self.state.logger.log(
                    "ERROR",
                    &format!("Task #{task_id} history write failed: {persist_err}"),
                );
            }
            return Err(err);
        }
        Ok(task_id)
    }

    /// Streams batched container logs (`--follow --tail N`); returns a stop callback.
    pub fn subscribe_logs(
        &self,
        session: String,
        container: String,
        tail: u32,
        #[args(message)] listener: Callback<StreamMessage>,
    ) -> Stop {
        let args = vec![
            "--session".to_owned(),
            session,
            "logs".to_owned(),
            "--follow".to_owned(),
            "--tail".to_owned(),
            tail.to_string(),
            container,
        ];
        let tx = self.state.ui_tx.clone();
        events::subscribe_wslc_stream(self.state.instance_id, tx, args, listener)
    }

    /// Streams batched WSLC session events; returns a stop callback.
    pub fn subscribe_events(
        &self,
        session: String,
        #[args(message)] listener: Callback<StreamMessage>,
    ) -> Stop {
        let since = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let args = vec![
            "--session".to_owned(),
            session,
            "events".to_owned(),
            "--since".to_owned(),
            since.to_string(),
            "--format".to_owned(),
            "json".to_owned(),
        ];
        let tx = self.state.ui_tx.clone();
        events::subscribe_wslc_stream(self.state.instance_id, tx, args, listener)
    }

    /// Subscribes to WSLC snapshot updates; returns a stop callback.
    pub fn on_wslc_change(&self, #[args(snapshot)] listener: Callback<WslcSnapshot>) -> Stop {
        events::subscribe_wslc(self.state.instance_id, listener)
    }

    /// Returns whether verbose debug logging is enabled for this session.
    pub fn debug_logging_enabled(&self) -> bool {
        self.state.logger.debug_enabled()
    }

    /// Returns whether background probes are included in the command log.
    pub fn include_background_probes(&self) -> bool {
        self.state.command_log.include_probes()
    }

    /// Returns active and recent completed tasks.
    pub async fn tasks(this: Instance<Self>) -> Result<Vec<TaskRecord>, String> {
        let state = this.with(|b| b.state.clone());
        Ok(state.tasks.snapshot())
    }

    /// Returns retained log lines for a task.
    pub async fn task_log(this: Instance<Self>, id: u64) -> Result<Vec<String>, String> {
        let state = this.with(|b| b.state.clone());
        Ok(state.tasks.task_log(id))
    }

    /// Requests cancellation of an active cancellable task.
    pub async fn cancel_task(this: Instance<Self>, id: u64) -> Result<(), String> {
        let state = this.with(|b| b.state.clone());
        state.tasks.cancel_task(id)
    }

    /// Clears persisted completed task history.
    pub async fn clear_task_history(this: Instance<Self>) -> Result<(), String> {
        let state = this.with(|b| b.state.clone());
        blocking(move || state.tasks.clear_history())
            .await
            .map_err(|e| format!("ERR_INTERNAL: {e}"))?
    }

    /// Subscribes to task queue/history updates; returns a stop callback.
    pub fn on_tasks_change(&self, #[args(tasks)] listener: Callback<Vec<TaskRecord>>) -> Stop {
        events::subscribe_tasks(self.state.instance_id, listener)
    }

    /// Returns lightweight redacted command log summaries, newest first.
    pub async fn command_log(this: Instance<Self>) -> Result<Vec<CommandLogSummary>, String> {
        let state = this.with(|b| b.state.clone());
        Ok(state.command_log.snapshot())
    }

    /// Returns the captured (redacted) stdout/stderr for one retained command log entry.
    pub async fn command_log_output(
        this: Instance<Self>,
        id: u64,
    ) -> Result<CommandLogOutput, String> {
        let state = this.with(|b| b.state.clone());
        blocking(move || {
            state.command_log.output(id).ok_or_else(|| {
                format!("ERR_NOT_FOUND: command log entry #{id} is no longer retained")
            })
        })
        .await
        .map_err(|e| format!("ERR_INTERNAL: {e}"))?
    }

    /// Toggles verbose session-only debug logging.
    pub async fn set_debug_logging(this: Instance<Self>, enabled: bool) -> Result<(), String> {
        let state = this.with(|b| b.state.clone());
        state.logger.set_debug(enabled);
        Ok(())
    }

    /// Controls whether background probes appear in the command log.
    pub async fn set_include_background_probes(
        this: Instance<Self>,
        enabled: bool,
    ) -> Result<(), String> {
        let state = this.with(|b| b.state.clone());
        state.command_log.set_include_probes(enabled);
        Ok(())
    }

    /// Subscribes to command log summary updates; returns a stop callback.
    pub fn on_command_log_change(
        &self,
        #[args(entries)] listener: Callback<Vec<CommandLogSummary>>,
    ) -> Stop {
        events::subscribe_commands(self.state.instance_id, listener)
    }

    /// Exports a redacted (and optionally anonymized) diagnostics ZIP without waking WSL/WSLC.
    pub async fn export_diagnostics(
        this: Instance<Self>,
        path: String,
        anonymize: bool,
        app_version: String,
    ) -> Result<ExportSummary, String> {
        let state = this.with(|b| b.state.clone());
        blocking(move || {
            let dir = state.data_dir();
            let wsl = state.wsl.lock().map(|g| g.clone()).unwrap_or_default();
            let wslc = state.wslc.lock().map(|g| g.clone()).unwrap_or_default();
            let tasks = state.tasks.snapshot();
            let commands = state.command_log.full_snapshot();
            let locks = state.tasks.locks_snapshot();
            diagnostics::export_diagnostics(
                &dir,
                &PathBuf::from(path),
                anonymize,
                &app_version,
                &wsl,
                &wslc,
                &tasks,
                &commands,
                &locks,
            )
        })
        .await
        .map_err(|e| format!("ERR_INTERNAL: {e}"))?
    }

    /// Scans `<data_dir>/logs` for crash logs.
    pub async fn scan_crash_logs(this: Instance<Self>) -> Result<Vec<String>, String> {
        let state = this.with(|b| b.state.clone());
        Ok(diagnostics::scan_crash_logs(&state.data_dir()))
    }

    /// Marks a crash log filename as acknowledged in settings.
    pub async fn acknowledge_crash(this: Instance<Self>, name: String) -> Result<(), String> {
        let state = this.with(|b| b.state.clone());
        blocking(move || {
            let dir = state.data_dir();
            let mut current = state.settings.lock().map(|g| g.clone()).unwrap_or_default();
            if !current.acknowledged_crash_logs.contains(&name) {
                current.acknowledged_crash_logs.push(name);
                let saved = settings::save_settings(&dir, &current)?;
                if let Ok(mut g) = state.settings.lock() {
                    *g = saved;
                }
                state.notify(UiEvent::SettingsDirty);
            }
            Ok::<_, String>(())
        })
        .await
        .map_err(|e| format!("ERR_INTERNAL: {e}"))?
    }

    /// Samples host CPU, memory, WSL/WSLC process usage, drive space, and disk footprint via Win32.
    pub async fn sample_telemetry(
        this: Instance<Self>,
        request: TelemetryRequest,
    ) -> Result<TelemetrySnapshot, String> {
        let state = this.with(|b| b.state.clone());
        blocking(move || state.telemetry.sample(&request))
            .await
            .map_err(|e| format!("ERR_INTERNAL: {e}"))
    }

    /// Reads host runtime status, startup registration, and crash logs.
    pub async fn host_status(this: Instance<Self>) -> Result<HostStatus, String> {
        let state = this.with(|b| b.state.clone());
        blocking(move || host::host_status(&state.data_dir(), &state.run_mode()))
            .await
            .map_err(|e| format!("ERR_INTERNAL: {e}"))
    }

    /// Enables or disables Windows sign-in startup registration.
    pub async fn set_autostart(this: Instance<Self>, enabled: bool) -> Result<HostStatus, String> {
        let state = this.with(|b| b.state.clone());
        blocking(move || host::set_autostart(&state.data_dir(), &state.run_mode(), enabled))
            .await
            .map_err(|e| format!("ERR_INTERNAL: {e}"))?
    }

    /// Launches an external terminal window/tab for the target.
    pub async fn open_external_terminal(
        this: Instance<Self>,
        target: TerminalTarget,
        profile: String,
        template: Option<String>,
    ) -> Result<(), String> {
        let state = this.with(|b| b.state.clone());
        let log = state.command_log.clone();
        blocking(move || {
            terminal::open_external_terminal(&target, &profile, template.as_deref(), Some(&log))
        })
        .await
        .map_err(|e| format!("ERR_INTERNAL: {e}"))?
    }

    /// Starts a WSL keepalive process handle for `name`.
    pub async fn start_keepalive(this: Instance<Self>, name: String) -> Result<u64, String> {
        let state = this.with(|b| b.state.clone());
        let id = blocking(move || {
            let res = state.keepalives.start(&name);
            if res.is_ok() {
                let _ = state.refresh_wsl();
            }
            res
        })
        .await
        .map_err(|e| format!("ERR_INTERNAL: {e}"))??;
        Ok(id)
    }

    /// Releases a keepalive handle by ID.
    pub async fn release_keepalive(this: Instance<Self>, id: u64) -> Result<(), String> {
        let state = this.with(|b| b.state.clone());
        blocking(move || {
            state.keepalives.release(id);
            let _ = state.refresh_wsl();
        })
        .await
        .map_err(|e| format!("ERR_INTERNAL: {e}"))
    }

    /// Starts configured workload auto-start tasks (parent batch + children), returning parent task ID.
    pub fn start_workload_autostart(&self, cfg: AppSettings) -> Result<u64, String> {
        autostart::start_workload_autostart(&self.state, cfg)
    }

    /// Synchronously spawns an integrated ConPTY terminal session streaming chunks to `onEvent`.
    pub fn open_terminal_session(
        &self,
        target: TerminalTarget,
        cols: u32,
        rows: u32,
        #[args(message)] on_event: Callback<StreamMessage>,
    ) -> Result<TerminalSession, String> {
        let stream_id = events::register_stream(self.state.instance_id, on_event);
        let tx = self.state.ui_tx.clone();
        match ConPtyInner::spawn(&target, cols, rows, move |message| {
            let is_exit = message.kind == "exit";
            let _ = tx.try_send(UiEvent::Stream { stream_id, message });
            if is_exit {
                let _ = tx.try_send(UiEvent::StreamClosed { stream_id });
            }
        }) {
            Ok(inner) => Ok(TerminalSession::from_conpty(Arc::new(inner))),
            Err(err) => {
                events::remove_stream(self.state.instance_id, stream_id);
                Err(err)
            }
        }
    }
}
