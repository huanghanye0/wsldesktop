use crate::{command::decode_output, invalid_id, is_not_found_domain_error, lock_unpoisoned};
mod configuration;
mod migration;
mod operation;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use wsldesktop_core::{
    configuration::{ConfigBackup, ConfigSnapshot, GuestConfigRequest},
    diagnostic::{CommandEngine, CommandOrigin},
    error::{DomainError, DomainResult, ErrorKind},
    migration::{MigrationBackup, MigrationUser, WslVersion},
    ports::{
        CancellationToken, CommandOutput, CommandRunner, CommandSpec, DiskMetadataPort,
        RegistryPort, WslAction, WslEnvironment, WslGateway, WslProgressSink, WslSnapshot,
    },
    wsl::{
        WslCapabilities, classify_environment, merge_discovery, parse_list, parse_status,
        parse_version,
    },
    wsl_install::{OnlineDistro, OnlinePackage},
};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{NativeDiskMetadata, NativeLxssRegistry};
#[cfg(windows)]
pub(crate) use windows::{system_directory, validate_host_path};

pub struct NativeWslGateway {
    runner: Arc<dyn CommandRunner>,
    registry: Arc<dyn RegistryPort>,
    disks: Arc<dyn DiskMetadataPort>,
    executable: PathBuf,
    legacy_alias_root: Option<PathBuf>,
    packages_root: Option<PathBuf>,
    online: Mutex<Option<Vec<OnlineDistro>>>,
}

impl NativeWslGateway {
    pub fn new(
        runner: Arc<dyn CommandRunner>,
        registry: Arc<dyn RegistryPort>,
        disks: Arc<dyn DiskMetadataPort>,
        executable: impl Into<PathBuf>,
    ) -> Self {
        Self {
            runner,
            registry,
            disks,
            executable: executable.into(),
            legacy_alias_root: None,
            packages_root: None,
            online: Mutex::new(None),
        }
    }
    pub fn with_legacy_alias_root(mut self, path: impl Into<PathBuf>) -> Self {
        self.legacy_alias_root = Some(path.into());
        self
    }
    pub fn with_packages_root(mut self, path: impl Into<PathBuf>) -> Self {
        self.packages_root = Some(path.into());
        self
    }
    #[cfg(windows)]
    pub fn system() -> DomainResult<Self> {
        Ok(Self::new(
            Arc::new(crate::command::Win32CommandRunner),
            Arc::new(NativeLxssRegistry),
            Arc::new(NativeDiskMetadata),
            windows::wsl_executable()?,
        ))
    }
    fn query(&self, args: &[&str]) -> DomainResult<CommandOutput> {
        self.runner.run(
            &CommandSpec::new(&self.executable).with_args(args.iter().copied()),
            &CancellationToken::default(),
        )
    }
    fn query_stdout(&self, args: &[&str]) -> Option<String> {
        self.query(args)
            .ok()
            .filter(|output| output.exit_code() == Some(0))
            .map(|output| decode_output(output.stdout()))
    }
}

impl WslGateway for NativeWslGateway {
    fn load_distro_config(&self, request: &GuestConfigRequest) -> DomainResult<ConfigSnapshot> {
        configuration::load(self, request)
    }
    fn save_distro_config(
        &self,
        request: &GuestConfigRequest,
        expected: &ConfigSnapshot,
        bytes: &[u8],
    ) -> DomainResult<ConfigSnapshot> {
        configuration::save(self, request, expected, bytes)
    }
    fn distro_config_backups(
        &self,
        request: &GuestConfigRequest,
    ) -> DomainResult<Vec<ConfigBackup>> {
        configuration::backups(request).list()
    }
    fn preview_distro_config_backup(
        &self,
        request: &GuestConfigRequest,
        backup: &ConfigBackup,
    ) -> DomainResult<ConfigSnapshot> {
        configuration::backups(request).preview(backup)
    }
    fn restore_distro_config(
        &self,
        request: &GuestConfigRequest,
        expected: &ConfigSnapshot,
        backup: &ConfigBackup,
    ) -> DomainResult<ConfigSnapshot> {
        configuration::restore(self, request, expected, backup)
    }
    fn inspect_migration_backup(
        &self,
        path: &Path,
        cancellation: &CancellationToken,
        sink: &dyn WslProgressSink,
    ) -> DomainResult<MigrationBackup> {
        migration::inspect_backup(path, cancellation, sink)
    }
    fn migration_user(
        &self,
        name: &str,
        cancellation: &CancellationToken,
        sink: &dyn WslProgressSink,
    ) -> DomainResult<MigrationUser> {
        migration::user(self, name, cancellation, sink)
    }
    fn migration_size(&self, name: &str) -> DomainResult<u64> {
        migration::size(self, name)
    }
    fn same_volume(&self, left: &Path, right: &Path) -> DomainResult<bool> {
        migration::same_volume(left, right)
    }
    fn cleanup_migration_source(&self, path: &Path) -> DomainResult<bool> {
        migration::cleanup_source(self, path)
    }
    fn cleanup_migration_backup(
        &self,
        backup: &MigrationBackup,
        cancellation: &CancellationToken,
        sink: &dyn WslProgressSink,
    ) -> DomainResult<()> {
        migration::cleanup_backup(self, backup, cancellation, sink)
    }
    fn refresh_online_distros(&self) -> DomainResult<Vec<OnlineDistro>> {
        *lock_unpoisoned(&self.online) = None;
        self.online_distros()
    }
    fn available_disk_space(&self, path: &Path) -> DomainResult<u64> {
        operation::available_disk_space(path)
    }
    fn online_distros(&self) -> DomainResult<Vec<OnlineDistro>> {
        let mut cache = lock_unpoisoned(&self.online);
        if let Some(distros) = &*cache {
            return Ok(distros.clone());
        }
        let command = CommandSpec::new(&self.executable)
            .with_args(["--list", "--online"])
            .with_timeout(Some(std::time::Duration::from_secs(15)));
        let output = self.runner.run(&command, &CancellationToken::default())?;
        if output.exit_code() != Some(0) {
            return Err(DomainError::new(ErrorKind::CommandFailed).with_diagnostic(
                crate::command::output_context(&command, &output, CommandEngine::Wsl),
            ));
        }
        let version = self
            .query_stdout(&["--version"])
            .as_deref()
            .and_then(parse_version);
        let mut distros =
            crate::wsl_online::fetch_catalog(WslCapabilities::from_version(version.as_deref()))?;
        let text = decode_output(output.stdout());
        let names: BTreeSet<_> = text
            .lines()
            .filter_map(|line| {
                line.trim_start_matches('\u{feff}')
                    .split_whitespace()
                    .next()
            })
            .map(str::to_ascii_lowercase)
            .collect();
        distros.retain(|distro| names.contains(&distro.name().to_ascii_lowercase()));
        *cache = Some(distros.clone());
        Ok(distros)
    }
    fn download_package(
        &self,
        package: &OnlinePackage,
        destination: &Path,
        cancellation: &CancellationToken,
        sink: &dyn WslProgressSink,
    ) -> DomainResult<()> {
        crate::wsl_online::download_package(package, destination, cancellation, sink)
    }
    fn discover(&self) -> DomainResult<WslSnapshot> {
        crate::command::with_default_command_origin(CommandOrigin::BackgroundProbe, || {
            let origin = crate::command::current_command_origin();
            let concurrent = self.runner.supports_concurrent_queries();
            let (registry, list_result) = if concurrent {
                std::thread::scope(|scope| {
                    let registry_task = scope.spawn(|| {
                        crate::command::with_optional_command_origin(origin, || {
                            self.registry.list_wsl_distros()
                        })
                    });
                    let list_result = self.query(&["--list", "--verbose"]);
                    Ok::<_, DomainError>((
                        registry_task.join().expect("registry probe thread")?,
                        list_result,
                    ))
                })?
            } else {
                (
                    self.registry.list_wsl_distros()?,
                    self.query(&["--list", "--verbose"]),
                )
            };
            let output = match list_result {
                Ok(output) => output,
                Err(error) if is_not_found_domain_error(&error) => {
                    return Ok(WslSnapshot::default());
                }
                Err(error) => return Err(error),
            };
            let stdout = decode_output(output.stdout());
            let stderr = decode_output(output.stderr());
            let environment = classify_environment(
                output.exit_code().unwrap_or(-1),
                &format!("{stdout}\n{stderr}"),
                registry.len(),
            );
            let rows = if environment == WslEnvironment::Ready && output.exit_code() == Some(0) {
                match parse_list(&stdout) {
                    Ok(rows) => rows,
                    Err(_) => {
                        return Ok(failed_snapshot(
                            &self.executable,
                            &output,
                            WslEnvironment::ServiceUnavailable,
                        ));
                    }
                }
            } else {
                Vec::new()
            };
            let mut snapshot = WslSnapshot::default();
            snapshot.environment = environment;
            if environment != WslEnvironment::Ready {
                snapshot.diagnostic =
                    failed_snapshot(&self.executable, &output, environment).diagnostic;
            }
            if environment == WslEnvironment::NotInstalled {
                return Ok(snapshot);
            }
            let disk_targets = registry
                .iter()
                .map(|entry| {
                    let path = if entry.wsl_version() == WslVersion::Wsl2 {
                        entry.disk_path()?
                    } else {
                        entry.base_path.clone()
                    };
                    Ok::<_, DomainError>((entry.id.clone(), path))
                })
                .collect::<DomainResult<Vec<_>>>()?;
            let ready = environment == WslEnvironment::Ready;
            let (version_out, status_out, disks) = if concurrent {
                std::thread::scope(|scope| {
                    let probe = |args: &'static [&'static str]| {
                        ready.then(|| {
                            scope.spawn(move || {
                                crate::command::with_optional_command_origin(origin, || {
                                    self.query_stdout(args)
                                })
                            })
                        })
                    };
                    let version_task = probe(&["--version"]);
                    let status_task = probe(&["--status"]);
                    let disk_tasks: Vec<_> = disk_targets
                        .iter()
                        .map(|(id, path)| {
                            scope.spawn(move || (id.clone(), self.disks.inspect(path)))
                        })
                        .collect();
                    (
                        version_task.and_then(|task| task.join().expect("version probe thread")),
                        status_task.and_then(|task| task.join().expect("status probe thread")),
                        disk_tasks
                            .into_iter()
                            .map(|task| task.join().expect("disk probe thread"))
                            .collect::<BTreeMap<_, _>>(),
                    )
                })
            } else {
                (
                    ready.then(|| self.query_stdout(&["--version"])).flatten(),
                    ready.then(|| self.query_stdout(&["--status"])).flatten(),
                    disk_targets
                        .into_iter()
                        .map(|(id, path)| (id, self.disks.inspect(&path)))
                        .collect(),
                )
            };
            snapshot.version = version_out.as_deref().and_then(parse_version);
            snapshot.default_version = status_out
                .as_deref()
                .and_then(|text| parse_status(text).default_version());
            snapshot.distros = merge_discovery(rows, &registry, &disks);
            Ok(snapshot)
        })
    }
    fn execute(&self, action: &WslAction, cancellation: &CancellationToken) -> DomainResult<()> {
        operation::execute(self, action, cancellation, &operation::NoProgress)
    }
    fn execute_with_progress(
        &self,
        action: &WslAction,
        cancellation: &CancellationToken,
        sink: &dyn WslProgressSink,
    ) -> DomainResult<()> {
        operation::execute(self, action, cancellation, sink)
    }
    fn allocated_bytes(&self, name: &str) -> DomainResult<Option<u64>> {
        let distro = self
            .registry
            .list_wsl_distros()?
            .into_iter()
            .find(|distro| distro.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| invalid_id(name))?;
        let observation = self.disks.inspect(&distro.disk_path()?);
        if observation.allocated_bytes.is_none()
            && let Some(error) = observation.error
        {
            return Err(error);
        }
        Ok(observation.allocated_bytes)
    }
    fn validate_clone_destination(&self, name: &str, path: &Path) -> DomainResult<()> {
        operation::validate_destination(self, name, path)
    }
    fn start_keepalive(
        &self,
        name: &str,
        cancellation: &CancellationToken,
    ) -> DomainResult<Box<dyn Send>> {
        self.execute(&WslAction::Start(name.into()), cancellation)?;
        self.runner.start_background(
            &CommandSpec::new(&self.executable)
                .with_args([
                    "--distribution",
                    name,
                    "--exec",
                    "/bin/sh",
                    "-c",
                    "read -r wsldesktop_keepalive",
                ])
                .with_open_stdin()
                .with_timeout(None),
            cancellation,
        )
    }
}

fn failed_snapshot(
    executable: &Path,
    output: &CommandOutput,
    environment: WslEnvironment,
) -> WslSnapshot {
    let command = CommandSpec::new(executable).with_args(["--list", "--verbose"]);
    let context = crate::command::output_context(&command, output, CommandEngine::Wsl);
    let mut snapshot = WslSnapshot::default();
    snapshot.environment = environment;
    snapshot.diagnostic = Some(
        DomainError::new(if environment == WslEnvironment::NotInstalled {
            ErrorKind::WslNotInstalled
        } else {
            ErrorKind::WslServiceUnavailable
        })
        .with_diagnostic(context),
    );
    snapshot
}
