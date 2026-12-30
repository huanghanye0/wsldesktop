//! Integrated ConPTY terminal session export.

use std::sync::Arc;

use nsh_core::prelude::*;

use crate::terminal::ConPtyInner;

/// Interactive ConPTY terminal session backed by a dedicated job-managed child process.
#[class]
pub struct TerminalSession {
    inner: Arc<ConPtyInner>,
}

impl TerminalSession {
    pub(crate) fn from_conpty(inner: Arc<ConPtyInner>) -> Self {
        Self { inner }
    }
}

#[class]
impl TerminalSession {
    /// Writes UTF-8 input text to the pseudo-console input queue.
    pub fn write(&self, data: String) -> Result<(), String> {
        self.inner.write(&data)
    }

    /// Resizes the pseudo-console grid (clamped to 20..500 columns and 5..200 rows).
    pub fn resize(&self, cols: u32, rows: u32) -> Result<(), String> {
        self.inner.resize(cols, rows)
    }

    /// Closes the pseudo-console and terminates its child process tree.
    pub fn close(&self) {
        self.inner.close();
    }
}
