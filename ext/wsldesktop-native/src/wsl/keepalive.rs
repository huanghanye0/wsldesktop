//! WSL keepalive child process handles held open via stdin.

use std::collections::HashMap;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::platform::system32_path;

use super::validate_distro_name;

/// Manages WSL keepalive child processes held open via stdin pipe.
pub struct KeepaliveManager {
    next_id: AtomicU64,
    entries: Mutex<HashMap<u64, (String, ChildStdin, Child)>>,
}

impl KeepaliveManager {
    /// Creates an empty keepalive manager.
    pub fn new() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            entries: Mutex::new(HashMap::new()),
        }
    }

    /// Starts a keepalive session for `distro` and returns its handle ID.
    pub fn start(&self, distro: &str) -> Result<u64, String> {
        validate_distro_name(distro)?;
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let mut child = Command::new(system32_path("wsl.exe"))
                .args([
                    "--distribution",
                    distro,
                    "--exec",
                    "/bin/sh",
                    "-c",
                    "read -r wsldesktop_keepalive",
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("ERR_COMMAND_FAILED: failed to start keepalive: {e}"))?;
            let stdin = child
                .stdin
                .take()
                .ok_or_else(|| "ERR_IO: missing keepalive stdin".to_owned())?;
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            if let Ok(mut guard) = self.entries.lock() {
                guard.insert(id, (distro.to_owned(), stdin, child));
            }
            Ok(id)
        }
        #[cfg(not(windows))]
        {
            Err("ERR_UNSUPPORTED_PLATFORM: keepalive requires Windows".to_owned())
        }
    }

    /// Releases a keepalive handle by closing stdin and reaping the process.
    pub fn release(&self, id: u64) {
        let removed = self.entries.lock().ok().and_then(|mut g| g.remove(&id));
        if let Some((_, stdin, mut child)) = removed {
            drop(stdin);
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Returns active keepalive distro names.
    pub fn active_names(&self) -> Vec<String> {
        self.entries
            .lock()
            .map(|g| g.values().map(|(name, _, _)| name.clone()).collect())
            .unwrap_or_default()
    }

    /// Releases all keepalive handles on shutdown.
    pub fn release_all(&self) {
        let items: Vec<(String, ChildStdin, Child)> = self
            .entries
            .lock()
            .map(|mut g| g.drain().map(|(_, v)| v).collect())
            .unwrap_or_default();
        for (_, stdin, mut child) in items {
            drop(stdin);
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Default for KeepaliveManager {
    fn default() -> Self {
        Self::new()
    }
}
