use std::time::Duration;

use wsldesktop_core::{
    error::{ErrorKind, ValidationCode},
    resource_lock::WslcResourceKind,
    wslc::{
        activity::{ReconnectBackoff, WslcForeground, WslcSubscriptionPolicy},
        credentials::parse_credential_index,
        resources::{
            NetworkCreateOptions, ResourceOperation, VolumeAllocation, VolumeCreateOptions,
            validate_registry,
        },
        run::{
            ContainerMount, MountSource, PortMapping, RestartPolicy, RunContainerOptions,
            parse_command,
        },
    },
};

fn fg(vis: bool, foc: bool, wslc: bool, session: Option<&str>, running: bool) -> WslcForeground {
    WslcForeground::new(vis, foc, wslc, session.map(Into::into), running)
}

fn active() -> WslcForeground {
    fg(true, true, true, Some("sandbox"), false)
}

#[test]
fn subscriptions_require_visible_focused_wslc_with_an_accessible_active_session() {
    for ctx in [
        fg(false, true, true, Some("sandbox"), false),
        fg(true, false, true, Some("sandbox"), false),
        fg(true, true, false, Some("sandbox"), true),
        fg(true, true, true, None, false),
    ] {
        assert_eq!(
            WslcSubscriptionPolicy::default().update(&ctx, Duration::ZERO),
            None
        );
    }
    let mut policy = WslcSubscriptionPolicy::default();
    assert_eq!(policy.update(&active(), Duration::ZERO), Some("sandbox"));
    assert_eq!(
        policy.update(
            &fg(false, true, true, Some("sandbox"), true),
            Duration::from_secs(1)
        ),
        None
    );
}

#[test]
fn leaving_wslc_releases_after_ten_seconds_and_never_restarts_in_the_background() {
    let mut policy = WslcSubscriptionPolicy::default();
    policy.update(&active(), Duration::ZERO);
    let away = fg(true, true, false, Some("sandbox"), true);
    for (secs, expected) in [
        (2, Some("sandbox")),
        (11, Some("sandbox")),
        (12, None),
        (20, None),
    ] {
        assert_eq!(policy.update(&away, Duration::from_secs(secs)), expected);
    }
    assert_eq!(
        policy.update(&active(), Duration::from_secs(21)),
        Some("sandbox")
    );
}

#[test]
fn unfocused_idle_sessions_release_after_sixty_seconds_but_running_containers_keep_the_subscription()
 {
    let mut policy = WslcSubscriptionPolicy::default();
    policy.update(&active(), Duration::ZERO);
    let idle = fg(true, false, true, Some("sandbox"), false);
    let running = fg(true, false, true, Some("sandbox"), true);
    for (ctx, secs, expected) in [
        (&idle, 5, Some("sandbox")),
        (&idle, 64, Some("sandbox")),
        (&running, 65, Some("sandbox")),
        (&idle, 66, None),
        (&idle, 200, None),
    ] {
        assert_eq!(policy.update(ctx, Duration::from_secs(secs)), expected);
    }
}

#[test]
fn switching_to_a_missing_or_different_session_drops_the_old_subscription() {
    let mut policy = WslcSubscriptionPolicy::default();
    policy.update(&active(), Duration::ZERO);
    for (ctx, secs, expected) in [
        (fg(true, true, true, None, false), 1, None),
        (active(), 2, Some("sandbox")),
        (fg(true, false, true, Some("other"), false), 3, None),
        (fg(true, true, true, Some("other"), false), 4, Some("other")),
    ] {
        assert_eq!(policy.update(&ctx, Duration::from_secs(secs)), expected);
    }
}

#[test]
fn repeated_stream_failure_reconnects_with_bounded_exponential_backoff() {
    let mut backoff = ReconnectBackoff::default();
    let delays: Vec<_> = (0..8).map(|_| backoff.failed()).collect();
    assert_eq!(
        delays,
        [1, 2, 4, 8, 16, 30, 30, 30].map(Duration::from_secs)
    );
    backoff.reset();
    assert_eq!(backoff.failed(), Duration::from_secs(1));
}

#[test]
fn detached_run_preserves_argument_boundaries_and_defaults() {
    let mut opts = RunContainerOptions::new("nginx:stable");
    opts.name = "web".into();
    opts.ports.push(PortMapping::new(8080, 80));
    opts.mounts.push(ContainerMount::new(
        MountSource::HostDirectory("C:\\Project Files".into()),
        "/app",
    ));
    opts.environment
        .insert("GREETING".into(), "hello world=a;b".into());
    assert_eq!(
        opts.arguments().unwrap(),
        [
            "run",
            "-d",
            "--name=web",
            "--publish=8080:80/tcp",
            "--mount=type=bind,source=C:\\Project Files,target=/app",
            "--env=GREETING=hello world=a;b",
            "--restart=no",
            "nginx:stable"
        ]
    );
}

#[test]
fn automatic_removal_rejects_always_restart() {
    let mut opts = RunContainerOptions::new("alpine");
    opts.remove_after_exit = true;
    opts.restart = RestartPolicy::Always;
    assert_eq!(
        opts.validate().unwrap_err().kind(),
        &ErrorKind::ValidationFailed {
            field: "restart".into(),
            code: ValidationCode::IncompatibleOptions
        }
    );
}

#[test]
fn environment_paste_imports_values_without_expanding_or_executing_them() {
    let mut opts = RunContainerOptions::new("alpine");
    opts.import_environment(
        "# Example\r\nNAME='hello world'\r\nTOKEN=a=b\nLITERAL=$(whoami)\nEMPTY=\n",
    )
    .unwrap();
    for (k, v) in [
        ("NAME", "hello world"),
        ("TOKEN", "a=b"),
        ("LITERAL", "$(whoami)"),
        ("EMPTY", ""),
    ] {
        assert_eq!(opts.environment[k], v);
    }
    let before = opts.environment.clone();
    assert!(
        opts.import_environment("VALID=changed\nINVALID KEY=bad")
            .is_err()
    );
    assert_eq!(opts.environment, before);
}

#[test]
fn positional_image_cannot_become_a_cli_option() {
    assert!(
        RunContainerOptions::new("--privileged")
            .arguments()
            .is_err()
    );
    let mut opts = RunContainerOptions::new("alpine");
    opts.ports.push(PortMapping::new(0, 80));
    assert!(opts.validate().is_err());
}

#[test]
fn command_quotes_preserve_empty_arguments_and_literal_shell_text() {
    assert_eq!(
        parse_command("python -c 'print(\"hello world\")' '' '$HOME' a\\ b").unwrap(),
        ["python", "-c", "print(\"hello world\")", "", "$HOME", "a b"]
    );
    assert!(parse_command("echo 'unfinished").is_err());
}

#[test]
fn prune_defaults_preserve_tagged_images_and_named_volumes() {
    assert_eq!(
        ResourceOperation::Prune(WslcResourceKind::Image)
            .arguments()
            .unwrap(),
        ["image", "prune", "--force"]
    );
    assert_eq!(
        ResourceOperation::Prune(WslcResourceKind::Volume)
            .arguments()
            .unwrap(),
        ["volume", "prune", "--force"]
    );
    assert!(
        ResourceOperation::Prune(WslcResourceKind::Container)
            .arguments()
            .is_err()
    );
}

#[test]
fn vhd_creation_uses_the_native_driver_options_in_bytes() {
    let options = VolumeCreateOptions::new("archive")
        .with_vhd(8 * 1024 * 1024 * 1024, VolumeAllocation::Fixed);
    assert_eq!(
        ResourceOperation::CreateVolume(options)
            .arguments()
            .unwrap(),
        [
            "volume",
            "create",
            "--driver=vhd",
            "--opt=SizeBytes=8589934592",
            "--opt=Fixed=true",
            "archive"
        ]
    );
}

#[test]
fn volume_and_network_options_reject_invalid_values_before_dispatch() {
    let zero_vhd = VolumeCreateOptions::new("disk").with_vhd(0, VolumeAllocation::Dynamic);
    assert!(
        ResourceOperation::CreateVolume(zero_vhd)
            .arguments()
            .is_err()
    );
    let mut net = NetworkCreateOptions::new("backend");
    net.subnet = "10.30.0.0/33".into();
    assert!(
        ResourceOperation::CreateNetwork(net.clone())
            .arguments()
            .is_err()
    );
    net.subnet = "10.30.0.0/24".into();
    net.gateway = "::1".into();
    assert!(
        ResourceOperation::CreateNetwork(net.clone())
            .arguments()
            .is_err()
    );
    net.gateway = "10.30.0.1".into();
    assert_eq!(
        ResourceOperation::CreateNetwork(net).arguments().unwrap(),
        [
            "network",
            "create",
            "--driver=bridge",
            "--subnet=10.30.0.0/24",
            "--gateway=10.30.0.1",
            "backend"
        ]
    );
}

#[test]
fn registry_fields_reject_embedded_credentials_and_multiline_passwords() {
    for (server, pass, ok) in [
        (
            "https://user:pass@registry.test",
            b"private".as_slice(),
            false,
        ),
        ("--password=private", b"private", false),
        ("ghcr.io", b"private\nextra", false),
        ("ghcr.io", b"private", true),
    ] {
        assert_eq!(validate_registry(server, "user", pass).is_ok(), ok);
    }
}

#[test]
fn registry_metadata_displays_docker_hub_without_reading_a_secret() {
    let entries = parse_credential_index(
        br#"{"Version":1,"Credentials":{"https://index.docker.io/v1/":{"UserName":"alice","Secret":"unused"}}}"#,
    )
    .unwrap();
    assert_eq!(
        (entries[0].display_name(), entries[0].username()),
        ("Docker Hub", "alice")
    );
    assert!(!format!("{entries:?}").contains("unused"));
}
