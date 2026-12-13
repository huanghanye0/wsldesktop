use wsldesktop_core::instance::{ShutdownOutcome, ShutdownRequest};

#[test]
fn shutdown_wire_requests_reject_force_flags_unknown_actions_and_schema_changes() {
    let request = ShutdownRequest::default();
    assert_eq!(
        serde_json::to_string(&request).unwrap(),
        r#"{"schema_version":1,"operation":"shutdown-running"}"#
    );
    request.validate().unwrap();
    for source in [
        r#"{"schema_version":1,"operation":"shutdown-running","force":true}"#,
        r#"{"schema_version":1,"operation":"force-kill"}"#,
    ] {
        assert!(serde_json::from_str::<ShutdownRequest>(source).is_err());
    }
    let future: ShutdownRequest =
        serde_json::from_str(r#"{"schema_version":2,"operation":"shutdown-running"}"#).unwrap();
    assert!(future.validate().is_err());
}

#[test]
fn shutdown_outcomes_have_distinct_installer_exit_codes_and_never_accept_activation_acknowledgements()
 {
    for (outcome, code) in [
        (ShutdownOutcome::Completed, 0),
        (ShutdownOutcome::NonInterruptible, 2),
        (ShutdownOutcome::DirtyDraft, 3),
        (ShutdownOutcome::ActiveTasks, 4),
        (ShutdownOutcome::Failed, 1),
    ] {
        assert_eq!(outcome.exit_code(), code);
        assert_eq!(
            ShutdownOutcome::from_wire(outcome.wire_code()).unwrap(),
            outcome
        );
    }
    assert_eq!(ShutdownOutcome::NotRunning.exit_code(), 0);
    for value in [0, 1, 15, 21, 255] {
        assert!(ShutdownOutcome::from_wire(value).is_err());
    }
}
