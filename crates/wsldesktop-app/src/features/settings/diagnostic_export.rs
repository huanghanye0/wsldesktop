use super::test_col;
use crate::{
    coordinator::{AppCoordinator, AppStores},
    io::run_named_in_domain,
    services::AppServices,
};
use gpui_kit::{
    assets::IconName,
    component::{
        Disableable, WindowExt,
        button::{Button, ButtonVariants},
        checkbox::Checkbox,
    },
    prelude::*,
    *,
};
use serde_json::{Value, json};
use std::sync::Arc;
use wsldesktop_core::{
    app_data_dir::AppDataDir,
    configuration::{HostConfigKind, HostConfigRequest},
    diagnostic::{CommandOrigin, DiagnosticContext},
    diagnostic_bundle::{DiagnosticArchive, DiagnosticBundle},
    error::{DomainError, DomainResult, ErrorKind},
    migration::MigrationTransaction,
    ports::{
        CancellationToken, FilePickerRequest, HostIntegration, WslGateway, WslSnapshot,
        WslcGateway, WslcSnapshot,
    },
    resource_lock::LockHolder,
    settings::AppSettings,
    task::TaskRecord,
    wsl::WslCapabilities,
};
use wsldesktop_ui::{
    primitives::{dialog_actions, error_text, muted_sm},
    tr,
};

pub(crate) fn open_export_dialog(
    coordinator: Entity<AppCoordinator>,
    crashes: Vec<String>,
    window: &mut Window,
    cx: &mut App,
) {
    let stores = coordinator.read(cx).stores().clone();
    let view = cx.new(|_| ExportDialog {
        stores,
        crashes,
        anonymize: true,
        busy: false,
        cancellation: CancellationToken::default(),
        worker: None,
        error: None,
    });
    let width = window.rem_size() * 32.;
    window.open_dialog(cx, move |dialog, _, _| {
        let submit = view.downgrade();
        dialog
            .title(tr!("diagnostics.export_title"))
            .w(width)
            .child(view.clone())
            .on_ok(move |_, window, cx| {
                let _ = submit.update(cx, |view, cx| view.confirm(window, cx));
                false
            })
    });
}

struct ExportDialog {
    stores: AppStores,
    crashes: Vec<String>,
    anonymize: bool,
    busy: bool,
    cancellation: CancellationToken,
    worker: Option<Task<()>>,
    error: Option<DomainError>,
}

impl Drop for ExportDialog {
    fn drop(&mut self) {
        self.cancellation.cancel();
    }
}

struct Snapshot {
    wsl_gateway: Arc<dyn WslGateway>,
    wslc_gateway: Arc<dyn WslcGateway>,
    root: AppDataDir,
    settings: AppSettings,
    wsl: WslSnapshot,
    wslc: WslcSnapshot,
    tasks: Vec<TaskRecord>,
    commands: Vec<DiagnosticContext>,
    migrations: Vec<MigrationTransaction>,
    locks: Vec<LockHolder>,
}

impl ExportDialog {
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let services = cx.global::<AppServices>();
        let snapshot = Snapshot {
            wsl_gateway: services.wsl().clone(),
            wslc_gateway: services.wslc().clone(),
            root: services.data_dir().clone(),
            settings: self.stores.settings().read(cx).preferences().clone(),
            wsl: self.stores.wsl().read(cx).snapshot().clone(),
            wslc: self.stores.wslc().read(cx).snapshot().clone(),
            tasks: self
                .stores
                .tasks()
                .read(cx)
                .records()
                .iter()
                .rev()
                .take(50)
                .cloned()
                .collect(),
            commands: services
                .command_log()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .entries()
                .iter()
                .cloned()
                .collect(),
            migrations: self.stores.wsl().read(cx).migrations().to_vec(),
            locks: services.locks().holders(),
        };
        let host = services.host().clone();
        let request = FilePickerRequest::DiagnosticsExport {
            title: tr!("diagnostics.export_title"),
            directory: snapshot.root.path().into(),
            file_name: "wsldesktop-diagnostics.zip".into(),
        };
        let (cancellation, anonymize) = (self.cancellation.clone(), self.anonymize);
        self.busy = true;
        self.error = None;
        match run_named_in_domain(
            "diagnostic-export",
            window,
            cx,
            move || {
                let Some(path) = host.pick_file(&request)? else {
                    return Ok(None);
                };
                if cancellation.is_cancelled() {
                    return Err(DomainError::new(ErrorKind::Cancelled));
                }
                let archive = wsldesktop_adapters::command::with_command_origin(
                    CommandOrigin::UserOperation,
                    || collect(snapshot, &host, anonymize, &cancellation),
                )?;
                wsldesktop_adapters::diagnostic_bundle::write_archive(
                    &archive,
                    &path,
                    &cancellation,
                )?;
                Ok(Some(path))
            },
            |this, result, window, cx| {
                this.busy = false;
                this.worker = None;
                match result {
                    Ok(Some(_)) => {
                        this.stores.settings().update(cx, |store, cx| {
                            store.update_preferences(
                                |s| {
                                    s.acknowledged_crash_logs
                                        .extend(this.crashes.iter().cloned())
                                },
                                cx,
                            );
                        });
                        window.close_dialog(cx);
                        window.push_notification(tr!("diagnostics.exported"), cx);
                    }
                    Ok(None) => {}
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            },
        ) {
            Ok(task) => self.worker = Some(task),
            Err(error) => {
                self.busy = false;
                self.error = Some(error);
            }
        }
        cx.notify();
    }
}

fn discover_or_cache<T>(
    slot: &mut T,
    source: &'static str,
    result: DomainResult<T>,
    errors: &mut Vec<Value>,
) -> &'static str {
    match result {
        Ok(value) => {
            *slot = value;
            "fresh zero-wakeup discovery"
        }
        Err(error) => {
            errors.push(json!({"source": source, "error": error}));
            "navigation cache"
        }
    }
}

fn collect(
    mut snapshot: Snapshot,
    host: &Arc<dyn HostIntegration>,
    anonymize: bool,
    cancellation: &CancellationToken,
) -> DomainResult<DiagnosticArchive> {
    let mut bundle = DiagnosticBundle::new(host.local_privacy()?, anonymize);
    let mut collection_errors = Vec::new();
    let wsl_source = discover_or_cache(
        &mut snapshot.wsl,
        "wsl discovery",
        snapshot.wsl_gateway.discover(),
        &mut collection_errors,
    );
    if cancellation.is_cancelled() {
        return Err(DomainError::new(ErrorKind::Cancelled));
    }
    let wslc_source = discover_or_cache(
        &mut snapshot.wslc,
        "wslc discovery",
        snapshot.wslc_gateway.discover(),
        &mut collection_errors,
    );
    if cancellation.is_cancelled() {
        return Err(DomainError::new(ErrorKind::Cancelled));
    }
    let wslc_system_info = match snapshot.wslc_gateway.diagnostic_system_info(cancellation) {
        Ok(value) => value,
        Err(error) => {
            collection_errors.push(json!({"source": "wslc system info", "error": error}));
            None
        }
    };
    let mut omitted = Vec::new();
    for (kind, name) in [
        (HostConfigKind::WslConfig, "configs/.wslconfig"),
        (HostConfigKind::WslcSettings, "configs/settings.yaml"),
    ] {
        if cancellation.is_cancelled() {
            return Err(DomainError::new(ErrorKind::Cancelled));
        }
        let request = HostConfigRequest::new(kind, snapshot.root.path().join("backups"));
        match host.load_host_config(&request) {
            Ok(config) => {
                if config.bytes().is_some()
                    && let Err(error) = bundle.add_text(name, config.document().source_text())
                {
                    omitted.push(json!({"file": name, "error": error}));
                }
            }
            Err(error) => omitted.push(json!({"file": name, "error": error})),
        }
    }
    for (path, value) in [
        ("configs/settings.json", json!(snapshot.settings)),
        ("diagnostics/tasks.json", json!(snapshot.tasks)),
        ("diagnostics/commands.json", json!(snapshot.commands)),
        ("diagnostics/migrations.json", json!(snapshot.migrations)),
    ] {
        bundle.add_json(path, value)?;
    }
    let omitted_logs = wsldesktop_adapters::diagnostic_bundle::append_logs(
        &mut bundle,
        &snapshot.root.path().join("logs"),
        cancellation,
    )?;
    let capabilities = WslCapabilities::from_version(snapshot.wsl.version.as_deref());
    let locks: Vec<_> = snapshot
        .locks
        .into_iter()
        .map(|h| json!({"task_id": h.task_id, "kind": h.kind, "locks": format!("{:?}", h.locks)}))
        .collect();
    bundle.finish(json!({
        "schema_version": 1, "app_version": env!("CARGO_PKG_VERSION"),
        "data_source": format!("{:?}", snapshot.root.source()), "portable": snapshot.root.is_portable(),
        "os": {"platform": std::env::consts::OS, "architecture": std::env::consts::ARCH, "windows_build": host.windows_build_number().ok()},
        "snapshot_source": {"wsl": wsl_source, "wslc": wslc_source},
        "wsl": snapshot.wsl, "wslc": snapshot.wslc,
        "wslc_system_info": wslc_system_info, "collection_errors": collection_errors,
        "wsl_capabilities": {"install_from_file": capabilities.has_install_from_file(), "native_move": capabilities.has_native_move(), "native_compact": capabilities.has_native_compact(), "vhd_export": capabilities.has_vhd_export()},
        "active_locks": locks, "omitted_configs": omitted, "omitted_oversize_logs": omitted_logs
    }))
}

impl Render for ExportDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cancel = Button::new("diagnostic-export-cancel")
            .outline()
            .label(tr!("common.cancel"))
            .on_click(|_, window, cx| window.close_dialog(cx));
        let confirm = Button::new("diagnostic-export-confirm")
            .primary()
            .icon(IconName::FileArchive)
            .label(tr!("diagnostics.export"))
            .loading(self.busy)
            .disabled(self.busy)
            .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx)));
        test_col("diagnostic-export-preview")
            .gap_3()
            .child(muted_sm(tr!("diagnostics.export_contents"), cx))
            .child(
                Checkbox::new("diagnostic-export-anonymize")
                    .checked(self.anonymize)
                    .label(tr!("diagnostics.anonymize"))
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, checked, _, cx| {
                        this.anonymize = *checked;
                        cx.notify();
                    })),
            )
            .when_some(self.error.as_ref(), |view, error| {
                view.child(
                    error_text(error, cx)
                        .id("diagnostic-export-error")
                        .test_support(),
                )
            })
            .child(dialog_actions(cx).child(cancel).child(confirm))
    }
}
