use wsldesktop_core::{
    error::{DomainError, ErrorKind},
    ports::{
        CancellationToken, CommandRunner, CommandSpec, WslAction, WslEnvironment, WslGateway,
        WslSnapshot, WslcGateway, WslcResource,
    },
    resource_lock::WslcResourceKind,
    test_support::{FakeCommandRunner, FakeWslGateway, FakeWslcGateway},
};

#[test]
fn command_fake_records_calls_and_consumes_injected_failure_once() {
    let runner = FakeCommandRunner::default();
    runner.fail_next(DomainError::new(ErrorKind::CommandTimeout));
    let command = CommandSpec::new("wsl.exe").with_args(["--list", "--verbose"]);
    assert_eq!(
        runner
            .run(&command, &CancellationToken::default())
            .unwrap_err()
            .kind(),
        &ErrorKind::CommandTimeout
    );
    assert!(runner.run(&command, &CancellationToken::default()).is_ok());
    assert_eq!(runner.calls(), vec![command.clone(), command]);
}

#[test]
fn gateway_fake_supports_snapshot_builders_and_independent_action_spies() {
    let mut snapshot = WslSnapshot::default();
    snapshot.environment = WslEnvironment::Ready;
    let gateway = FakeWslGateway::default().with_snapshot(snapshot.clone());
    gateway
        .discovery()
        .fail_next(DomainError::new(ErrorKind::WslServiceUnavailable));
    let port: &dyn WslGateway = &gateway;
    assert_eq!(
        port.discover().unwrap_err().kind(),
        &ErrorKind::WslServiceUnavailable
    );
    assert_eq!(port.discover().unwrap(), snapshot);
    assert!(gateway.actions().calls().is_empty());
    let action = WslAction::Stop("Ubuntu".into());
    port.execute(&action, &CancellationToken::default())
        .unwrap();
    assert_eq!(gateway.actions().calls(), vec![action]);
}

#[test]
fn wslc_fake_returns_only_resources_in_the_requested_session() {
    let main = WslcResource::new("main", WslcResourceKind::Container, "id", "main-container");
    let other = WslcResource::new(
        "other",
        WslcResourceKind::Container,
        "id",
        "other-container",
    );
    let gateway = FakeWslcGateway::default().with_resources(vec![main.clone(), other]);
    assert_eq!(gateway.list_resources("main").unwrap(), vec![main]);
    assert_eq!(gateway.resources().calls(), vec![String::from("main")]);
}
