use wsldesktop_core::{
    diagnostic::{CommandEngine, CommandId, CommandOrigin, DiagnosticContext},
    error::{DomainError, ErrorKind},
    log_ring::{CommandLogRing, ContainerLogRing, TaskLogRing},
    ports::ElevationOutcome,
};

use super::common::assert_absent;

#[test]
fn task_logs_keep_the_tail_with_both_caps_and_source_redaction() {
    let mut logs = TaskLogRing::default();
    for ix in 0..2_500 {
        logs.append(&format!("line {ix}"));
    }
    assert_eq!(
        (logs.lines().len(), logs.lines().front().unwrap().as_str()),
        (2_000, "line 500")
    );
    logs.append(&"中".repeat(400_000));
    assert!(logs.lines().len() == 1 && logs.byte_len() <= 1024 * 1024);
    logs.append("token=never-store-this");
    assert_eq!(logs.lines().back().unwrap(), "token=<REDACTED>");
}

#[test]
fn command_log_retains_500_sanitized_entries_with_monotonic_ids() {
    let mut logs = CommandLogRing::default();
    for _ in 0..501 {
        let id = logs.allocate_id();
        logs.push(
            DiagnosticContext::new(id, CommandEngine::Wsl, "wsl.exe", ["--password", "hidden"])
                .with_output(&"a".repeat(20_000), ""),
        );
    }
    assert_eq!(logs.entries().len(), 500);
    assert_eq!(logs.entries().front().unwrap().command_id().value(), 2);
    let last = logs.entries().back().unwrap();
    assert_eq!(
        (last.command_id().value(), last.args()[1].as_str()),
        (501, "<REDACTED>")
    );
    assert!(last.stdout().len() <= 16 * 1024);
}

#[test]
fn command_log_filters_only_successful_background_probes() {
    let mut logs = CommandLogRing::default();
    let base = DiagnosticContext::new(CommandId::new(1), CommandEngine::Wsl, "wsl.exe", ["--list"])
        .with_origin(CommandOrigin::BackgroundProbe)
        .with_exit_code(0);
    logs.push(base.clone());
    assert!(logs.entries().is_empty());
    logs.push(
        base.clone()
            .with_command_id(CommandId::new(2))
            .with_failure(),
    );
    logs.push(
        base.clone()
            .with_command_id(CommandId::new(3))
            .with_exit_code(1),
    );
    logs.push(
        base.clone()
            .with_command_id(CommandId::new(4))
            .with_origin(CommandOrigin::UserOperation),
    );
    assert_eq!(logs.entries().len(), 3);
    logs.set_include_background_probes(true);
    logs.push(base);
    assert_eq!((logs.entries().len(), logs.revision()), (4, 4));
    assert!(!CommandLogRing::default().is_background_probe_logging_enabled());
}

#[test]
fn a_running_command_is_updated_in_place_when_it_finishes() {
    let mut logs = CommandLogRing::default();
    let id = logs.allocate_id();
    let ctx = DiagnosticContext::new(id, CommandEngine::Wsl, "wsl.exe", ["--import"]);
    logs.push(ctx.clone());
    assert_eq!(logs.entries().front().unwrap().exit_code(), None);
    logs.push(ctx.with_exit_code(0).with_output("Imported", ""));
    assert_eq!(logs.entries().len(), 1);
    let first = logs.entries().front().unwrap();
    assert_eq!((first.exit_code(), first.stdout()), (Some(0), "Imported"));
}

#[test]
fn elevated_results_receive_primary_process_ids_and_keep_the_error_link() {
    let mut ring = CommandLogRing::default();
    let first = ring.allocate_id();
    ring.push(DiagnosticContext::new(
        first,
        CommandEngine::Other,
        "terminal",
        ["open"],
    ));
    let before = DiagnosticContext::new(
        CommandId::new(1),
        CommandEngine::Other,
        "dism.exe",
        ["--password", "sample-secret"],
    )
    .with_exit_code(0);
    let failed = DiagnosticContext::new(
        CommandId::new(2),
        CommandEngine::Wsl,
        "wsl.exe",
        ["--update"],
    )
    .with_exit_code(1);
    let outcome = ring.record_elevation(ElevationOutcome::new(
        Err(DomainError::new(ErrorKind::CommandFailed).with_diagnostic(failed.clone())),
        vec![before, failed],
    ));
    assert_eq!(
        (
            outcome.logs()[0].command_id(),
            outcome.logs()[1].command_id()
        ),
        (CommandId::new(2), CommandId::new(3))
    );
    assert_eq!(
        outcome
            .result()
            .as_ref()
            .unwrap_err()
            .diagnostic()
            .unwrap()
            .command_id(),
        CommandId::new(3)
    );
    assert_eq!(ring.entries().len(), 3);
    assert_absent(
        &serde_json::to_string(outcome.logs()).unwrap(),
        &["sample-secret"],
    );
}

#[test]
fn container_logs_keep_five_thousand_lines_with_a_four_mib_utf8_tail() {
    let mut ring = ContainerLogRing::default();
    for ix in 0..5_100 {
        ring.append(&format!("line {ix}"));
    }
    assert_eq!(
        (ring.lines().len(), ring.lines().front().unwrap().as_str()),
        (5_000, "line 100")
    );
    ring.append(&"中".repeat(2_000_000));
    assert!(ring.byte_len() <= 4 * 1024 * 1024 && ring.lines().len() == 1);
    ring.clear();
    assert!(ring.byte_len() == 0 && ring.lines().is_empty());
}
