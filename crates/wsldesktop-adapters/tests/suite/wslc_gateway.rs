use crate::support::{
    TestDir, WSLC_SESSIONS, WSLC_STANDBY, WSLC_VERSION, args_of, cancelled, cmd_out, ok_out,
    push_ok, wslc_gateway, wslc_runner,
};
use std::{
    fs,
    io::Write,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};
use wsldesktop_adapters::wslc::NativeWslcGateway;
use wsldesktop_core::{
    diagnostic::{CommandEngine, CommandId},
    error::{DomainError, DomainResult, ErrorKind},
    ports::{
        CancellationToken, CommandLineSink, CommandOutput, CommandRunner, CommandSpec,
        CommandStream, WslcAction, WslcEnvironment, WslcGateway,
    },
    resource_lock::WslcResourceKind,
    task::TaskProgress,
    test_support::FakeCommandRunner,
    wslc::{
        ImageTransfer, TransferProgressSink, WslcFailure, WslcStreamMessage, WslcStreamRequest,
        WslcStreamSink,
        resources::{ResourceOperation, VolumeAllocation, VolumeCreateOptions},
        run::RunContainerOptions,
    },
};

const CONTAINERS: &[u8] =
    include_bytes!("../../../wsldesktop-core/fixtures/wslc/containers.ndjson");
const IMAGES: &[u8] = include_bytes!("../../../wsldesktop-core/fixtures/wslc/images.ndjson");
const VOLUMES: &[u8] = include_bytes!("../../../wsldesktop-core/fixtures/wslc/volumes.ndjson");
const NETWORKS: &[u8] = include_bytes!("../../../wsldesktop-core/fixtures/wslc/networks.ndjson");
const STATS: &[u8] = include_bytes!("../../../wsldesktop-core/fixtures/wslc/stats.ndjson");
const EVENTS: &str = include_str!("../../../wsldesktop-core/fixtures/wslc/events.ndjson");
const LAYER_PROGRESS: &str =
    include_str!("../../../wsldesktop-core/fixtures/wslc/layer-progress.txt");
const WARN_STDERR: &[u8] = "未知设置警告".as_bytes();
const SESSION: &str = "wslc-cli-<USER>";

fn session_gw(extra: &[&[u8]]) -> (NativeWslcGateway, Arc<FakeCommandRunner>) {
    let runner = wslc_runner(WSLC_SESSIONS, WARN_STDERR);
    push_ok(&runner, extra);
    (wslc_gateway(runner.clone()), runner)
}

#[test]
fn detached_run_requires_an_existing_session_and_returns_the_registered_id() {
    let id = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let body = format!("Pull complete\n{id}\n");
    let (gw, runner) = session_gw(&[body.as_bytes()]);
    let opts = RunContainerOptions::new("alpine");
    assert_eq!(
        gw.run_container(SESSION, &opts, &Default::default())
            .unwrap(),
        id
    );
    assert_eq!(
        runner.calls()[2].args(),
        ["--session", SESSION, "run", "-d", "--restart=no", "alpine"]
    );
    let runner = wslc_runner(WSLC_STANDBY, WARN_STDERR);
    assert!(
        wslc_gateway(runner.clone())
            .run_container(SESSION, &opts, &Default::default())
            .is_err()
    );
    assert_eq!(runner.calls().len(), 2);
}

#[test]
fn standby_discovery_and_resource_requests_never_create_a_session() {
    let runner = wslc_runner(WSLC_STANDBY, WARN_STDERR);
    let gw = wslc_gateway(runner.clone());
    assert_eq!(gw.discover().unwrap().environment, WslcEnvironment::Standby);
    push_ok(&runner, &[WSLC_VERSION, WSLC_STANDBY]);
    assert!(gw.list_resources(SESSION).is_err());
    let calls: Vec<_> = runner.calls().iter().map(args_of).collect();
    assert_eq!(
        calls,
        [
            ["version", "--format", "json"].as_slice(),
            ["system", "info", "--format", "json"].as_slice(),
            ["version", "--format", "json"].as_slice(),
            ["system", "info", "--format", "json"].as_slice(),
        ]
    );
}

#[test]
fn diagnostics_collect_hibernated_system_info_without_resources_or_credentials() {
    let mut info: serde_json::Value = serde_json::from_slice(WSLC_STANDBY).unwrap();
    info["password"] = "sample-password".into();
    info["message"] = "Bearer sample-token".into();
    let runner = wslc_runner(&serde_json::to_vec(&info).unwrap(), WARN_STDERR);
    let data = wslc_gateway(runner.clone())
        .diagnostic_system_info(&Default::default())
        .unwrap()
        .unwrap();
    let encoded = serde_json::to_string(&data).unwrap();
    assert!(!encoded.contains("sample-password") && !encoded.contains("sample-token"));
    assert_eq!(data["password"], "<REDACTED>");
    let calls: Vec<_> = runner.calls().iter().map(args_of).collect();
    assert_eq!(
        calls,
        [
            vec!["version", "--format", "json"],
            vec!["system", "info", "--format", "json"]
        ]
    );
}

#[test]
fn missing_binary_and_pre_ga_versions_degrade_without_service_or_resource_queries() {
    let runner = Arc::new(FakeCommandRunner::default());
    let missing = NativeWslcGateway::new(runner.clone(), None, "<USER>");
    assert_eq!(
        missing.discover().unwrap().environment,
        WslcEnvironment::NotInstalled
    );
    assert!(runner.calls().is_empty());
    push_ok(&runner, &[b"{\"Client\":{\"Version\":\"3.0.0.0\"}}"]);
    let snapshot = wslc_gateway(runner.clone()).discover().unwrap();
    assert_eq!(snapshot.environment, WslcEnvironment::UnsupportedVersion);
    assert_eq!(snapshot.version.as_deref(), Some("3.0.0.0"));
    assert_eq!(runner.calls().len(), 1);
}

#[test]
fn localized_symbol_failures_preserve_redacted_diagnostics() {
    for (symbol, environment, failure) in [
        (
            "WSLC_E_CONTAINER_DISABLED",
            WslcEnvironment::DisabledByPolicy,
            WslcFailure::DisabledByPolicy,
        ),
        (
            "RPC_S_SERVER_UNAVAILABLE",
            WslcEnvironment::ServiceUnavailable,
            WslcFailure::ServiceUnavailable,
        ),
        (
            "ERROR_ELEVATION_REQUIRED",
            WslcEnvironment::PermissionDenied,
            WslcFailure::ElevationRequired,
        ),
    ] {
        let runner = Arc::new(FakeCommandRunner::default());
        runner.push_response(Ok(ok_out(WSLC_VERSION)));
        runner.push_response(Ok(cmd_out(
            1,
            b"",
            format!("错误代码： {symbol}\nsecret=private"),
        )));
        let snapshot = wslc_gateway(runner.clone()).discover().unwrap();
        assert_eq!(
            (snapshot.environment, snapshot.failure),
            (environment, Some(failure))
        );
        let diagnostic = format!("{:?}", snapshot.diagnostic.unwrap());
        assert!(diagnostic.contains(symbol) && !diagnostic.contains("private"));
        assert_eq!(runner.calls().len(), 2);
    }
}

#[test]
fn inaccessible_sessions_do_not_reach_resource_commands() {
    let (gw, runner) = session_gw(&[]);
    assert!(gw.list_resources("wslc-cli-admin-<USER>").is_err());
    assert_eq!(runner.calls().len(), 2);
}

#[test]
fn full_snapshot_queries_only_the_explicit_accessible_session() {
    let (gw, runner) = session_gw(&[CONTAINERS, IMAGES, VOLUMES, NETWORKS]);
    assert_eq!(gw.list_resources(SESSION).unwrap().len(), 7);
    let calls: Vec<_> = runner.calls().iter().skip(2).map(args_of).collect();
    assert_eq!(
        calls,
        [
            [
                "--session",
                SESSION,
                "list",
                "--all",
                "--no-trunc",
                "--format",
                "json"
            ]
            .as_slice(),
            [
                "--session",
                SESSION,
                "images",
                "--all",
                "--digests",
                "--no-trunc",
                "--verbose",
                "--format",
                "json"
            ]
            .as_slice(),
            ["--session", SESSION, "volume", "list", "--format", "json"].as_slice(),
            [
                "--session",
                SESSION,
                "network",
                "list",
                "--no-trunc",
                "--format",
                "json"
            ]
            .as_slice(),
        ]
    );
}

#[test]
fn inspect_nonzero_exit_is_an_error_even_when_stdout_is_an_empty_array() {
    let (gw, runner) = session_gw(&[]);
    runner.push_response(Ok(cmd_out(
        1,
        b"[]\r\n",
        b"Error code: WSLC_E_CONTAINER_NOT_FOUND",
    )));
    assert!(
        gw.inspect_resource(SESSION, WslcResourceKind::Container, "missing")
            .is_err()
    );
}

#[test]
fn stats_is_one_explicit_container_snapshot_with_no_stream_option() {
    let (gw, runner) = session_gw(&[STATS]);
    assert_eq!(gw.container_stats(SESSION, "redis").unwrap()[0].pids, 6);
    assert_eq!(
        args_of(runner.calls().last().unwrap()),
        ["--session", SESSION, "stats", "--format", "json", "redis"]
    );
}

#[test]
fn cancelled_stats_do_not_start_any_cli_process() {
    let runner = Arc::new(FakeCommandRunner::default());
    assert!(
        wslc_gateway(runner.clone())
            .container_stats_with_cancellation("sandbox", "worker", &cancelled())
            .is_err()
    );
    assert!(runner.calls().is_empty());
}

#[test]
fn concurrent_list_resources_preserves_deterministic_kind_order() {
    struct ConcurrentWslcRunner;
    impl CommandRunner for ConcurrentWslcRunner {
        fn supports_concurrent_queries(&self) -> bool {
            true
        }
        fn run(&self, command: &CommandSpec, _: &CancellationToken) -> DomainResult<CommandOutput> {
            let args = args_of(command);
            let body = match (
                args.first().map(String::as_str),
                args.get(2).map(String::as_str),
            ) {
                (Some("version"), _) => WSLC_VERSION,
                (Some("system"), _) => WSLC_SESSIONS,
                (_, Some("list")) => CONTAINERS,
                (_, Some("images")) => IMAGES,
                (_, Some("volume")) => VOLUMES,
                (_, Some("network")) => NETWORKS,
                _ => panic!("unexpected command: {args:?}"),
            };
            Ok(ok_out(body))
        }
    }
    let resources = wslc_gateway(Arc::new(ConcurrentWslcRunner))
        .list_resources(SESSION)
        .unwrap();
    assert_eq!(resources.len(), 7);
    assert_eq!(
        resources.first().map(|r| r.kind),
        Some(WslcResourceKind::Container)
    );
    assert_eq!(
        resources.last().map(|r| r.kind),
        Some(WslcResourceKind::Network)
    );
}

#[test]
fn registry_logout_has_no_discovery_or_session_side_effects() {
    let runner = Arc::new(FakeCommandRunner::default());
    push_ok(&runner, &[b"Logged out"]);
    wslc_gateway(runner.clone())
        .registry_logout("https://index.docker.io/v1/", &Default::default())
        .unwrap();
    let calls = runner.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].args(), ["logout", "https://index.docker.io/v1/"]);
}

#[test]
fn registry_login_sends_password_only_through_stdin() {
    let (gw, runner) = session_gw(&[b"Login succeeded"]);
    gw.registry_login(
        Some(SESSION),
        "ghcr.io",
        "alice",
        b"private-pat",
        &Default::default(),
    )
    .unwrap();
    let calls = runner.calls();
    assert_eq!(
        calls[2].args(),
        [
            "--session",
            SESSION,
            "login",
            "--username=alice",
            "--password-stdin",
            "ghcr.io"
        ]
    );
    assert_eq!(calls[2].stdin(), Some(b"private-pat\n".as_slice()));
    assert!(!format!("{:?}", calls[2]).contains("private-pat"));
    let diag = calls[2].diagnostic_context(CommandId::default(), CommandEngine::Wslc);
    assert!(!format!("{diag:?}").contains("private-pat"));
}

#[test]
fn explicit_standby_login_uses_the_native_default_session_flow() {
    let runner = wslc_runner(WSLC_STANDBY, b"");
    push_ok(&runner, &[b"Login succeeded"]);
    wslc_gateway(runner.clone())
        .registry_login(
            None,
            "ghcr.io",
            "alice",
            b"private-pat",
            &Default::default(),
        )
        .unwrap();
    assert_eq!(
        runner.calls()[2].args(),
        ["login", "--username=alice", "--password-stdin", "ghcr.io"]
    );
}

#[test]
fn volume_create_revalidates_the_session_and_uses_native_vhd_options() {
    let (gw, runner) = session_gw(&[b"disk"]);
    let opts =
        VolumeCreateOptions::new("disk").with_vhd(1024 * 1024 * 1024, VolumeAllocation::Dynamic);
    gw.resource_operation(
        SESSION,
        &ResourceOperation::CreateVolume(opts),
        &Default::default(),
    )
    .unwrap();
    assert_eq!(
        runner.calls()[2].args(),
        [
            "--session",
            SESSION,
            "volume",
            "create",
            "--driver=vhd",
            "--opt=SizeBytes=1073741824",
            "--opt=Fixed=false",
            "disk"
        ]
    );
}

#[test]
fn image_prune_preview_excludes_images_used_by_a_container() {
    let (gw, runner) = session_gw(&[
        b"{\"ID\":\"sha256:unused\",\"Repository\":\"<none>\",\"Tag\":\"<none>\",\"Containers\":\"0\"}\n\
          {\"ID\":\"sha256:used\",\"Repository\":\"<none>\",\"Tag\":\"<none>\",\"Containers\":\"1\"}",
    ]);
    let ids: Vec<_> = gw
        .prune_candidates(SESSION, WslcResourceKind::Image)
        .unwrap()
        .into_iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(ids, ["sha256:unused"]);
    assert!(
        runner.calls()[2]
            .args()
            .iter()
            .any(|arg| arg == "--verbose")
    );
}

#[test]
fn file_index_is_readonly_and_requires_no_wslc_or_session_calls() {
    let dir = TestDir::new("creds");
    let settings = dir.write(
        "settings.yaml",
        include_bytes!("../../../wsldesktop-core/fixtures/wslc/settings.yaml"),
    );
    let original = include_bytes!("../../../wsldesktop-core/fixtures/wslc/credentials.json");
    let path = dir.write("local/wslc/registry-credentials.json", original);
    let runner = Arc::new(FakeCommandRunner::default());
    let gw = NativeWslcGateway::new(runner.clone(), None, "<USER>")
        .with_local_app_data(dir.join("local"));
    let index = gw.registry_credentials(Some(&settings)).unwrap();
    assert_eq!(index.len(), 2);
    assert!(index.iter().any(|e| e.username() == "developer"));
    assert_eq!(fs::read(&path).unwrap(), original);
    assert!(runner.calls().is_empty());
}

struct GatedRunner {
    calls: Mutex<Vec<Vec<String>>>,
    preflight: bool,
    entered: mpsc::SyncSender<()>,
    gate: Mutex<mpsc::Receiver<()>>,
}
impl CommandRunner for GatedRunner {
    fn run(
        &self,
        command: &CommandSpec,
        cancellation: &CancellationToken,
    ) -> DomainResult<CommandOutput> {
        let args = args_of(command);
        self.calls.lock().unwrap().push(args.clone());
        if args[0] == "version" {
            return Ok(ok_out(WSLC_VERSION));
        }
        let discovery = args[0] == "system";
        if discovery == self.preflight {
            self.entered.send(()).unwrap();
            self.gate
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
        }
        if cancellation.is_cancelled() {
            return Err(DomainError::new(ErrorKind::Cancelled));
        }
        Ok(ok_out(if discovery { WSLC_SESSIONS } else { b"" }))
    }
}

fn verify_gated_autostart(preflight: bool) {
    for action in [
        WslcAction::StartDefaultSession,
        WslcAction::StartSession(SESSION.into()),
        WslcAction::StartContainer {
            session: SESSION.into(),
            id: "web".into(),
        },
    ] {
        let (entered, ready) = mpsc::sync_channel(1);
        let (release, gate) = mpsc::channel();
        let runner = Arc::new(GatedRunner {
            calls: Default::default(),
            preflight,
            entered,
            gate: Mutex::new(gate),
        });
        let gw = wslc_gateway(runner.clone());
        let skip = CancellationToken::default();
        let parent = skip.clone();
        let worker =
            std::thread::spawn(move || gw.start_workload(&action, &Default::default(), &parent));
        ready.recv_timeout(Duration::from_secs(5)).unwrap();
        skip.cancel();
        release.send(()).unwrap();
        let result = worker.join().unwrap();
        if preflight {
            assert_eq!(result.unwrap_err().kind(), &ErrorKind::Cancelled);
            assert_eq!(runner.calls.lock().unwrap().len(), 2);
        } else {
            result.unwrap();
            assert_eq!(runner.calls.lock().unwrap().len(), 3);
        }
    }
}

#[test]
fn cancelling_inside_native_preflight_skips_session_and_container_start_commands() {
    verify_gated_autostart(true);
}

#[test]
fn cancelling_after_native_start_dispatch_preserves_the_running_command() {
    verify_gated_autostart(false);
}

#[test]
fn workload_start_rejects_destructive_actions_without_querying_the_host() {
    let (entered, _) = mpsc::sync_channel(1);
    let (_, gate) = mpsc::channel();
    let runner = Arc::new(GatedRunner {
        calls: Default::default(),
        preflight: true,
        entered,
        gate: Mutex::new(gate),
    });
    assert_eq!(
        wslc_gateway(runner.clone())
            .start_workload(
                &WslcAction::TerminateSession(SESSION.into()),
                &Default::default(),
                &Default::default()
            )
            .unwrap_err()
            .kind(),
        &ErrorKind::UnsupportedCapability
    );
    assert!(runner.calls.lock().unwrap().is_empty());
}

enum StreamMode {
    Events { wait: bool },
    Transfer { failure: bool, cancel: bool },
}

struct StreamingFake {
    queries: Arc<FakeCommandRunner>,
    streams: Mutex<Vec<CommandSpec>>,
    active: AtomicUsize,
    mode: StreamMode,
}

impl StreamingFake {
    fn new(standby: bool, mode: StreamMode) -> Arc<Self> {
        Arc::new(Self {
            queries: wslc_runner(if standby { WSLC_STANDBY } else { WSLC_SESSIONS }, b""),
            streams: Mutex::new(Vec::new()),
            active: AtomicUsize::new(0),
            mode,
        })
    }
}

impl CommandRunner for StreamingFake {
    fn run(
        &self,
        command: &CommandSpec,
        cancellation: &CancellationToken,
    ) -> DomainResult<CommandOutput> {
        self.queries.run(command, cancellation)
    }
    fn run_streaming(
        &self,
        command: &CommandSpec,
        cancellation: &CancellationToken,
        sink: &dyn CommandLineSink,
    ) -> DomainResult<CommandOutput> {
        self.streams.lock().unwrap().push(command.clone());
        self.active.fetch_add(1, Ordering::SeqCst);
        let result = match self.mode {
            StreamMode::Events { wait } => (|| {
                for line in EVENTS.lines() {
                    sink.line(CommandStream::Stdout, line)?;
                }
                if wait {
                    while !cancellation.is_cancelled() {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Err(DomainError::new(ErrorKind::Cancelled))
                } else {
                    sink.line(CommandStream::Stderr, "错误代码： WSLC_E_EVENTS_LOST")?;
                    Ok(cmd_out(1, b"", b""))
                }
            })(),
            StreamMode::Transfer { failure, cancel } => (|| {
                if command.args()[2] == "save" {
                    let mut output = fs::File::create(&command.args()[4]).unwrap();
                    output.write_all(b"first image bytes").unwrap();
                    std::thread::sleep(Duration::from_millis(120));
                    if cancel {
                        cancellation.cancel();
                        return Err(DomainError::new(ErrorKind::Cancelled));
                    }
                    output.write_all(b" second image bytes").unwrap();
                } else {
                    for line in LAYER_PROGRESS.lines() {
                        sink.line(CommandStream::Stdout, line)?;
                    }
                }
                Ok(cmd_out(if failure { 1 } else { 0 }, b"", b""))
            })(),
        };
        self.active.fetch_sub(1, Ordering::SeqCst);
        result
    }
}

struct StreamSink(mpsc::SyncSender<WslcStreamMessage>);
impl WslcStreamSink for StreamSink {
    fn publish(&self, mut msg: WslcStreamMessage, cancel: &CancellationToken) -> DomainResult<()> {
        loop {
            if cancel.is_cancelled() {
                return Err(DomainError::new(ErrorKind::Cancelled));
            }
            match self.0.try_send(msg) {
                Ok(()) => return Ok(()),
                Err(mpsc::TrySendError::Full(returned)) => msg = returned,
                Err(mpsc::TrySendError::Disconnected(_)) => {
                    return Err(DomainError::new(ErrorKind::Cancelled));
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

#[derive(Default)]
struct TransferSink(Mutex<Vec<TaskProgress>>);
impl TransferProgressSink for TransferSink {
    fn progress(&self, progress: TaskProgress) -> DomainResult<()> {
        self.0.lock().unwrap().push(progress);
        Ok(())
    }
}

#[test]
fn lost_events_remain_structured_even_when_the_final_output_capture_lacks_the_symbol() {
    let runner = StreamingFake::new(false, StreamMode::Events { wait: false });
    let (tx, rx) = mpsc::sync_channel(8);
    let sub = wslc_gateway(runner.clone())
        .subscribe(
            SESSION,
            &WslcStreamRequest::Events,
            &CancellationToken::default(),
            Arc::new(StreamSink(tx)),
        )
        .unwrap();
    let mut events = 0;
    loop {
        match rx.recv_timeout(Duration::from_secs(2)).unwrap() {
            WslcStreamMessage::Event(_) => events += 1,
            WslcStreamMessage::Line { .. } => {}
            WslcStreamMessage::Finished { result, failure } => {
                assert!(result.is_err());
                assert_eq!(failure, Some(WslcFailure::EventsLost));
                break;
            }
        }
    }
    assert_eq!(events, 3);
    drop(sub);
    assert_eq!(runner.active.load(Ordering::SeqCst), 0);
    let streams = runner.streams.lock().unwrap();
    let args = args_of(&streams[0]);
    assert_eq!(&args[..4], ["--session", SESSION, "events", "--since"]);
    assert!(args[4].parse::<u64>().unwrap() > 0);
    assert_eq!(&args[5..], ["--format", "json"]);
    assert_eq!(streams[0].timeout(), None);
}

#[test]
fn dropping_a_subscription_releases_even_a_backpressured_stream() {
    let runner = StreamingFake::new(false, StreamMode::Events { wait: true });
    let (tx, rx) = mpsc::sync_channel(1);
    let sub = wslc_gateway(runner.clone())
        .subscribe(
            SESSION,
            &WslcStreamRequest::Events,
            &CancellationToken::default(),
            Arc::new(StreamSink(tx)),
        )
        .unwrap();
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(2)).unwrap(),
        WslcStreamMessage::Event(_)
    ));
    drop(sub);
    assert_eq!(runner.active.load(Ordering::SeqCst), 0);
}

#[test]
fn standby_subscriptions_do_not_start_events_or_logs() {
    for request in [
        WslcStreamRequest::Events,
        WslcStreamRequest::Logs {
            container: "redis".into(),
            tail: 100,
        },
    ] {
        let runner = StreamingFake::new(true, StreamMode::Events { wait: true });
        let (tx, _) = mpsc::sync_channel(1);
        assert!(
            wslc_gateway(runner.clone())
                .subscribe(
                    SESSION,
                    &request,
                    &CancellationToken::default(),
                    Arc::new(StreamSink(tx))
                )
                .is_err()
        );
        assert!(runner.streams.lock().unwrap().is_empty());
    }
}

#[test]
fn pull_and_push_use_explicit_sessions_and_parse_layered_pipe_progress() {
    for transfer in [
        ImageTransfer::Pull("redis:latest".into()),
        ImageTransfer::Push("registry.example.test/redis:latest".into()),
    ] {
        let runner = StreamingFake::new(
            false,
            StreamMode::Transfer {
                failure: false,
                cancel: false,
            },
        );
        let sink = TransferSink::default();
        wslc_gateway(runner.clone())
            .transfer_image(SESSION, &transfer, &CancellationToken::default(), &sink)
            .unwrap();
        assert!(
            sink.0
                .lock()
                .unwrap()
                .iter()
                .any(|p| matches!(p, TaskProgress::Layered { layers } if layers.len() == 2))
        );
        let streams = runner.streams.lock().unwrap();
        assert_eq!(&streams[0].args()[..2], ["--session", SESSION]);
        assert_eq!(streams[0].timeout(), None);
    }
}

#[test]
fn load_stays_indeterminate_and_uses_the_native_input_option() {
    let dir = TestDir::new("transfer");
    let source = dir.write("images.tar", b"archive fixture");
    let runner = StreamingFake::new(
        false,
        StreamMode::Transfer {
            failure: false,
            cancel: false,
        },
    );
    let sink = TransferSink::default();
    wslc_gateway(runner.clone())
        .transfer_image(
            SESSION,
            &ImageTransfer::Load(source.clone()),
            &CancellationToken::default(),
            &sink,
        )
        .unwrap();
    assert_eq!(*sink.0.lock().unwrap(), [TaskProgress::Indeterminate]);
    let streams = runner.streams.lock().unwrap();
    assert_eq!(&streams[0].args()[2..4], ["load", "--input"]);
    assert_eq!(streams[0].args()[4], source.as_os_str());
}

#[test]
fn save_reports_file_growth_publishes_complete_output_and_preserves_existing_files() {
    let dir = TestDir::new("transfer");
    let dest = dir.join("images.tar");
    let runner = StreamingFake::new(
        false,
        StreamMode::Transfer {
            failure: false,
            cancel: false,
        },
    );
    let gw = wslc_gateway(runner.clone());
    let sink = TransferSink::default();
    let transfer = ImageTransfer::Save {
        images: vec!["redis:latest".into()],
        destination: dest.clone(),
    };
    gw.transfer_image(SESSION, &transfer, &CancellationToken::default(), &sink)
        .unwrap();
    assert_eq!(
        fs::read(&dest).unwrap(),
        b"first image bytes second image bytes"
    );
    assert!(sink.0.lock().unwrap().iter().any(|p| matches!(
        p,
        TaskProgress::ByteStream { transferred_bytes, total_bytes: None } if *transferred_bytes > 0
    )));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    assert!(
        gw.transfer_image(SESSION, &transfer, &CancellationToken::default(), &sink)
            .is_err()
    );
    assert_eq!(runner.streams.lock().unwrap().len(), 1);
}

#[test]
fn failed_and_cancelled_save_clean_staging_without_creating_the_destination() {
    for (failure, cancel) in [(true, false), (false, true)] {
        let dir = TestDir::new("transfer");
        let dest = dir.join("images.tar");
        let runner = StreamingFake::new(false, StreamMode::Transfer { failure, cancel });
        let transfer = ImageTransfer::Save {
            images: vec!["redis:latest".into()],
            destination: dest.clone(),
        };
        assert!(
            wslc_gateway(runner)
                .transfer_image(
                    SESSION,
                    &transfer,
                    &CancellationToken::default(),
                    &TransferSink::default()
                )
                .is_err()
        );
        assert!(!dest.exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
