#![forbid(unsafe_code)]

pub mod app_data_dir;
pub mod configuration;
pub mod diagnostic;
pub mod diagnostic_bundle;
pub mod error;
pub mod instance;
pub mod log_ring;
pub mod migration;
pub mod persistence;
pub mod ports;
pub mod resource_lock;
pub mod settings;
pub mod task;
pub mod task_engine;
pub mod telemetry;
pub mod terminal_screen;
pub mod tray;
pub mod virtual_disk;
pub mod wsl;
pub mod wsl_config;
pub mod wsl_install;
pub mod wsl_lifecycle;
pub mod wslc;

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
