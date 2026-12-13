use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AppAutostartStatus {
    NotRegistered,
    Enabled,
    Disabled,
    #[default]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppAutostartRegistration {
    status: AppAutostartStatus,
    other_executable: Option<PathBuf>,
}
impl AppAutostartRegistration {
    pub fn new(status: AppAutostartStatus) -> Self {
        Self {
            status,
            other_executable: None,
        }
    }
    pub fn with_other_executable(mut self, executable: impl Into<PathBuf>) -> Self {
        self.other_executable = Some(executable.into());
        self
    }
    pub fn status(&self) -> AppAutostartStatus {
        self.status
    }
    pub fn other_executable(&self) -> Option<&std::path::Path> {
        self.other_executable.as_deref()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OverviewStatus {
    autostart: AppAutostartStatus,
    crash_logs: Vec<String>,
}
impl OverviewStatus {
    pub fn with_autostart(mut self, status: AppAutostartStatus) -> Self {
        self.autostart = status;
        self
    }
    pub fn autostart(&self) -> AppAutostartStatus {
        self.autostart
    }
    pub fn with_crash_logs(mut self, names: impl IntoIterator<Item = String>) -> Self {
        self.crash_logs = names.into_iter().collect();
        self
    }
    pub fn crash_logs(&self) -> &[String] {
        &self.crash_logs
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TelemetryRequest {
    disk_roots: Vec<PathBuf>,
    storage_paths: Vec<StoragePath>,
    active_wslc_sessions: Vec<String>,
}

impl TelemetryRequest {
    pub fn with_disk_roots(mut self, roots: impl IntoIterator<Item = PathBuf>) -> Self {
        self.disk_roots = roots.into_iter().collect();
        self
    }
    pub fn disk_roots(&self) -> &[PathBuf] {
        &self.disk_roots
    }
    pub fn with_storage_paths(mut self, paths: impl IntoIterator<Item = StoragePath>) -> Self {
        self.storage_paths = paths.into_iter().collect();
        self
    }
    pub fn storage_paths(&self) -> &[StoragePath] {
        &self.storage_paths
    }
    pub fn with_active_wslc_sessions(mut self, sessions: impl IntoIterator<Item = String>) -> Self {
        self.active_wslc_sessions = sessions.into_iter().collect();
        self
    }
    pub fn active_wslc_sessions(&self) -> &[String] {
        &self.active_wslc_sessions
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum StorageEngine {
    Wsl,
    Wslc,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoragePath {
    engine: StorageEngine,
    path: PathBuf,
    session_collection: bool,
}

impl StoragePath {
    pub fn new(engine: StorageEngine, path: PathBuf) -> Self {
        Self {
            engine,
            path,
            session_collection: false,
        }
    }
    pub fn wslc_sessions(path: PathBuf) -> Self {
        Self {
            engine: StorageEngine::Wslc,
            path,
            session_collection: true,
        }
    }
    pub fn is_session_collection(&self) -> bool {
        self.session_collection
    }
    pub fn engine(&self) -> StorageEngine {
        self.engine
    }
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TelemetryWorkload {
    Wsl,
    WslcSession(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessCpuSample {
    pid: u32,
    created_100ns: u64,
    workload: TelemetryWorkload,
    cpu_time_100ns: u64,
}

impl ProcessCpuSample {
    pub fn new(
        pid: u32,
        created_100ns: u64,
        workload: TelemetryWorkload,
        cpu_time_100ns: u64,
    ) -> Self {
        Self {
            pid,
            created_100ns,
            workload,
            cpu_time_100ns,
        }
    }
    pub fn pid(&self) -> u32 {
        self.pid
    }
    pub fn created_100ns(&self) -> u64 {
        self.created_100ns
    }
    pub fn workload(&self) -> &TelemetryWorkload {
        &self.workload
    }
    pub fn cpu_time_100ns(&self) -> u64 {
        self.cpu_time_100ns
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostCpuSample {
    total_time_100ns: u64,
    idle_time_100ns: u64,
    processes: Vec<ProcessCpuSample>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CpuPercentages {
    host: Option<f64>,
    wsl: Option<f64>,
    wslc: Option<f64>,
}

impl CpuPercentages {
    pub fn host_percent(&self) -> Option<f64> {
        self.host
    }
    pub fn wsl_percent(&self) -> Option<f64> {
        self.wsl
    }
    pub fn wslc_percent(&self) -> Option<f64> {
        self.wslc
    }
}

impl HostCpuSample {
    pub fn new(
        total_time_100ns: u64,
        idle_time_100ns: u64,
        processes: Vec<ProcessCpuSample>,
    ) -> Self {
        Self {
            total_time_100ns,
            idle_time_100ns,
            processes,
        }
    }
    pub fn total_time_100ns(&self) -> u64 {
        self.total_time_100ns
    }
    pub fn idle_time_100ns(&self) -> u64 {
        self.idle_time_100ns
    }
    pub fn processes(&self) -> &[ProcessCpuSample] {
        &self.processes
    }
    pub fn percentages_since(&self, previous: Option<&Self>) -> CpuPercentages {
        let Some(previous) = previous else {
            return CpuPercentages::default();
        };
        let Some(total) = self
            .total_time_100ns
            .checked_sub(previous.total_time_100ns)
            .filter(|total| *total > 0)
        else {
            return CpuPercentages::default();
        };
        let Some(idle) = self
            .idle_time_100ns
            .checked_sub(previous.idle_time_100ns)
            .filter(|idle| *idle <= total)
        else {
            return CpuPercentages::default();
        };
        CpuPercentages {
            host: Some((total - idle) as f64 * 100. / total as f64),
            wsl: self.workload_percent(previous, total, false),
            wslc: self.workload_percent(previous, total, true),
        }
    }
    fn workload_percent(&self, previous: &Self, total: u64, wslc: bool) -> Option<f64> {
        let mut delta = 0u64;
        let mut found = false;
        for process in self
            .processes
            .iter()
            .filter(|process| matches!(process.workload, TelemetryWorkload::WslcSession(_)) == wslc)
        {
            found = true;
            let old = previous.processes.iter().find(|old| {
                old.pid == process.pid
                    && old.created_100ns == process.created_100ns
                    && old.workload == process.workload
            })?;
            delta = delta.checked_add(process.cpu_time_100ns.checked_sub(old.cpu_time_100ns)?)?;
        }
        found.then(|| (delta as f64 * 100. / total as f64).clamp(0., 100.))
    }
}
