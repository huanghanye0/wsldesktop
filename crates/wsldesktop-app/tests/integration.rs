mod support;
mod suite {
    pub mod app_autostart;
    pub mod coordinator;
    pub mod desktop;
    #[cfg(windows)]
    pub mod diagnostic_commands;
    pub mod overview;
    pub mod shell;
    pub mod tray;
    pub mod updates;
    pub mod workload_autostart;
    pub mod wsl_discovery;
    pub mod wsl_install;
    pub mod wsl_lifecycle;
    pub mod wsl_migration;
    pub mod wsl_ui;
    pub mod wslc_inspector;
    pub mod wslc_resource_commands;
    pub mod wslc_store;
    pub mod wslc_sync;
    pub mod wslc_transfer;
    pub mod wslc_ui;
}
