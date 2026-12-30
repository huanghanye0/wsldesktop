//! NSH export boundary: `Backend`, `TerminalSession`, and `Format`.
//!
//! The `#[class]`/`#[module]` proc macros generate one trait implementation per
//! type, so exported members stay grouped here while domain logic lives in
//! `runtime`, `config`, `platform`, `wsl`, `wslc`, and `terminal`.

mod backend;
mod format;
mod terminal_session;

pub use backend::Backend;
pub use format::Format;
pub use terminal_session::TerminalSession;
