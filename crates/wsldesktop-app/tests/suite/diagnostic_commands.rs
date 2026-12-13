use crate::support::{ServiceSetup, TestDir, install_coordinator, wait_until};
use gpui_kit::TestAppContext;
use std::sync::Arc;
use wsldesktop_core::{
    diagnostic::CommandOrigin,
    error::DomainResult,
    ports::{CancellationToken, CommandOutput, CommandRunner, CommandSpec},
    test_support::{FakeDiskMetadataPort, FakeRegistryPort},
};

struct FixtureRunner;
impl CommandRunner for FixtureRunner {
    fn run(
        &self,
        command: &CommandSpec,
        cancellation: &CancellationToken,
    ) -> DomainResult<CommandOutput> {
        wsldesktop_adapters::command::Win32CommandRunner.run(
            &command
                .clone()
                .with_args([
                    "--exact",
                    "suite::diagnostic_commands::discovery_fixture",
                    "--nocapture",
                ])
                .with_env("WSLDESKTOP_DISCOVERY_FIXTURE", "1"),
            cancellation,
        )
    }
}

#[gpui_kit::test]
fn automatic_wsl_polling_and_manual_refresh_keep_their_distinct_command_origins(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let dir = TestDir::new();
    let gateway = Arc::new(wsldesktop_adapters::wsl::NativeWslGateway::new(
        Arc::new(FixtureRunner),
        Arc::new(FakeRegistryPort::default()),
        Arc::new(FakeDiskMetadataPort::default()),
        std::env::current_exe().unwrap(),
    ));
    let coordinator = install_coordinator(
        cx,
        &dir,
        ServiceSetup {
            wsl: gateway,
            ..Default::default()
        },
    );
    let store = coordinator.read_with(cx, |c, _| c.stores().wsl().clone());
    for expected in [CommandOrigin::BackgroundProbe, CommandOrigin::UserOperation] {
        store.update(cx, |store, cx| match expected {
            CommandOrigin::BackgroundProbe => store.poll_refresh(cx),
            CommandOrigin::UserOperation => store.request_refresh(cx),
        });
        wait_until(cx, "discovery", |cx| {
            store.read_with(cx, |s, _| !s.is_refreshing())
        });
        store.read_with(cx, |s, _| {
            assert_eq!(s.error().unwrap().diagnostic().unwrap().origin(), expected);
        });
    }
}

#[test]
fn discovery_fixture() {
    if std::env::var_os("WSLDESKTOP_DISCOVERY_FIXTURE").is_some() {
        eprintln!("WSL_E_SERVICE_UNAVAILABLE");
        std::process::exit(1);
    }
}
