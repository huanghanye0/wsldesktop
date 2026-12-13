use super::migration_workflow::{ExecutionMode, execute, transaction};
use crate::{
    coordinator::{AppCoordinator, WorkerMessage},
    features::tasks::worker::{TaskJob, TaskReporter},
    io::{catch_domain, send_io},
    services::AppServices,
};
use gpui_kit::Context;
use std::{
    fs::OpenOptions,
    path::{Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use wsldesktop_core::{
    app_data_dir::AppDataDir,
    error::{DomainError, DomainResult, ErrorKind, IoOperation},
    migration::{MigrationEngine, WslVersion},
    ports::{
        CancellationToken, DistroState, ElevatedAction, HostIntegration, LegacyCompactionSupport,
        TerminalTarget, WslAction, WslDistro, WslEnvironment, WslGateway, WslSnapshot,
    },
    resource_lock::ResourceLock,
    settings::TerminalProfile,
    task::{TaskId, TaskKind, TaskOutcome, TaskProgress, TaskTarget},
    task_engine::TaskRequest,
    wsl::WslCapabilities,
    wsl_install::{
        InstallOptions, OnlineDistro, OnlinePackage, SpacePreflight, import_action_with_options,
    },
    wsl_lifecycle::{
        DistroCommand, ExportFormat, WslConfirmation, authorize_command, clone_metadata_flags,
        default_export_format, validate_distro_name, validate_export_destination,
    },
};

enum KeepaliveScope {
    None,
    One(String),
    All,
}

impl AppCoordinator {
    pub fn install_online_wsl(
        &mut self,
        distro: OnlineDistro,
        name: String,
        location: PathBuf,
        version: WslVersion,
        cx: &mut Context<Self>,
    ) -> DomainResult<TaskId> {
        self.install_online_wsl_with_options(
            distro,
            name,
            location,
            version,
            InstallOptions::default(),
            cx,
        )
    }

    pub fn install_online_wsl_with_options(
        &mut self,
        distro: OnlineDistro,
        name: String,
        location: PathBuf,
        version: WslVersion,
        options: InstallOptions,
        cx: &mut Context<Self>,
    ) -> DomainResult<TaskId> {
        let is_legacy = matches!(distro.package(), OnlinePackage::Legacy { .. });
        if options.is_in_place() || options.vhd_size_gib().is_some() && is_legacy {
            return Err(unsupported());
        }
        validate_distro_name(&name)?;
        let services = cx.global::<AppServices>();
        let (gateway, data_dir) = (services.wsl().clone(), services.data_dir().clone());
        let request = distro_task(TaskKind::WslInstall, &name)
            .with_locks([ResourceLock::WslDistroExclusive(distro.name().into())]);
        let target = InstallSpec {
            name,
            location,
            version,
            options,
        };
        let job = TaskJob::new(move |reporter| {
            run_online_install(gateway.as_ref(), &data_dir, &distro, target, &reporter)
        });
        self.submit(request, job, cx)
    }

    pub fn import_wsl(
        &mut self,
        name: String,
        location: PathBuf,
        archive: PathBuf,
        version: WslVersion,
        cx: &mut Context<Self>,
    ) -> DomainResult<TaskId> {
        self.import_wsl_with_options(
            name,
            location,
            archive,
            version,
            InstallOptions::default(),
            cx,
        )
    }

    pub fn import_wsl_with_options(
        &mut self,
        name: String,
        location: PathBuf,
        archive: PathBuf,
        version: WslVersion,
        options: InstallOptions,
        cx: &mut Context<Self>,
    ) -> DomainResult<TaskId> {
        validate_distro_name(&name)?;
        let gateway = cx.global::<AppServices>().wsl().clone();
        let request = distro_task(TaskKind::WslImport, &name);
        let job = TaskJob::new(move |reporter| {
            let snapshot = ready_snapshot(gateway.as_ref())?;
            if options.is_in_place() {
                gateway.validate_in_place_destination(&name, &archive)?;
            } else {
                gateway.validate_clone_destination(&name, &location)?;
            }
            let action = import_action_with_options(
                &name,
                &location,
                &archive,
                version,
                capabilities(&snapshot),
                options,
            )?;
            reporter.progress(TaskProgress::Indeterminate)?;
            run_action(gateway.as_ref(), &action, &reporter)?;
            reporter.progress(TaskProgress::Determinate {
                completed: 1,
                total: 1,
            })?;
            reporter.outcome(TaskOutcome::Install { name, location })
        });
        self.submit(request, job, cx)
    }

    fn spawn_instant_wsl(
        &mut self,
        target: Option<String>,
        kind: TaskKind,
        lock: ResourceLock,
        keepalive: KeepaliveScope,
        cx: &mut Context<Self>,
        work: impl FnOnce(Box<dyn Send>) -> DomainResult<Option<Box<dyn Send>>> + Send + 'static,
    ) -> DomainResult<()> {
        let guard = cx
            .global::<AppServices>()
            .locks()
            .try_acquire(TaskId::new(0), kind, [lock])?;
        let held: Box<dyn Send> = match keepalive {
            KeepaliveScope::None => Box::new(()),
            KeepaliveScope::One(name) => {
                Box::new(cx.global_mut::<AppServices>().take_keepalive(&name))
            }
            KeepaliveScope::All => Box::new(cx.global_mut::<AppServices>().take_all_keepalive()),
        };
        self.stores()
            .wsl()
            .update(cx, |store, cx| store.begin_action(target.as_deref(), cx));
        send_io(&self.worker_sender(), move || {
            WorkerMessage::WslInstantFinished(target, catch_domain(|| work(held)), guard)
        });
        Ok(())
    }

    pub fn instant_wsl(
        &mut self,
        expected: WslDistro,
        command: DistroCommand,
        confirmation: WslConfirmation,
        cx: &mut Context<Self>,
    ) -> DomainResult<()> {
        authorize_command(&expected, command, &confirmation)?;
        if matches!(
            command,
            DistroCommand::Export | DistroCommand::Clone | DistroCommand::Compact
        ) {
            return Err(unsupported());
        }
        let kind = match command {
            DistroCommand::Stop | DistroCommand::Restart => TaskKind::WslStop,
            DistroCommand::Unregister => TaskKind::WslUnregister,
            _ => TaskKind::WslStart,
        };
        let keepalive = match command {
            DistroCommand::Stop | DistroCommand::Restart | DistroCommand::Unregister => {
                KeepaliveScope::One(expected.name.clone())
            }
            _ => KeepaliveScope::None,
        };
        let services = cx.global::<AppServices>();
        let (gateway, host) = (services.wsl().clone(), services.host().clone());
        let profile = self
            .stores()
            .settings()
            .read(cx)
            .preferences()
            .terminal_profile
            .clone();
        let sender = self.worker_sender();
        let name = expected.name.clone();
        self.spawn_instant_wsl(
            Some(name.clone()),
            kind,
            ResourceLock::WslDistroExclusive(name),
            keepalive,
            cx,
            move |held| {
                let (_, distro) =
                    fresh_authorized_distro(gateway.as_ref(), &expected, command, &confirmation)?;
                drop(held);
                run_instant_command(
                    gateway.as_ref(),
                    host.as_ref(),
                    distro,
                    command,
                    &profile,
                    &sender,
                )
            },
        )
    }

    pub fn shutdown_wsl(
        &mut self,
        confirmation: WslConfirmation,
        cx: &mut Context<Self>,
    ) -> DomainResult<()> {
        authorize_shutdown(self.stores().wsl().read(cx).snapshot(), &confirmation)?;
        let gateway = cx.global::<AppServices>().wsl().clone();
        self.spawn_instant_wsl(
            None,
            TaskKind::WslShutdown,
            ResourceLock::WslGlobalExclusive,
            KeepaliveScope::All,
            cx,
            move |held| {
                authorize_shutdown(&gateway.discover()?, &confirmation)?;
                drop(held);
                gateway
                    .execute(&WslAction::Shutdown, &CancellationToken::default())
                    .map(|_| None)
            },
        )
    }

    pub fn export_wsl(
        &mut self,
        expected: WslDistro,
        archive: PathBuf,
        format: ExportFormat,
        confirmation: WslConfirmation,
        cx: &mut Context<Self>,
    ) -> DomainResult<TaskId> {
        authorize_command(&expected, DistroCommand::Export, &confirmation)?;
        let gateway = cx.global::<AppServices>().wsl().clone();
        let request = distro_task(TaskKind::WslExport, &expected.name);
        let job = TaskJob::new(move |reporter| {
            let (snapshot, distro) = fresh_authorized_distro(
                gateway.as_ref(),
                &expected,
                DistroCommand::Export,
                &confirmation,
            )?;
            validate_export_destination(&archive, &snapshot.distros)?;
            if format == ExportFormat::Vhd
                && default_export_format(distro.version, capabilities(&snapshot))
                    != ExportFormat::Vhd
            {
                return Err(unsupported());
            }
            stop_running(gateway.as_ref(), &distro, &reporter)?;
            let action = WslAction::ExportFormatted {
                name: distro.name,
                archive: archive.clone(),
                format,
            };
            run_action(gateway.as_ref(), &action, &reporter)?;
            reporter.outcome(TaskOutcome::Export { archive })
        });
        self.submit(request, job, cx)
    }

    pub fn clone_wsl(
        &mut self,
        expected: WslDistro,
        name: String,
        location: PathBuf,
        confirmation: WslConfirmation,
        cx: &mut Context<Self>,
    ) -> DomainResult<TaskId> {
        authorize_command(&expected, DistroCommand::Clone, &confirmation)?;
        validate_distro_name(&name)?;
        let services = cx.global::<AppServices>();
        let gateway = services.wsl().clone();
        let temporary_dir = services.data_dir().path().join("clone-tmp");
        let request = distro_task(TaskKind::WslClone, &expected.name)
            .with_locks([ResourceLock::WslDistroExclusive(name.clone())]);
        let job = TaskJob::new(move |reporter| {
            run_clone(
                gateway.as_ref(),
                &temporary_dir,
                &expected,
                name,
                location,
                &confirmation,
                &reporter,
            )
        });
        self.submit(request, job, cx)
    }

    pub fn compact_wsl(
        &mut self,
        expected: WslDistro,
        native: bool,
        confirmation: WslConfirmation,
        cx: &mut Context<Self>,
    ) -> DomainResult<TaskId> {
        authorize_command(&expected, DistroCommand::Compact, &confirmation)?;
        if !native {
            authorize_shutdown(self.stores().wsl().read(cx).snapshot(), &confirmation)?;
        }
        let services = cx.global::<AppServices>();
        let (gateway, host) = (services.wsl().clone(), services.host().clone());
        let keepalive = cx
            .global_mut::<AppServices>()
            .take_keepalive(&expected.name);
        let kind = if native {
            TaskKind::DiskCompaction
        } else {
            TaskKind::OptimizeVhdCompact
        };
        let request = distro_task(kind, &expected.name)
            .with_locks([ResourceLock::WslDistroExclusive(expected.name.clone())]);
        let job = TaskJob::new(move |reporter| {
            drop(keepalive);
            run_compact(gateway, host, &expected, native, &confirmation, &reporter)
        });
        self.submit(request, job, cx)
    }

    pub fn elevate_wsl(
        &mut self,
        action: ElevatedAction,
        cx: &mut Context<Self>,
    ) -> DomainResult<TaskId> {
        let kind = match action {
            ElevatedAction::EnableWslFeatures => TaskKind::EnableWslFeatures,
            ElevatedAction::WslUpdate => TaskKind::WslUpdate,
            _ => return Err(unsupported()),
        };
        let host = cx.global::<AppServices>().host().clone();
        let job = TaskJob::new(move |reporter| elevate(host.as_ref(), &action, &reporter));
        self.submit(TaskRequest::new(kind, TaskTarget::Host), job, cx)
    }
}

struct InstallSpec {
    name: String,
    location: PathBuf,
    version: WslVersion,
    options: InstallOptions,
}

fn run_online_install(
    gateway: &dyn WslGateway,
    data_dir: &AppDataDir,
    distro: &OnlineDistro,
    spec: InstallSpec,
    reporter: &TaskReporter,
) -> DomainResult<()> {
    let InstallSpec {
        name,
        location,
        version,
        options,
    } = spec;
    let snapshot = ready_snapshot(gateway)?;
    let caps = capabilities(&snapshot);
    let is_legacy = matches!(distro.package(), OnlinePackage::Legacy { .. });
    if is_legacy
        && snapshot
            .distros
            .iter()
            .any(|d| d.name.eq_ignore_ascii_case(distro.name()))
    {
        return Err(invalid_id(distro.name()));
    }
    gateway.validate_clone_destination(&name, &location)?;
    SpacePreflight::online().check(gateway.available_disk_space(&location)?)?;
    let temp_dir = data_dir.path().join("install-tmp");
    let package = TempArtifact::package(&temp_dir, reporter.id(), distro.package().extension())?;
    gateway.download_package(
        distro.package(),
        &package.path,
        reporter.cancellation(),
        reporter,
    )?;
    gateway.validate_clone_destination(&name, &location)?;
    reporter.enter_non_interruptible()?;
    reporter.progress(TaskProgress::Indeterminate)?;
    if let OnlinePackage::Legacy { family, .. } = distro.package() {
        let init = WslAction::InitializeLegacyPackage {
            source_name: distro.name().into(),
            family: family.clone(),
            archive: package.path.clone(),
        };
        run_action(gateway, &init, reporter)?;
        migrate_legacy_install(
            gateway,
            data_dir,
            distro.name(),
            &name,
            &location,
            version,
            reporter,
        )?;
    } else {
        let action =
            import_action_with_options(&name, &location, &package.path, version, caps, options)?;
        run_action(gateway, &action, reporter)?;
    }
    reporter.outcome(TaskOutcome::Install { name, location })
}

fn run_instant_command(
    gateway: &dyn WslGateway,
    host: &dyn HostIntegration,
    distro: WslDistro,
    command: DistroCommand,
    profile: &TerminalProfile,
    sender: &async_channel::Sender<WorkerMessage>,
) -> DomainResult<Option<Box<dyn Send>>> {
    let cancel = CancellationToken::default();
    match command {
        DistroCommand::Terminal => {
            let target = TerminalTarget::WslDistro(distro.name);
            if *profile == TerminalProfile::Integrated {
                let _ = sender.send_blocking(WorkerMessage::OpenIntegratedTerminal(target));
            } else {
                host.open_terminal(&target, profile)?;
            }
        }
        DistroCommand::Start => return gateway.start_keepalive(&distro.name, &cancel).map(Some),
        DistroCommand::Restart => {
            gateway.execute(&WslAction::Stop(distro.name.clone()), &cancel)?;
            return gateway.start_keepalive(&distro.name, &cancel).map(Some);
        }
        DistroCommand::Stop => gateway.execute(&WslAction::Stop(distro.name), &cancel)?,
        DistroCommand::SetDefault => {
            gateway.execute(&WslAction::SetDefault(distro.name), &cancel)?
        }
        DistroCommand::Unregister => {
            gateway.execute(&WslAction::Unregister(distro.name), &cancel)?
        }
        DistroCommand::OpenInstallFolder => {
            let path = distro.base_path.as_deref().ok_or_else(unsupported)?;
            validate_export_destination(path, &[])?;
            host.open_path(path)?;
        }
        DistroCommand::OpenGuestFiles => {
            host.open_path(&PathBuf::from(format!(r"\\wsl.localhost\{}", distro.name)))?;
        }
        _ => return Err(unsupported()),
    }
    Ok(None)
}

fn run_clone(
    gateway: &dyn WslGateway,
    temporary_dir: &Path,
    expected: &WslDistro,
    name: String,
    location: PathBuf,
    confirmation: &WslConfirmation,
    reporter: &TaskReporter,
) -> DomainResult<()> {
    let (snapshot, source) =
        fresh_authorized_distro(gateway, expected, DistroCommand::Clone, confirmation)?;
    gateway.validate_clone_destination(&name, &location)?;
    let format = default_export_format(source.version, capabilities(&snapshot));
    let temporary = TempArtifact::archive(temporary_dir, reporter.id(), format)?;
    let run = |action: WslAction| run_action(gateway, &action, reporter);
    let result = (|| {
        stop_running(gateway, &source, reporter)?;
        run(WslAction::ExportFormatted {
            name: source.name.clone(),
            archive: temporary.path.clone(),
            format,
        })?;
        gateway.validate_clone_destination(&name, &location)?;
        reporter.enter_non_interruptible()?;
        run(WslAction::Import {
            name: name.clone(),
            location: location.clone(),
            archive: temporary.path.clone(),
            version: source.version,
        })?;
        run(WslAction::RestoreCloneMetadata {
            name: name.clone(),
            default_uid: source.default_uid,
            flags: clone_metadata_flags(source.flags),
        })?;
        reporter.outcome(TaskOutcome::Clone { name, location })
    })();
    temporary.remove()?;
    result
}

fn run_compact(
    gateway: Arc<dyn WslGateway>,
    host: Arc<dyn HostIntegration>,
    expected: &WslDistro,
    native: bool,
    confirmation: &WslConfirmation,
    reporter: &TaskReporter,
) -> DomainResult<()> {
    let (snapshot, distro) = fresh_distro(gateway.as_ref(), expected, DistroCommand::Compact)?;
    let caps = capabilities(&snapshot);
    if native != caps.has_native_compact() {
        return Err(unsupported());
    }
    authorize_command(&distro, DistroCommand::Compact, confirmation)?;
    if !native {
        authorize_shutdown(&snapshot, confirmation)?;
        if host.legacy_compaction_support()? != LegacyCompactionSupport::Available {
            return Err(unsupported());
        }
    }
    stop_running(gateway.as_ref(), &distro, reporter)?;
    let allocated = |name: &str| gateway.allocated_bytes(name)?.ok_or_else(unsupported);
    let before_bytes = allocated(&distro.name)?;
    let (mut sparse_disabled, mut idle_vm_shutdown) = (false, false);
    let set_sparse = |enabled, allow_unsafe| WslAction::SetSparse {
        name: distro.name.clone(),
        enabled,
        allow_unsafe,
    };
    let result = catch_domain(|| {
        if distro.is_sparse {
            let disable = set_sparse(false, false);
            execute_releasing_idle_vm(
                gateway.as_ref(),
                &distro.name,
                &disable,
                &mut idle_vm_shutdown,
                reporter,
            )?;
            sparse_disabled = true;
        }
        if native {
            let action = WslAction::Compact(distro.name.clone());
            execute_releasing_idle_vm(
                gateway.as_ref(),
                &distro.name,
                &action,
                &mut idle_vm_shutdown,
                reporter,
            )
        } else {
            run_action(gateway.as_ref(), &WslAction::Shutdown, reporter)?;
            let vhdx_path = distro.disk_path.clone().ok_or_else(unsupported)?;
            elevate(
                host.as_ref(),
                &ElevatedAction::OptimizeVhdCompact { vhdx_path },
                reporter,
            )
        }
    });
    if sparse_disabled
        && let Err(error) = gateway.execute_with_progress(
            &set_sparse(true, caps.requires_sparse_allow_unsafe()),
            &CancellationToken::default(),
            reporter,
        )
    {
        let mut restore_error = DomainError::new(ErrorKind::SparseRestoreFailed {
            distro: distro.name.clone(),
        });
        if let Some(diagnostic) = error.diagnostic() {
            reporter.log(&format!("{diagnostic:?}"))?;
            restore_error = restore_error.with_diagnostic(diagnostic.clone());
        }
        return Err(restore_error);
    }
    result?;
    reporter.outcome(TaskOutcome::DiskCompaction {
        before_bytes,
        after_bytes: allocated(&distro.name)?,
    })
}

fn migrate_legacy_install(
    gateway: &dyn WslGateway,
    data_dir: &AppDataDir,
    source_name: &str,
    name: &str,
    location: &Path,
    version: WslVersion,
    reporter: &TaskReporter,
) -> DomainResult<()> {
    let snapshot = gateway.discover()?;
    let source = snapshot
        .distros
        .iter()
        .find(|d| d.name.eq_ignore_ascii_case(source_name))
        .filter(|d| !d.is_managed && !d.is_orphaned)
        .ok_or_else(|| invalid_id(source_name))?;
    let caps = capabilities(&snapshot);
    let engine = if name == source_name && version == source.version {
        MigrationEngine::select(source.version, caps)
    } else {
        MigrationEngine::ExportImport
    };
    let mut tx = transaction(source, location, engine)?;
    tx.target_name = Some(name.into());
    tx.target_version = Some(version);
    if engine == MigrationEngine::ExportImport {
        let parent = location.parent().ok_or_else(|| {
            DomainError::new(ErrorKind::InvalidPath {
                path: location.into(),
            })
        })?;
        tx.staging_archive = Some(staging_archive_path(
            parent,
            tx.id.as_str(),
            source.version,
            caps,
        ));
    }
    execute(gateway, data_dir, tx, ExecutionMode::Fresh, reporter)
}

pub(super) fn capabilities(snapshot: &WslSnapshot) -> WslCapabilities {
    WslCapabilities::from_version(snapshot.version.as_deref())
}

pub(super) fn staging_archive_path(
    base: &Path,
    id: &str,
    version: WslVersion,
    caps: WslCapabilities,
) -> PathBuf {
    let format = default_export_format(version, caps);
    base.join(format!(".wsldesktop-{id}"))
        .join(format!("backup.{}", format.extension()))
}

pub(super) fn ready_snapshot(gateway: &dyn WslGateway) -> DomainResult<WslSnapshot> {
    let snapshot = gateway.discover()?;
    if snapshot.environment != WslEnvironment::Ready {
        return Err(DomainError::new(ErrorKind::WslServiceUnavailable));
    }
    Ok(snapshot)
}

pub(super) fn run_action(
    gateway: &dyn WslGateway,
    action: &WslAction,
    reporter: &TaskReporter,
) -> DomainResult<()> {
    gateway.execute_with_progress(action, reporter.cancellation(), reporter)
}

pub(super) fn nonce() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}

pub(super) fn same_install_path(left: &Path, right: &Path) -> bool {
    let normalize = |path: &Path| {
        path.to_string_lossy()
            .replace('/', "\\")
            .trim_start_matches(r"\\?\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    normalize(left) == normalize(right)
}

pub(super) fn io_error(path: &Path, operation: IoOperation, error: &std::io::Error) -> DomainError {
    DomainError::new(ErrorKind::IoFailure {
        operation,
        path: path.into(),
        code: error.raw_os_error(),
    })
}

pub(super) fn distro_task(kind: TaskKind, name: &str) -> TaskRequest {
    TaskRequest::new(kind, TaskTarget::WslDistro(name.into()))
}

fn unsupported() -> DomainError {
    DomainError::new(ErrorKind::UnsupportedCapability)
}

fn invalid_id(value: impl Into<String>) -> DomainError {
    DomainError::new(ErrorKind::InvalidIdentifier {
        value: value.into(),
    })
}

fn execute_releasing_idle_vm(
    gateway: &dyn WslGateway,
    distro_name: &str,
    action: &WslAction,
    idle_vm_shutdown: &mut bool,
    reporter: &TaskReporter,
) -> DomainResult<()> {
    match run_action(gateway, action, reporter) {
        Ok(()) => Ok(()),
        Err(error) if !*idle_vm_shutdown && is_vhd_sharing_violation(&error) => {
            let other_running = gateway.discover().map_or(true, |s| {
                s.distros.iter().any(|e| {
                    !e.name.eq_ignore_ascii_case(distro_name) && e.state == DistroState::Running
                })
            });
            if other_running {
                return Err(error);
            }
            *idle_vm_shutdown = true;
            // After terminating the target distro, an idle WSL 2 VM (e.g. with vmIdleTimeout=-1)
            // may still keep its VHDX handle open until `wsl --shutdown` tears down the empty VM.
            run_action(gateway, &WslAction::Shutdown, reporter)?;
            run_action(gateway, action, reporter)
        }
        Err(error) => Err(error),
    }
}

fn is_vhd_sharing_violation(error: &DomainError) -> bool {
    error.diagnostic().is_some_and(|d| {
        d.stdout().contains("ERROR_SHARING_VIOLATION")
            || d.stderr().contains("ERROR_SHARING_VIOLATION")
            || d.raw_summary()
                .is_some_and(|s| s.contains("ERROR_SHARING_VIOLATION"))
    })
}

fn fresh_distro(
    gateway: &dyn WslGateway,
    expected: &WslDistro,
    command: DistroCommand,
) -> DomainResult<(WslSnapshot, WslDistro)> {
    let snapshot = gateway.discover()?;
    if snapshot.environment != WslEnvironment::Ready && command != DistroCommand::OpenInstallFolder
    {
        return Err(DomainError::new(
            if snapshot.environment == WslEnvironment::NotInstalled {
                ErrorKind::WslNotInstalled
            } else {
                ErrorKind::WslServiceUnavailable
            },
        ));
    }
    let distro = snapshot
        .distros
        .iter()
        .find(|d| {
            d.name == expected.name
                && d.registry_id == expected.registry_id
                && d.version == expected.version
        })
        .cloned()
        .ok_or_else(|| invalid_id(expected.name.clone()))?;
    Ok((snapshot, distro))
}

fn fresh_authorized_distro(
    gateway: &dyn WslGateway,
    expected: &WslDistro,
    command: DistroCommand,
    confirmation: &WslConfirmation,
) -> DomainResult<(WslSnapshot, WslDistro)> {
    let (snapshot, distro) = fresh_distro(gateway, expected, command)?;
    authorize_command(&distro, command, confirmation)?;
    Ok((snapshot, distro))
}

fn authorize_shutdown(snapshot: &WslSnapshot, confirmation: &WslConfirmation) -> DomainResult<()> {
    if snapshot.environment != WslEnvironment::Ready {
        return Err(DomainError::new(ErrorKind::WslServiceUnavailable));
    }
    if snapshot
        .distros
        .iter()
        .any(|d| d.state == DistroState::Running)
        && !confirmation.is_interruption_allowed()
    {
        return Err(DomainError::new(ErrorKind::ConfirmationRequired));
    }
    Ok(())
}

fn stop_running(
    gateway: &dyn WslGateway,
    distro: &WslDistro,
    reporter: &TaskReporter,
) -> DomainResult<()> {
    if distro.state == DistroState::Running {
        run_action(gateway, &WslAction::Stop(distro.name.clone()), reporter)?;
    }
    Ok(())
}

fn elevate(
    host: &dyn HostIntegration,
    action: &ElevatedAction,
    reporter: &TaskReporter,
) -> DomainResult<()> {
    let outcome = host.elevate(action)?;
    for diagnostic in outcome.logs() {
        reporter.log(&format!("{diagnostic:?}"))?;
    }
    outcome.into_result()
}

struct TempArtifact {
    path: PathBuf,
    directory: Option<PathBuf>,
}

impl TempArtifact {
    fn ensure_dir(path: &Path) -> DomainResult<()> {
        std::fs::create_dir_all(path).map_err(|e| io_error(path, IoOperation::CreateDirectory, &e))
    }

    fn package(parent: &Path, id: TaskId, extension: &str) -> DomainResult<Self> {
        Self::ensure_dir(parent)?;
        let directory = parent.join(format!("{}-{}", id.value(), nonce()));
        std::fs::create_dir(&directory)
            .map_err(|e| io_error(&directory, IoOperation::CreateDirectory, &e))?;
        Ok(Self {
            path: directory.join(format!("package.{extension}")),
            directory: Some(directory),
        })
    }

    fn archive(directory: &Path, id: TaskId, format: ExportFormat) -> DomainResult<Self> {
        Self::ensure_dir(directory)?;
        let path = directory.join(format!("{}-{}.{}", id.value(), nonce(), format.extension()));
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|e| io_error(&path, IoOperation::Write, &e))?;
        Ok(Self {
            path,
            directory: None,
        })
    }

    fn remove(self) -> DomainResult<()> {
        std::fs::remove_file(&self.path).map_err(|e| io_error(&self.path, IoOperation::Write, &e))
    }
}

impl Drop for TempArtifact {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        if let Some(directory) = &self.directory {
            let _ = std::fs::remove_dir(directory);
        }
    }
}
