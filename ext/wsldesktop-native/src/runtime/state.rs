//! Shared backend state, single-flight refresh coordinators, and coalesced UI dispatch channel.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use async_channel::{Receiver, Sender};

use crate::api::{AppSettings, OnlineDistro, StreamMessage, WslSnapshot, WslcSnapshot};
use crate::platform::resolve_data_dir;
use crate::platform::telemetry::TelemetrySampler;
use crate::runtime::command::CommandLogRing;
use crate::runtime::diagnostics::SessionLogger;
use crate::runtime::tasks::TaskEngine;
use crate::wsl::KeepaliveManager;

static NEXT_INSTANCE_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_STREAM_ID: AtomicU64 = AtomicU64::new(1);

/// Events pushed from worker threads to the single engine-thread callback pump.
#[derive(Debug, Clone)]
pub enum UiEvent {
    /// Settings changed; emit latest snapshot.
    SettingsDirty,
    /// WSL snapshot changed; emit latest snapshot.
    WslDirty,
    /// WSLC snapshot changed; emit latest snapshot.
    WslcDirty,
    /// Task queue or history changed; emit latest snapshot.
    TasksDirty,
    /// Command log changed; emit latest snapshot.
    CommandLogDirty,
    /// Stream chunk targeting a registered stream ID (logs, events, or terminal).
    Stream {
        /// Stream subscription identifier.
        stream_id: u64,
        /// Batched message payload.
        message: StreamMessage,
    },
    /// Stream subscription finished; drop listener entry.
    StreamClosed {
        /// Stream subscription identifier.
        stream_id: u64,
    },
}

type Inflight<T> = Arc<(Mutex<Option<T>>, Condvar)>;

/// Single-flight coordinator ensuring concurrent callers share one in-flight refresh.
pub struct SingleFlight<T: Clone> {
    inflight: Mutex<Option<Inflight<T>>>,
}

impl<T: Clone> SingleFlight<T> {
    /// Creates an idle single-flight coordinator.
    pub fn new() -> Self {
        Self {
            inflight: Mutex::new(None),
        }
    }

    /// Runs `work` once for all concurrent callers, returning the shared result to waiters.
    pub fn execute(&self, work: impl FnOnce() -> T) -> T {
        let (slot, is_leader) = {
            let mut guard = self.inflight.lock().expect("single-flight lock");
            if let Some(existing) = guard.as_ref() {
                (existing.clone(), false)
            } else {
                let created = Arc::new((Mutex::new(None), Condvar::new()));
                *guard = Some(created.clone());
                (created, true)
            }
        };

        if !is_leader {
            let mut res = slot.0.lock().expect("single-flight slot lock");
            while res.is_none() {
                res = slot.1.wait(res).expect("single-flight wait");
            }
            return res.clone().expect("result set by leader");
        }

        let value = work();
        {
            let mut guard = self.inflight.lock().expect("single-flight lock");
            *guard = None;
        }
        {
            let mut res = slot.0.lock().expect("single-flight slot lock");
            *res = Some(value.clone());
            slot.1.notify_all();
        }
        value
    }
}

impl<T: Clone> Default for SingleFlight<T> {
    fn default() -> Self {
        Self::new()
    }
}

/// Thread-safe backend state shared across async tasks and background workers.
pub struct AppState {
    /// Unique identifier for engine-thread listener map scoping.
    pub instance_id: u64,
    /// Resolved persistent data directory (initialized lazily in `init()`).
    pub data_dir: Mutex<PathBuf>,
    /// Runtime storage mode (`"standard"`, `"portable"`, or `"custom"`).
    pub run_mode: Mutex<String>,
    /// Whether the engine-thread event pump is active.
    pub pump_started: AtomicBool,
    /// Current settings snapshot.
    pub settings: Mutex<AppSettings>,
    /// Cached WSL environment snapshot.
    pub wsl: Mutex<WslSnapshot>,
    /// Cached WSLC environment snapshot.
    pub wslc: Mutex<WslcSnapshot>,
    /// Single-flight coordinator for WSL refreshes.
    pub wsl_flight: SingleFlight<WslSnapshot>,
    /// Single-flight coordinator for WSLC refreshes.
    pub wslc_flight: SingleFlight<WslcSnapshot>,
    /// Task execution engine and lock manager.
    pub tasks: Arc<TaskEngine>,
    /// Redacted command log ring buffer.
    pub command_log: Arc<CommandLogRing>,
    /// Session file logger.
    pub logger: Arc<SessionLogger>,
    /// Win32 telemetry sampler.
    pub telemetry: Arc<TelemetrySampler>,
    /// Active WSL keepalive process handles.
    pub keepalives: Arc<KeepaliveManager>,
    /// Cached online WSL distribution catalog.
    pub catalog: Mutex<Option<Vec<OnlineDistro>>>,
    /// Sender side of the engine-thread UI dispatch queue.
    pub ui_tx: Sender<UiEvent>,
    /// Receiver side drained exclusively on the engine thread.
    pub ui_rx: Receiver<UiEvent>,
}

impl AppState {
    /// Constructs an idle state with zero blocking I/O.
    pub fn new() -> Arc<Self> {
        let (ui_tx, ui_rx) = async_channel::unbounded();
        let (default_dir, default_mode) = resolve_data_dir(None);
        let tasks = Arc::new(TaskEngine::new());
        let command_log = Arc::new(CommandLogRing::new());

        let state = Arc::new(Self {
            instance_id: NEXT_INSTANCE_ID.fetch_add(1, Ordering::Relaxed),
            data_dir: Mutex::new(default_dir),
            run_mode: Mutex::new(default_mode),
            pump_started: AtomicBool::new(false),
            settings: Mutex::new(AppSettings::default()),
            wsl: Mutex::new(WslSnapshot {
                status: "ready".to_owned(),
                ..Default::default()
            }),
            wslc: Mutex::new(WslcSnapshot {
                status: "standby".to_owned(),
                ..Default::default()
            }),
            wsl_flight: SingleFlight::new(),
            wslc_flight: SingleFlight::new(),
            tasks: tasks.clone(),
            command_log: command_log.clone(),
            logger: Arc::new(SessionLogger::new()),
            telemetry: Arc::new(TelemetrySampler::new()),
            keepalives: Arc::new(KeepaliveManager::new()),
            catalog: Mutex::new(None),
            ui_tx: ui_tx.clone(),
            ui_rx,
        });

        let tx_tasks = ui_tx.clone();
        tasks.set_on_change(Arc::new(move || {
            let _ = tx_tasks.try_send(UiEvent::TasksDirty);
        }));
        let tx_cmds = ui_tx;
        command_log.set_on_change(Arc::new(move || {
            let _ = tx_cmds.try_send(UiEvent::CommandLogDirty);
        }));
        let tasks_sink = tasks.clone();
        command_log.set_task_sink(Arc::new(move |entry| {
            tasks_sink.append_command_log(entry);
        }));

        state
    }

    /// Allocates a unique stream subscription ID.
    pub fn next_stream_id() -> u64 {
        NEXT_STREAM_ID.fetch_add(1, Ordering::Relaxed)
    }

    /// Returns a cloned copy of the resolved data directory.
    pub fn data_dir(&self) -> PathBuf {
        self.data_dir
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| std::env::temp_dir().join("wsldesktop"))
    }

    /// Returns the runtime mode string.
    pub fn run_mode(&self) -> String {
        self.run_mode
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| "standard".to_owned())
    }

    /// Emits a dirty event onto the engine-thread channel.
    pub fn notify(&self, event: UiEvent) {
        let _ = self.ui_tx.try_send(event);
    }

    /// Refreshes WSL snapshot with single-flight coalescing.
    pub fn refresh_wsl(&self) -> WslSnapshot {
        let snap = self.wsl_flight.execute(|| {
            let dir = self.data_dir();
            let keepalives = self.keepalives.active_names();
            crate::wsl::discover(&dir, &self.command_log, &keepalives)
        });
        if let Ok(mut g) = self.wsl.lock() {
            *g = snap.clone();
        }
        self.logger.log(
            "DEBUG",
            &format!(
                "WSL refresh: status={} distros={} migrations={}",
                snap.status,
                snap.distros.len(),
                snap.migrations.len()
            ),
        );
        self.notify(UiEvent::WslDirty);
        snap
    }

    /// Refreshes WSLC snapshot with single-flight coalescing.
    pub fn refresh_wslc(&self) -> WslcSnapshot {
        let snap = self
            .wslc_flight
            .execute(|| crate::wslc::discover(&self.command_log));
        if let Ok(mut g) = self.wslc.lock() {
            *g = snap.clone();
        }
        self.logger.log(
            "DEBUG",
            &format!(
                "WSLC refresh: status={} sessions={}",
                snap.status,
                snap.sessions.len()
            ),
        );
        self.notify(UiEvent::WslcDirty);
        snap
    }
}
