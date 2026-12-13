mod support;

mod suite {
    pub mod command_runner;
    pub mod configuration;
    pub mod diagnostic_logging;
    #[cfg(windows)]
    pub mod disk_telemetry;
    pub mod elevated_startup;
    #[cfg(windows)]
    pub mod instance_window;
    pub mod terminal_update;
    pub mod wsl_gateway;
    pub mod wslc_gateway;
}

#[cfg(windows)]
#[test]
#[ignore]
fn fixture_process() {
    suite::command_runner::run_fixture_process();
}

#[cfg(windows)]
#[test]
#[ignore = "subprocess contract helper"]
fn installer_shutdown_child_host() {
    suite::instance_window::run_shutdown_child_host();
}

#[test]
fn panic_fixture() {
    suite::diagnostic_logging::run_panic_fixture();
}
