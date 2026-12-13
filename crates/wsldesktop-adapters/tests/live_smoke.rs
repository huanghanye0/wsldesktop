#![cfg(windows)]

use std::{collections::BTreeSet, path::PathBuf};
use wsldesktop_adapters::{
    command::{Win32CommandRunner, decode_output},
    telemetry::{NativeHostTelemetryPort, query_processes},
    wsl::{NativeLxssRegistry, NativeWslGateway},
    wslc::NativeWslcGateway,
};
use wsldesktop_core::{
    migration::WslVersion,
    ports::{
        CancellationToken, CommandRunner, CommandSpec, DistroState, HostTelemetryPort,
        RegistryPort, WslDistro, WslEnvironment, WslGateway, WslSnapshot, WslcEnvironment,
        WslcGateway,
    },
    test_support::FakeWslGateway,
    wsl::{classify_environment, parse_list},
};

fn enabled() -> bool {
    std::env::var("WSLDESKTOP_LIVE_SMOKE").as_deref() == Ok("1")
}

fn workload_processes() -> BTreeSet<(u32, u64)> {
    query_processes()
        .expect("Readonly native process query must succeed")
        .into_iter()
        .filter(|p| p.name().to_ascii_lowercase().starts_with("vmmem"))
        .map(|p| (p.pid(), p.created_100ns()))
        .collect()
}

fn stopped_names(distros: &[WslDistro]) -> BTreeSet<String> {
    distros
        .iter()
        .filter(|d| d.state == DistroState::Stopped)
        .map(|d| d.name.to_ascii_lowercase())
        .collect()
}

fn wsl_state_baseline() -> Vec<WslDistro> {
    let exe = PathBuf::from(std::env::var_os("SystemRoot").expect("Windows root must exist"))
        .join("System32\\wsl.exe");
    let output = Win32CommandRunner
        .run(
            &CommandSpec::new(exe).with_args(["--list", "--verbose"]),
            &CancellationToken::default(),
        )
        .expect("Independent readonly WSL listing must succeed");
    let stdout = decode_output(output.stdout());
    let text = format!("{stdout}\n{}", decode_output(output.stderr()));
    let registry_count = NativeLxssRegistry
        .list_wsl_distros()
        .expect("Readonly WSL registry query must succeed")
        .len();
    assert_eq!(
        classify_environment(output.exit_code().unwrap_or(-1), &text, registry_count),
        WslEnvironment::Ready,
        "Independent WSL listing failed: {text}"
    );
    if output.exit_code() != Some(0) {
        assert_eq!(registry_count, 0);
        return Vec::new();
    }
    parse_list(&stdout).expect("Independent WSL listing must parse the current host")
}

fn verify_wsl_snapshot(snapshot: &WslSnapshot, stopped: &BTreeSet<String>) {
    assert_eq!(
        snapshot.environment,
        WslEnvironment::Ready,
        "{:?}",
        snapshot.diagnostic
    );
    assert!(snapshot.diagnostic.is_none(), "{:?}", snapshot.diagnostic);
    assert!(snapshot.version.is_some());
    assert!(
        stopped.is_subset(&stopped_names(&snapshot.distros)),
        "Readonly discovery woke a stopped WSL Distro or lost its state"
    );
}

fn verify_wsl_discovery(gateway: &dyn WslGateway, baseline: &[WslDistro]) -> WslSnapshot {
    let stopped = stopped_names(baseline);
    let first = gateway
        .discover()
        .expect("Readonly WSL discovery must parse the current host");
    verify_wsl_snapshot(&first, &stopped);
    let second = gateway
        .discover()
        .expect("Repeated readonly WSL discovery must succeed");
    verify_wsl_snapshot(&second, &stopped);
    second
}

#[test]
#[ignore = "opt-in readonly live host contract; set WSLDESKTOP_LIVE_SMOKE=1"]
fn readonly_wsl_discovery_preserves_stopped_distros_and_workload_processes() {
    if !enabled() {
        return;
    }
    let before = workload_processes();
    let baseline = wsl_state_baseline();
    let gateway =
        NativeWslGateway::system().expect("Native WSL discovery adapter must be available");
    let second = verify_wsl_discovery(&gateway, &baseline);
    assert!(
        workload_processes().is_subset(&before),
        "Readonly WSL discovery started a workload VM"
    );
    println!(
        "WSL version {:?}, {} distros, {} stopped; no workload wakeup",
        second.version,
        second.distros.len(),
        stopped_names(&baseline).len()
    );
}

fn wsl_snapshot(states: &[(&str, DistroState)]) -> WslSnapshot {
    let mut snapshot = WslSnapshot::default();
    snapshot.environment = WslEnvironment::Ready;
    snapshot.version = Some("3.0.5".into());
    snapshot.distros = states
        .iter()
        .map(|&(name, state)| {
            let mut distro = WslDistro::new(name, WslVersion::Wsl2);
            distro.state = state;
            distro
        })
        .collect();
    snapshot
}

#[test]
#[should_panic(expected = "Readonly discovery woke a stopped WSL Distro")]
fn rejects_wakeup_during_first_discovery_in_an_existing_workload_vm() {
    let baseline = wsl_snapshot(&[
        ("RunningDistro", DistroState::Running),
        ("StoppedDistro", DistroState::Stopped),
    ]);
    let observed = wsl_snapshot(&[
        ("RunningDistro", DistroState::Running),
        ("StoppedDistro", DistroState::Running),
    ]);
    verify_wsl_discovery(
        &FakeWslGateway::default().with_snapshot(observed),
        &baseline.distros,
    );
}

#[test]
#[should_panic(expected = "Readonly discovery woke a stopped WSL Distro")]
fn rejects_wakeup_during_repeated_discovery() {
    let baseline = wsl_snapshot(&[("StoppedDistro", DistroState::Stopped)]);
    let observed = wsl_snapshot(&[("StoppedDistro", DistroState::Running)]);
    let gateway = FakeWslGateway::default().with_snapshot(observed);
    gateway.discovery().push_response(Ok(baseline.clone()));
    verify_wsl_discovery(&gateway, &baseline.distros);
}

#[test]
#[should_panic(expected = "Readonly discovery woke a stopped WSL Distro")]
fn rejects_missing_stopped_distros_in_discovery() {
    let baseline = wsl_snapshot(&[("StoppedDistro", DistroState::Stopped)]);
    verify_wsl_discovery(
        &FakeWslGateway::default().with_snapshot(wsl_snapshot(&[])),
        &baseline.distros,
    );
}

#[test]
fn preserves_stopped_distros_in_both_discoveries() {
    let baseline = wsl_snapshot(&[
        ("RunningDistro", DistroState::Running),
        ("StoppedDistro", DistroState::Stopped),
    ]);
    let gateway = FakeWslGateway::default().with_snapshot(baseline.clone());
    let observed = verify_wsl_discovery(&gateway, &baseline.distros);
    assert_eq!(observed.distros, baseline.distros);
    assert_eq!(gateway.discovery().calls().len(), 2);
    assert!(gateway.actions().calls().is_empty());
}

#[test]
#[ignore = "opt-in readonly live host contract; set WSLDESKTOP_LIVE_SMOKE=1"]
fn readonly_wslc_version_and_system_info_do_not_start_a_workload_vm() {
    if !enabled() {
        return;
    }
    let before = workload_processes();
    let gateway =
        NativeWslcGateway::system().expect("Native WSLC discovery adapter must be available");
    let snapshot = gateway
        .discover()
        .expect("Readonly WSLC discovery must parse the current host");
    let repeated = gateway
        .discover()
        .expect("Repeated readonly WSLC discovery must succeed");
    for observed in [&snapshot, &repeated] {
        assert!(matches!(
            observed.environment,
            WslcEnvironment::Ready | WslcEnvironment::Standby
        ));
        assert!(observed.diagnostic.is_none(), "{:?}", observed.diagnostic);
        assert!(observed.failure.is_none(), "{:?}", observed.failure);
        assert!(observed.version.is_some());
    }
    assert_eq!(snapshot.version, repeated.version);
    assert!(
        workload_processes().is_subset(&before),
        "Readonly WSLC discovery started a workload VM"
    );
    println!(
        "WSLC environment {:?}, version {:?}, {} sessions; no workload wakeup",
        repeated.environment,
        repeated.version,
        repeated.sessions.len()
    );
}

#[test]
#[ignore = "opt-in readonly live host contract; set WSLDESKTOP_LIVE_SMOKE=1"]
fn readonly_host_telemetry_queries_the_current_process_without_elevation() {
    if !enabled() {
        return;
    }
    wsldesktop_adapters::elevated::ensure_non_elevated_main()
        .expect("Run live smoke from a non-elevated terminal");
    let processes =
        query_processes().expect("NtQuerySystemInformation must succeed without elevation");
    assert!(processes.iter().any(|p| p.pid() == std::process::id()));
    let snapshot = NativeHostTelemetryPort
        .sample()
        .expect("Readonly host telemetry must succeed");
    assert!(snapshot.memory_total_bytes > 0);
    assert!(snapshot.memory_available_bytes <= snapshot.memory_total_bytes);
    println!("Readonly native process and memory telemetry passed without elevation");
}
