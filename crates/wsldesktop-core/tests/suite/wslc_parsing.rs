use wsldesktop_core::{
    ports::WslcEnvironment,
    resource_lock::WslcResourceKind,
    task::{LayerState, TaskProgress},
    wslc::{
        WslcFailure, classify_failure,
        credentials::{CredentialStore, credential_store, parse_credential_index},
        parse_events, parse_info, parse_inspect, parse_resources, parse_stats, parse_version,
        progress::{ByteProgress, LayerProgressParser},
    },
};

#[test]
fn version_and_standby_info_use_the_cli_object_schema() {
    assert_eq!(
        parse_version(include_bytes!("../../fixtures/wslc/version.json")).unwrap(),
        "3.0.5.0"
    );
    let snap = parse_info(
        include_bytes!("../../fixtures/wslc/info-standby.json"),
        "<USER>",
        |_| panic!("standby has no session creators to inspect"),
    )
    .unwrap();
    assert_eq!(snap.environment, WslcEnvironment::Standby);
    assert!(snap.sessions.is_empty());
    assert!(
        snap.settings_file
            .unwrap()
            .to_string_lossy()
            .ends_with("settings.yaml")
    );
}

#[test]
fn sessions_preserve_identity_and_exclude_admin_and_other_users() {
    let snap = parse_info(
        include_bytes!("../../fixtures/wslc/info-sessions.json"),
        "<USER>",
        |pid| matches!(pid, 101 | 104),
    )
    .unwrap();
    assert_eq!(
        (snap.environment, snap.sessions.len()),
        (WslcEnvironment::Ready, 4)
    );
    assert!(snap.sessions.iter().all(|s| s.is_active));
    assert_eq!(
        snap.sessions
            .iter()
            .map(|s| s.is_accessible)
            .collect::<Vec<_>>(),
        [true, false, false, true]
    );
    assert_eq!(
        (snap.sessions[3].id.as_str(), snap.sessions[3].creator_pid),
        ("sandbox", Some(104))
    );
}

#[test]
fn malformed_or_incomplete_discovery_never_becomes_standby() {
    for input in [b"{}".as_slice(), b"[]", b"{\"Server\":{}}", b"\xff"] {
        assert!(parse_info(input, "<USER>", |_| true).is_err());
    }
    for input in [
        b"{}".as_slice(),
        b"[]",
        b"{\"Client\":{\"Version\":\"unknown\"}}",
    ] {
        assert!(parse_version(input).is_err());
    }
}

#[test]
fn all_resource_streams_preserve_the_cli_fields_and_stable_identity() {
    let containers_raw = include_bytes!("../../fixtures/wslc/containers.ndjson");
    let networks_raw = include_bytes!("../../fixtures/wslc/networks.ndjson");
    for (kind, bytes, count, name) in [
        (
            WslcResourceKind::Container,
            containers_raw.as_slice(),
            2,
            "redis",
        ),
        (
            WslcResourceKind::Image,
            include_bytes!("../../fixtures/wslc/images.ndjson").as_slice(),
            2,
            "redis:latest",
        ),
        (
            WslcResourceKind::Volume,
            include_bytes!("../../fixtures/wslc/volumes.ndjson").as_slice(),
            2,
            "data",
        ),
        (
            WslcResourceKind::Network,
            networks_raw.as_slice(),
            1,
            "bridge",
        ),
    ] {
        let res = parse_resources("sandbox", kind, bytes).unwrap();
        assert_eq!(
            (
                res.len(),
                res[0].name.as_str(),
                res[0].session.as_str(),
                res[0].kind
            ),
            (count, name, "sandbox", kind)
        );
        assert!(
            parse_resources("sandbox", kind, b"\r\n\n")
                .unwrap()
                .is_empty()
        );
    }
    let containers =
        parse_resources("sandbox", WslcResourceKind::Container, containers_raw).unwrap();
    assert!(containers[0].is_running() && !containers[1].is_running());
    assert_eq!(containers[0].properties()["LocalVolumes"], "0");
    assert!(
        containers[0].properties()["Labels"]
            .as_str()
            .unwrap()
            .contains("\"HostPort\":6379,\"ContainerPort\":6379")
    );
    let networks = parse_resources("sandbox", WslcResourceKind::Network, networks_raw).unwrap();
    assert_eq!(networks[0].properties()["IPv4"], "true");
}

#[test]
fn inspect_preserves_arrays_nested_metadata_nulls_and_real_mount_paths() {
    let inspections = parse_inspect(include_bytes!("../../fixtures/wslc/inspect.json")).unwrap();
    assert_eq!(inspections.len(), 4);
    assert_eq!(inspections[0]["Mounts"][0]["Source"], "D:\\data\\redis");
    assert!(inspections[1]["Config"]["Labels"].is_null());
    assert_eq!(inspections[2]["Status"]["SizeBytes"], "1073741824");
    assert_eq!(inspections[3]["EnableIPv4"], true);
    assert!(parse_inspect(b"[]\r\n").unwrap().is_empty());
}

#[test]
fn invalid_resource_shapes_fail_instead_of_replacing_a_cache_with_empty_data() {
    for input in [
        b"[]".as_slice(),
        b"{}",
        b"{\"ID\":1}",
        b"{\"ID\":\"a\",\"Names\":\"worker\"}\ninvalid",
    ] {
        assert!(parse_resources("sandbox", WslcResourceKind::Container, input).is_err());
    }
    for input in [b"{}".as_slice(), b"[null]", b"[1]"] {
        assert!(parse_inspect(input).is_err());
    }
}

#[test]
fn event_stream_covers_all_three_resource_types_and_preserves_nanoseconds() {
    let events = parse_events(include_bytes!("../../fixtures/wslc/events.ndjson")).unwrap();
    assert_eq!(events.len(), 3);
    assert_eq!(
        (events[0].kind(), events[0].action(), events[0].time_nano()),
        (WslcResourceKind::Container, "start", 1796192518700107026)
    );
    assert_eq!(events[0].attributes()["name"], "redis");
    assert_eq!(
        (events[1].kind(), events[1].id()),
        (WslcResourceKind::Volume, "data")
    );
    assert_eq!(events[2].kind(), WslcResourceKind::Network);
    assert!(
        parse_events(b"").unwrap().is_empty() && parse_events(b"{\"Type\":\"container\"}").is_err()
    );
}

#[test]
fn stats_snapshot_preserves_mixed_units_and_integer_pid_counts() {
    let stats = parse_stats(include_bytes!("../../fixtures/wslc/stats.ndjson")).unwrap();
    assert_eq!(stats.len(), 1);
    assert_eq!(
        (
            stats[0].pids,
            stats[0].cpu_percent.as_str(),
            stats[0].memory_usage.as_str(),
            stats[0].network_io.as_str()
        ),
        (6, "0.16%", "18.37MiB / 31.24GiB", "2.12kB / 0B")
    );
    assert!(parse_stats(b"").unwrap().is_empty());
    let invalid =
        include_str!("../../fixtures/wslc/stats.ndjson").replace("\"PIDs\":6", "\"PIDs\":\"6\"");
    assert!(parse_stats(invalid.as_bytes()).is_err());
}

#[test]
fn english_error_symbols_classify_localized_stderr_without_matching_prose() {
    let fixtures: Vec<serde_json::Value> =
        serde_json::from_slice(include_bytes!("../../fixtures/wslc/errors.json")).unwrap();
    for f in fixtures {
        let expected: WslcFailure = serde_json::from_value(f["failure"].clone()).unwrap();
        assert_eq!(
            classify_failure(f["stderr"].as_str().unwrap()),
            Some(expected)
        );
    }
    assert_eq!(classify_failure("Unknown setting: session.something"), None);
    assert_eq!(classify_failure("NOT_WSLC_E_EVENTS_LOST_SUFFIX"), None);
}

#[test]
fn credential_configuration_supports_template_flow_quoted_and_aliased_yaml() {
    assert_eq!(
        credential_store(include_bytes!("../../fixtures/wslc/settings.yaml")).unwrap(),
        CredentialStore::File
    );
    for (input, expected) in [
        ("{credentialStore: file}", CredentialStore::File),
        (
            "'credentialStore': \"file\" # backend",
            CredentialStore::File,
        ),
        (
            "selected: &backend file\ncredentialStore: *backend",
            CredentialStore::File,
        ),
        ("", CredentialStore::WinCred),
        ("# credentialStore: file", CredentialStore::WinCred),
        ("credentialStore: default", CredentialStore::WinCred),
        ("credentialStore: invalid", CredentialStore::WinCred),
        ("credentialStore: 1", CredentialStore::WinCred),
    ] {
        assert_eq!(credential_store(input.as_bytes()).unwrap(), expected);
    }
    assert!(credential_store(b"credentialStore: file\ncredentialStore: wincred").is_err());
}

#[test]
fn encrypted_credential_files_expose_only_server_and_username() {
    let entries =
        parse_credential_index(include_bytes!("../../fixtures/wslc/credentials.json")).unwrap();
    assert_eq!(entries.len(), 2);
    assert!(
        entries
            .iter()
            .any(|e| e.server() == "registry.example.test" && e.username() == "developer")
    );
    assert!(!format!("{entries:?}").contains("Secret"));
    let invalid_secret = br#"{"Version":1,"Credentials":{"example.test":{"UserName":"reader","Secret":{"opaque":[1,2,3]}}}}"#;
    assert_eq!(
        parse_credential_index(invalid_secret).unwrap()[0].username(),
        "reader"
    );
    assert!(parse_credential_index(b"").unwrap().is_empty());
    assert!(parse_credential_index(br#"{"Version":2,"Credentials":{}}"#).is_err());
}

#[test]
fn pipe_layer_progress_deduplicates_statuses_without_inventing_byte_counts() {
    let mut parser = LayerProgressParser::default();
    let updates: Vec<_> = include_str!("../../fixtures/wslc/layer-progress.txt")
        .lines()
        .filter_map(|line| parser.push(line))
        .collect();
    assert_eq!(updates.len(), 7);
    let TaskProgress::Layered { layers } = updates.last().unwrap() else {
        panic!("layer progress expected");
    };
    assert_eq!(layers.len(), 2);
    assert!(layers.iter().all(|l| l.state == LayerState::Complete
        && l.completed_bytes == 0
        && l.total_bytes.is_none()));
    assert!(parser.push("3e1a7c8d9e0f: Downloading").is_none());
}

#[test]
fn push_progress_uses_uploading_and_complete_stages() {
    let mut parser = LayerProgressParser::default();
    for (line, expected) in [
        ("812345678abc: Pushing", LayerState::Uploading),
        ("812345678abc: Pushed", LayerState::Complete),
        ("112345678abc: Layer already exists", LayerState::Complete),
    ] {
        let TaskProgress::Layered { layers } = parser.push(line).unwrap() else {
            panic!("layer progress expected");
        };
        assert!(
            layers
                .iter()
                .any(|l| line.starts_with(&l.id) && l.state == expected)
        );
    }
    assert!(parser.push("path: unrelated log").is_none());
}

#[test]
fn save_file_growth_reports_monotonic_indeterminate_bytes() {
    let mut progress = ByteProgress::default();
    let stream = |transferred_bytes| {
        Some(TaskProgress::ByteStream {
            transferred_bytes,
            total_bytes: None,
        })
    };
    assert_eq!(progress.observe(1024), stream(1024));
    assert_eq!(
        (progress.observe(1024), progress.observe(100)),
        (None, None)
    );
    assert_eq!(progress.observe(4096), stream(4096));
}
