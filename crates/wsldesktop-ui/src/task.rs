use wsldesktop_core::task::{LayerState, TaskKind, TaskProgress, TaskState, TaskTarget};
pub fn kind(kind: TaskKind) -> String {
    kind_in_locale(kind, &rust_i18n::locale())
}
pub fn kind_in_locale(kind: TaskKind, locale: &str) -> String {
    crate::tr!(
        match kind {
            TaskKind::WslInstall => "tasks.kind.wsl_install",
            TaskKind::WslImport => "tasks.kind.wsl_import",
            TaskKind::WslExport => "tasks.kind.wsl_export",
            TaskKind::WslClone => "tasks.kind.wsl_clone",
            TaskKind::DistroMigration => "tasks.kind.distro_migration",
            TaskKind::DiskCompaction => "tasks.kind.disk_compaction",
            TaskKind::WslStart => "tasks.kind.wsl_start",
            TaskKind::WslStop => "tasks.kind.wsl_stop",
            TaskKind::WslShutdown => "tasks.kind.wsl_shutdown",
            TaskKind::WslUnregister => "tasks.kind.wsl_unregister",
            TaskKind::ConfigWrite => "tasks.kind.config_write",
            TaskKind::ConfigRead => "tasks.kind.config_read",
            TaskKind::WslcPull => "tasks.kind.wslc_pull",
            TaskKind::WslcPush => "tasks.kind.wslc_push",
            TaskKind::WslcSave => "tasks.kind.wslc_save",
            TaskKind::WslcLoad => "tasks.kind.wslc_load",
            TaskKind::WslcRun => "tasks.kind.wslc_run",
            TaskKind::WslcStart => "tasks.kind.wslc_start",
            TaskKind::WslcStop => "tasks.kind.wslc_stop",
            TaskKind::WslcRestart => "tasks.kind.wslc_restart",
            TaskKind::WslcSessionStart => "tasks.kind.wslc_session_start",
            TaskKind::WslcPrune => "tasks.kind.wslc_prune",
            TaskKind::WslcSessionTerminate => "tasks.kind.wslc_session_terminate",
            TaskKind::WslcResourceRemove => "tasks.kind.wslc_resource_remove",
            TaskKind::WslcResourceCreate => "tasks.kind.wslc_resource_create",
            TaskKind::WslcRegistryLogin => "tasks.kind.wslc_registry_login",
            TaskKind::WslcRegistryLogout => "tasks.kind.wslc_registry_logout",
            TaskKind::EnableWslFeatures => "tasks.kind.enable_wsl_features",
            TaskKind::WslUpdate => "tasks.kind.wsl_update",
            TaskKind::OptimizeVhdCompact => "tasks.kind.optimize_vhd_compact",
            TaskKind::WorkloadAutoStart => "tasks.kind.workload_auto_start",
        },
        locale = locale
    )
}
pub fn state(state: TaskState) -> String {
    crate::tr!(match state {
        TaskState::Queued => "tasks.state.queued",
        TaskState::Running => "tasks.state.running",
        TaskState::Succeeded => "tasks.state.succeeded",
        TaskState::Failed => "tasks.state.failed",
        TaskState::Cancelled => "tasks.state.cancelled",
        TaskState::Interrupted => "tasks.state.interrupted",
        TaskState::RecoveryRequired => "tasks.state.recovery_required",
    })
}
pub fn target(target: &TaskTarget) -> String {
    match target {
        TaskTarget::Host => crate::tr!("common.host"),
        TaskTarget::WslDistro(name) | TaskTarget::WslcSession(name) => name.clone(),
        TaskTarget::WslcResource { session, id } => format!("{session} / {id}"),
    }
}
pub fn is_active(state: TaskState) -> bool {
    matches!(state, TaskState::Queued | TaskState::Running)
}
pub fn progress_value(progress: &TaskProgress) -> Option<f32> {
    fn percent(done: u64, total: u64) -> Option<f32> {
        (total > 0).then(|| (done as f64 / total as f64 * 100.).clamp(0., 100.) as f32)
    }
    match progress {
        TaskProgress::Indeterminate => None,
        TaskProgress::Determinate { completed, total } => percent(*completed, *total),
        TaskProgress::ByteStream {
            transferred_bytes,
            total_bytes,
        } => total_bytes.and_then(|total| percent(*transferred_bytes, total)),
        TaskProgress::Layered { layers } => percent(
            layers
                .iter()
                .filter(|l| l.state == LayerState::Complete)
                .count() as u64,
            layers.len() as u64,
        ),
    }
}
pub fn progress(progress: &TaskProgress) -> String {
    progress_in_locale(progress, &rust_i18n::locale())
}
fn progress_in_locale(progress: &TaskProgress, locale: &str) -> String {
    match progress {
        TaskProgress::Indeterminate => crate::tr!("tasks.progress.indeterminate", locale = locale),
        TaskProgress::Determinate { completed, total } => {
            crate::tr!(
                "tasks.progress.count",
                locale = locale,
                completed = completed,
                total = total
            )
        }
        TaskProgress::ByteStream {
            transferred_bytes,
            total_bytes,
        } => {
            let completed = bytes(*transferred_bytes);
            match total_bytes {
                Some(total) => crate::tr!(
                    "tasks.progress.count",
                    locale = locale,
                    completed = completed,
                    total = bytes(*total)
                ),
                None => crate::tr!(
                    "tasks.progress.bytes",
                    locale = locale,
                    completed = completed
                ),
            }
        }
        TaskProgress::Layered { layers } => crate::tr!(
            "tasks.progress.layers",
            locale = locale,
            completed = layers
                .iter()
                .filter(|l| l.state == LayerState::Complete)
                .count(),
            total = layers.len()
        ),
    }
}

pub fn summary(record: &wsldesktop_core::task::TaskRecord) -> String {
    summary_in_locale(record, &rust_i18n::locale())
}
pub fn summary_in_locale(record: &wsldesktop_core::task::TaskRecord, locale: &str) -> String {
    use wsldesktop_core::task::TaskOutcome;
    match &record.outcome {
        Some(TaskOutcome::WorkloadAutoStart {
            succeeded,
            failed,
            skipped,
        }) => crate::tr!(
            "desktop.workload_summary",
            locale = locale,
            succeeded = succeeded,
            failed = failed,
            skipped = skipped
        ),
        Some(TaskOutcome::DistroMigration {
            name,
            location,
            retained_source,
            retained_backups,
        }) => {
            let result = crate::tr!(
                "migration.outcome",
                locale = locale,
                name = name,
                path = location.display()
            );
            let source = if *retained_source {
                crate::tr!("migration.source_retained", locale = locale)
            } else {
                String::new()
            };
            let backups = if retained_backups.is_empty() {
                String::new()
            } else {
                crate::tr!(
                    "migration.backups_retained",
                    locale = locale,
                    paths = retained_backups
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            };
            [result, source, backups]
                .into_iter()
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        }
        Some(TaskOutcome::Install { name, location }) => crate::tr!(
            "wsl_install.outcome",
            locale = locale,
            name = name,
            path = location.display()
        ),
        Some(TaskOutcome::Export { archive }) => {
            crate::tr!(
                "tasks.outcome.export",
                locale = locale,
                path = archive.display()
            )
        }
        Some(TaskOutcome::Clone { name, location }) => crate::tr!(
            "tasks.outcome.clone",
            locale = locale,
            name = name,
            path = location.display()
        ),
        Some(TaskOutcome::DiskCompaction {
            before_bytes,
            after_bytes,
        }) => crate::tr!(
            "tasks.outcome.compaction",
            locale = locale,
            before = bytes(*before_bytes),
            after = bytes(*after_bytes),
            freed = bytes(before_bytes.saturating_sub(*after_bytes))
        ),
        None => progress_in_locale(&record.progress, locale),
    }
}
pub fn bytes(bytes: u64) -> String {
    let units = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024. && unit < units.len() - 1 {
        value /= 1024.;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", units[unit])
    }
}
pub fn timestamp(timestamp_ms: u64) -> String {
    i64::try_from(timestamp_ms)
        .ok()
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|ts| {
            ts.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| crate::tr!("common.not_available"))
}
