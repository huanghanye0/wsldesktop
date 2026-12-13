use crate::{check_cancelled, invalid_id, unsupported};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use wsldesktop_core::{
    diagnostic::{CommandEngine, CommandOrigin},
    error::{DomainError, DomainResult, ErrorKind},
    ports::{
        CancellationToken, CommandOutput, CommandRunner, CommandSpec, WslcAction, WslcEnvironment,
        WslcGateway, WslcResource, WslcSnapshot,
    },
    resource_lock::WslcResourceKind,
    wslc::{
        ImageTransfer, TransferProgressSink, WslcFailure, WslcStats, WslcStreamRequest,
        WslcStreamSink, classify_failure,
        credentials::RegistryCredential,
        is_supported_version, parse_info, parse_inspect, parse_resources, parse_stats,
        parse_version,
        resources::{ImageSearchResult, ResourceOperation},
        run::{RunContainerOptions, RunMode},
    },
};

mod credentials;
mod image_search;
mod image_transfer;
mod resource;
mod stream;
#[cfg(windows)]
mod windows;

const QUERY_TIMEOUT: Duration = Duration::from_secs(10);
const ACTION_TIMEOUT: Duration = Duration::from_secs(60);

pub struct NativeWslcGateway {
    runner: Arc<dyn CommandRunner>,
    executable: Option<PathBuf>,
    user: String,
    creator_access: Arc<dyn Fn(u32) -> bool + Send + Sync>,
    local_app_data: Option<PathBuf>,
}

impl NativeWslcGateway {
    #[cfg(windows)]
    pub fn system() -> DomainResult<Self> {
        let user = windows::current_user()?;
        let path = std::env::var_os("PATH");
        let program_files = std::env::var_os("ProgramFiles").map(PathBuf::from);
        Ok(Self::new(
            Arc::new(crate::command::Win32CommandRunner),
            Self::locate_executable(path.as_deref(), program_files.as_deref()),
            user,
        )
        .with_creator_access(windows::creator_has_access)
        .with_local_app_data(PathBuf::from(
            std::env::var_os("LOCALAPPDATA")
                .ok_or_else(|| DomainError::new(ErrorKind::PermissionDenied))?,
        )))
    }
    pub fn new(
        runner: Arc<dyn CommandRunner>,
        executable: Option<PathBuf>,
        user: impl Into<String>,
    ) -> Self {
        Self {
            runner,
            executable,
            user: user.into(),
            creator_access: Arc::new(|_| false),
            local_app_data: None,
        }
    }
    pub fn with_creator_access(
        mut self,
        access: impl Fn(u32) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.creator_access = Arc::new(access);
        self
    }
    pub fn with_local_app_data(mut self, path: impl Into<PathBuf>) -> Self {
        self.local_app_data = Some(path.into());
        self
    }
    pub fn locate_executable(
        path: Option<&std::ffi::OsStr>,
        program_files: Option<&Path>,
    ) -> Option<PathBuf> {
        path.into_iter()
            .flat_map(std::env::split_paths)
            .map(|directory| directory.join("wslc.exe"))
            .chain(program_files.map(|directory| directory.join("WSL").join("wslc.exe")))
            .find(|candidate| candidate.is_file())
    }
    fn command(
        &self,
        args: impl IntoIterator<Item = impl Into<std::ffi::OsString>>,
    ) -> DomainResult<CommandSpec> {
        let executable = self
            .executable
            .as_ref()
            .ok_or_else(|| DomainError::new(ErrorKind::WslcNotInstalled))?;
        Ok(CommandSpec::new(executable).with_args(args))
    }
    fn query(
        &self,
        args: &[&str],
        cancellation: &CancellationToken,
        timeout: Duration,
    ) -> DomainResult<CommandOutput> {
        self.run_query(
            self.command(args.iter().copied())?
                .with_timeout(Some(timeout)),
            cancellation,
        )
    }
    fn session_query(
        &self,
        session: &str,
        suffix: &[&str],
        cancellation: &CancellationToken,
        timeout: Duration,
    ) -> DomainResult<CommandOutput> {
        let mut args = Vec::with_capacity(suffix.len() + 2);
        args.extend(["--session", session]);
        args.extend_from_slice(suffix);
        self.query(&args, cancellation, timeout)
    }
    fn run_query(
        &self,
        command: CommandSpec,
        cancellation: &CancellationToken,
    ) -> DomainResult<CommandOutput> {
        let output = self.runner.run(&command, cancellation)?;
        let context = crate::command::output_context(&command, &output, CommandEngine::Wslc);
        if output.exit_code() != Some(0) {
            let kind = classify_failure(&String::from_utf8_lossy(output.stderr()))
                .map_or(ErrorKind::CommandFailed, WslcFailure::error_kind);
            return Err(DomainError::new(kind).with_diagnostic(context));
        }
        Ok(output)
    }
    fn require_session(&self, name: &str) -> DomainResult<()> {
        validate_argument(name)?;
        let snapshot = self.discover()?;
        if let Some(error) = snapshot.diagnostic {
            return Err(error);
        }
        match snapshot
            .sessions
            .iter()
            .find(|session| session.id.eq_ignore_ascii_case(name) && session.is_active)
        {
            Some(session) if session.is_accessible => Ok(()),
            Some(_) => Err(DomainError::new(ErrorKind::PermissionDenied)),
            None => Err(invalid_id(name)),
        }
    }
    fn resources(&self, session: &str, kind: WslcResourceKind) -> DomainResult<Vec<WslcResource>> {
        let suffix: &[&str] = match kind {
            WslcResourceKind::Container => &["list", "--all", "--no-trunc", "--format", "json"],
            WslcResourceKind::Image => &[
                "images",
                "--all",
                "--digests",
                "--no-trunc",
                "--verbose",
                "--format",
                "json",
            ],
            WslcResourceKind::Volume => &["volume", "list", "--format", "json"],
            WslcResourceKind::Network => &["network", "list", "--no-trunc", "--format", "json"],
            WslcResourceKind::Registry => return unsupported(),
        };
        let output = self.session_query(
            session,
            suffix,
            &CancellationToken::default(),
            QUERY_TIMEOUT,
        )?;
        parse_resources(session, kind, output.stdout())
    }
    fn inspect_chunk(
        &self,
        session: &str,
        command: &str,
        ids: &[&str],
    ) -> DomainResult<Vec<serde_json::Map<String, serde_json::Value>>> {
        let mut suffix = vec![command, "inspect", "--format", "json"];
        suffix.extend_from_slice(ids);
        let output = self.session_query(
            session,
            &suffix,
            &CancellationToken::default(),
            QUERY_TIMEOUT,
        )?;
        parse_inspect(output.stdout())
    }
}

impl WslcGateway for NativeWslcGateway {
    fn default_session_name(&self) -> DomainResult<String> {
        Ok(format!("wslc-cli-{}", self.user))
    }
    fn resource_operation(
        &self,
        session: &str,
        operation: &ResourceOperation,
        cancellation: &CancellationToken,
    ) -> DomainResult<()> {
        resource::operate(self, session, operation, cancellation)
    }
    fn prune_candidates(
        &self,
        session: &str,
        kind: WslcResourceKind,
    ) -> DomainResult<Vec<WslcResource>> {
        resource::prune_candidates(self, session, kind)
    }
    fn registry_login(
        &self,
        session: Option<&str>,
        server: &str,
        username: &str,
        password: &[u8],
        cancellation: &CancellationToken,
    ) -> DomainResult<()> {
        resource::login(self, session, server, username, password, cancellation)
    }
    fn registry_logout(&self, server: &str, cancellation: &CancellationToken) -> DomainResult<()> {
        resource::logout(self, server, cancellation)
    }
    fn run_container(
        &self,
        session: &str,
        options: &RunContainerOptions,
        cancellation: &CancellationToken,
    ) -> DomainResult<String> {
        options.validate()?;
        if options.mode != RunMode::Detached {
            return unsupported();
        }
        self.require_session(session)?;
        let suffix = options.arguments()?;
        let suffix: Vec<_> = suffix.iter().map(String::as_str).collect();
        let output =
            self.session_query(session, &suffix, cancellation, Duration::from_secs(600))?;
        let stdout = std::str::from_utf8(output.stdout())
            .map_err(|_| DomainError::new(ErrorKind::SerializationFailed))?;
        let id = stdout
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .ok_or_else(|| DomainError::new(ErrorKind::SerializationFailed))?
            .trim();
        if id.len() != 64 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(DomainError::new(ErrorKind::SerializationFailed));
        }
        Ok(id.to_owned())
    }
    fn transfer_image(
        &self,
        session: &str,
        transfer: &ImageTransfer,
        cancellation: &CancellationToken,
        sink: &dyn TransferProgressSink,
    ) -> DomainResult<()> {
        image_transfer::execute(self, session, transfer, cancellation, sink)
    }
    fn registry_credentials(
        &self,
        settings_file: Option<&Path>,
    ) -> DomainResult<Vec<RegistryCredential>> {
        let local = self
            .local_app_data
            .as_deref()
            .ok_or_else(|| DomainError::new(ErrorKind::UnsupportedCapability))?;
        credentials::read_index(local, settings_file)
    }
    fn subscribe(
        &self,
        session: &str,
        request: &WslcStreamRequest,
        cancellation: &CancellationToken,
        sink: Arc<dyn WslcStreamSink>,
    ) -> DomainResult<Box<dyn Send>> {
        self.require_session(session)?;
        check_cancelled(cancellation)?;
        let mut args = vec!["--session".to_owned(), session.to_owned()];
        match request {
            WslcStreamRequest::Events => {
                let since = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_err(|_| DomainError::new(ErrorKind::CommandFailed))?
                    .as_secs()
                    .to_string();
                args.extend([
                    "events".into(),
                    "--since".into(),
                    since,
                    "--format".into(),
                    "json".into(),
                ]);
            }
            WslcStreamRequest::Logs { container, tail } => {
                validate_argument(container)?;
                args.extend([
                    "logs".into(),
                    "--follow".into(),
                    "--tail".into(),
                    tail.to_string(),
                    container.clone(),
                ]);
            }
        }
        let command = self.command(args)?.with_timeout(None);
        stream::start(
            self.runner.clone(),
            command,
            request.clone(),
            cancellation.clone(),
            sink,
        )
    }
    fn diagnostic_system_info(
        &self,
        cancellation: &CancellationToken,
    ) -> DomainResult<Option<serde_json::Value>> {
        crate::command::with_default_command_origin(CommandOrigin::BackgroundProbe, || {
            if self.executable.is_none() {
                return Ok(None);
            }
            let output = self.query(
                &["version", "--format", "json"],
                cancellation,
                QUERY_TIMEOUT,
            )?;
            if !is_supported_version(&parse_version(output.stdout())?) {
                return Ok(None);
            }
            let output = self.query(
                &["system", "info", "--format", "json"],
                cancellation,
                QUERY_TIMEOUT,
            )?;
            let mut value = serde_json::from_slice(output.stdout())
                .map_err(|_| DomainError::new(ErrorKind::SerializationFailed))?;
            wsldesktop_core::diagnostic_bundle::redact_json(&mut value);
            Ok(Some(value))
        })
    }
    fn discover(&self) -> DomainResult<WslcSnapshot> {
        crate::command::with_default_command_origin(CommandOrigin::BackgroundProbe, || {
            if self.executable.is_none() {
                return Ok(WslcSnapshot::default());
            }
            let cancellation = CancellationToken::default();
            let output = match self.query(
                &["version", "--format", "json"],
                &cancellation,
                QUERY_TIMEOUT,
            ) {
                Ok(output) => output,
                Err(error) => return Ok(failed_snapshot(None, error)),
            };
            let version = parse_version(output.stdout())?;
            if !is_supported_version(&version) {
                let mut snapshot = WslcSnapshot::new(WslcEnvironment::UnsupportedVersion);
                snapshot.version = Some(version);
                snapshot.diagnostic = Some(DomainError::new(ErrorKind::UnsupportedCapability));
                return Ok(snapshot);
            }
            let output = match self.query(
                &["system", "info", "--format", "json"],
                &cancellation,
                QUERY_TIMEOUT,
            ) {
                Ok(output) => output,
                Err(error) => return Ok(failed_snapshot(Some(version), error)),
            };
            let mut snapshot = parse_info(output.stdout(), &self.user, |pid| {
                (self.creator_access)(pid)
            })?;
            snapshot.version = Some(version);
            Ok(snapshot)
        })
    }
    fn list_resources(&self, session: &str) -> DomainResult<Vec<WslcResource>> {
        self.require_session(session)?;
        const KINDS: [WslcResourceKind; 4] = [
            WslcResourceKind::Container,
            WslcResourceKind::Image,
            WslcResourceKind::Volume,
            WslcResourceKind::Network,
        ];
        if self.runner.supports_concurrent_queries() {
            let origin = crate::command::current_command_origin();
            return std::thread::scope(|scope| {
                let tasks: Vec<_> = KINDS
                    .into_iter()
                    .map(|kind| {
                        scope.spawn(move || {
                            crate::command::with_optional_command_origin(origin, || {
                                self.resources(session, kind)
                            })
                        })
                    })
                    .collect();
                let mut resources = Vec::new();
                for task in tasks {
                    resources.extend(task.join().expect("wslc resource query thread")?);
                }
                Ok(resources)
            });
        }
        KINDS
            .into_iter()
            .try_fold(Vec::new(), |mut resources, kind| {
                resources.extend(self.resources(session, kind)?);
                Ok(resources)
            })
    }
    fn list_resource_kind(
        &self,
        session: &str,
        kind: WslcResourceKind,
    ) -> DomainResult<Vec<WslcResource>> {
        self.require_session(session)?;
        self.resources(session, kind)
    }
    fn search_images(&self, query: &str) -> DomainResult<Vec<ImageSearchResult>> {
        image_search::search_images(query)
    }
    fn inspect_resource(
        &self,
        session: &str,
        kind: WslcResourceKind,
        id: &str,
    ) -> DomainResult<Vec<serde_json::Map<String, serde_json::Value>>> {
        validate_argument(id)?;
        self.require_session(session)?;
        self.inspect_chunk(session, resource_command(kind)?, &[id])
    }
    fn inspect_resources(
        &self,
        session: &str,
        kind: WslcResourceKind,
        ids: &[String],
    ) -> DomainResult<Vec<serde_json::Map<String, serde_json::Value>>> {
        let command = resource_command(kind)?;
        for id in ids {
            validate_argument(id)?;
        }
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        self.require_session(session)?;
        let mut records = Vec::new();
        for chunk in ids.chunks(64) {
            let refs: Vec<_> = chunk.iter().map(String::as_str).collect();
            records.extend(self.inspect_chunk(session, command, &refs)?);
        }
        Ok(records)
    }
    fn container_stats(&self, session: &str, id: &str) -> DomainResult<Vec<WslcStats>> {
        self.container_stats_with_cancellation(session, id, &CancellationToken::default())
    }
    fn container_stats_with_cancellation(
        &self,
        session: &str,
        id: &str,
        cancellation: &CancellationToken,
    ) -> DomainResult<Vec<WslcStats>> {
        check_cancelled(cancellation)?;
        validate_argument(id)?;
        self.require_session(session)?;
        let output =
            crate::command::with_default_command_origin(CommandOrigin::BackgroundProbe, || {
                self.session_query(
                    session,
                    &["stats", "--format", "json", id],
                    cancellation,
                    QUERY_TIMEOUT,
                )
            })?;
        parse_stats(output.stdout())
    }
    fn execute(&self, action: &WslcAction, cancellation: &CancellationToken) -> DomainResult<()> {
        self.execute_action(action, cancellation, None)
    }
    fn start_workload(
        &self,
        action: &WslcAction,
        cancellation: &CancellationToken,
        skip_remaining: &CancellationToken,
    ) -> DomainResult<()> {
        if !matches!(
            action,
            WslcAction::StartDefaultSession
                | WslcAction::StartSession(_)
                | WslcAction::StartContainer { .. }
        ) {
            return unsupported();
        }
        self.execute_action(action, cancellation, Some(skip_remaining))
    }
}

impl NativeWslcGateway {
    fn execute_action(
        &self,
        action: &WslcAction,
        cancellation: &CancellationToken,
        skip_remaining: Option<&CancellationToken>,
    ) -> DomainResult<()> {
        let check_skip = || -> DomainResult<()> {
            if skip_remaining.is_some_and(CancellationToken::is_cancelled) {
                Err(DomainError::new(ErrorKind::Cancelled))
            } else {
                Ok(())
            }
        };
        check_skip()?;
        let (session, suffix): (&str, Vec<&str>) = match action {
            WslcAction::StartDefaultSession => {
                return self.execute_action(
                    &WslcAction::StartSession(format!("wslc-cli-{}", self.user)),
                    cancellation,
                    skip_remaining,
                );
            }
            WslcAction::StartSession(name) => {
                if !name.eq_ignore_ascii_case(&format!("wslc-cli-{}", self.user)) {
                    return Err(DomainError::new(ErrorKind::PermissionDenied));
                }
                let snapshot = self.discover();
                check_skip()?;
                if let Some(error) = snapshot?.diagnostic {
                    return Err(error);
                }
                self.query(
                    &["list", "--all", "--format", "json"],
                    cancellation,
                    ACTION_TIMEOUT,
                )?;
                return Ok(());
            }
            WslcAction::TerminateSession(name) => (name, vec!["system", "session", "terminate"]),
            WslcAction::StartContainer { session, id }
            | WslcAction::StopContainer { session, id }
            | WslcAction::RestartContainer { session, id } => {
                validate_argument(id)?;
                let verb = match action {
                    WslcAction::StartContainer { .. } => "start",
                    WslcAction::StopContainer { .. } => "stop",
                    _ => "restart",
                };
                (session, vec![verb, id])
            }
            WslcAction::RemoveContainer { session, id, force } => {
                validate_argument(id)?;
                let args = if *force {
                    vec!["rm", "--force", id]
                } else {
                    vec!["rm", id]
                };
                (session, args)
            }
            WslcAction::RemoveResource { session, kind, id } => {
                validate_argument(id)?;
                (session, vec![resource_command(*kind)?, "remove", id])
            }
        };
        let availability = self.require_session(session);
        check_skip()?;
        availability?;
        self.session_query(session, &suffix, cancellation, ACTION_TIMEOUT)?;
        Ok(())
    }
}

fn resource_command(kind: WslcResourceKind) -> DomainResult<&'static str> {
    match kind {
        WslcResourceKind::Container => Ok("container"),
        WslcResourceKind::Image => Ok("image"),
        WslcResourceKind::Volume => Ok("volume"),
        WslcResourceKind::Network => Ok("network"),
        WslcResourceKind::Registry => unsupported(),
    }
}

fn validate_argument(value: &str) -> DomainResult<()> {
    if value.is_empty() || value.starts_with('-') || value.chars().any(char::is_control) {
        return Err(invalid_id(value));
    }
    Ok(())
}

fn failed_snapshot(version: Option<String>, error: DomainError) -> WslcSnapshot {
    let failure = error
        .diagnostic()
        .and_then(|context| classify_failure(context.stderr()));
    let environment = match failure {
        Some(WslcFailure::DisabledByPolicy) => WslcEnvironment::DisabledByPolicy,
        Some(WslcFailure::RuntimeUpdateNeeded | WslcFailure::SdkUpdateNeeded) => {
            WslcEnvironment::UnsupportedVersion
        }
        Some(WslcFailure::AccessDenied | WslcFailure::ElevationRequired) => {
            WslcEnvironment::PermissionDenied
        }
        _ => WslcEnvironment::ServiceUnavailable,
    };
    let mut snapshot = WslcSnapshot::new(environment);
    snapshot.version = version;
    snapshot.failure = failure;
    snapshot.diagnostic = Some(error);
    snapshot
}
