//! Native backend module (`wsldesktop-native`) for WSLDesktop.
//!
//! Exports `Backend`, `TerminalSession`, and `Format` to TSX screens.
//! This crate root declares module boundaries and the NSH export set only; domain
//! logic lives in `api`, `runtime`, `config`, `platform`, `wsl`, `wslc`, and `terminal`.

pub mod api;
pub mod config;
pub mod exports;
pub mod platform;
pub mod runtime;
pub mod terminal;
pub mod wsl;
pub mod wslc;

use nsh_core::prelude::{Registry, native_module};

use crate::exports::{Backend, Format, TerminalSession};

/// Registers the `wsldesktop-native` exports for TSX.
#[native_module("wsldesktop-native")]
fn native(registry: &mut Registry) {
    registry
        .class::<Backend>()
        .class::<TerminalSession>()
        .module::<Format>();
}
