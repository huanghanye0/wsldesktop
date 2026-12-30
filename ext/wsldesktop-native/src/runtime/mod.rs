//! Application runtime services: state, task engine, settings, command log, diagnostics, and UI events.

pub mod autostart;
pub(crate) mod codec;
pub mod command;
pub mod diagnostics;
pub mod events;
pub mod host;
pub mod settings;
pub mod state;
pub mod tasks;
