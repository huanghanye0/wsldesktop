use crate::{lock_unpoisoned, truncate_utf8, write_io, wsl_config::is_reparse};
use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU8, AtomicU64, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tracing_subscriber::{
    filter::LevelFilter, fmt::MakeWriter, prelude::*, registry::Registry, reload,
};
use wsldesktop_core::{
    diagnostic::{LogLevel, redact_text},
    error::{DomainError, DomainResult, ErrorKind},
};

const FILE_LIMIT: usize = 10 * 1024 * 1024;
const EVENT_LIMIT: usize = 64 * 1024;
const CRASH_LIMIT: usize = 1024 * 1024;
static SESSION: OnceLock<Arc<SessionLogs>> = OnceLock::new();

pub struct SessionLogs {
    directory: PathBuf,
    dispatch: tracing::Dispatch,
    reload: reload::Handle<LevelFilter, Registry>,
    level: AtomicU8,
    worker: Arc<LogWorker>,
}
impl SessionLogs {
    pub fn new(directory: &Path, level: LogLevel) -> DomainResult<Self> {
        Self::with_clock(directory, level, SystemTime::now)
    }
    pub fn with_clock(
        directory: &Path,
        level: LogLevel,
        clock: impl Fn() -> SystemTime + Send + Sync + 'static,
    ) -> DomainResult<Self> {
        let state = FileLogs::new(directory, Arc::new(clock))?;
        let (sender, receiver) = mpsc::sync_channel(64);
        let dropped = Arc::new(AtomicU64::new(0));
        let lost = dropped.clone();
        let failure = Arc::new(Mutex::new(None));
        let report = failure.clone();
        let worker = std::thread::Builder::new()
            .name("local-logs".into())
            .spawn(move || {
                let mut state = state;
                while let Ok(message) = receiver.recv() {
                    match message {
                        LogMessage::Record(bytes) => {
                            let count = lost.swap(0, Ordering::Relaxed);
                            if count > 0 {
                                let _ = state.append(
                                    format!(
                                        "{count} log events dropped because the queue was full.\n"
                                    )
                                    .as_bytes(),
                                );
                            }
                            if let Err(error) = state.append(&bytes) {
                                *lock_unpoisoned(&report) = Some(error);
                            }
                        }
                        LogMessage::Flush(reply) => {
                            let result = state
                                .flush()
                                .and_then(|_| lock_unpoisoned(&report).clone().map_or(Ok(()), Err));
                            let _ = reply.send(result);
                        }
                        LogMessage::Crash(text, reply) => {
                            let _ = reply.send(state.crash(&text));
                        }
                        LogMessage::Stop => {
                            let _ = state.flush();
                            break;
                        }
                    }
                }
            })
            .map_err(|_| DomainError::new(ErrorKind::CommandFailed))?;
        let worker = Arc::new(LogWorker {
            sender,
            worker: Mutex::new(Some(worker)),
            dropped,
            failure,
        });
        let (filter, reload) = reload::Layer::new(level_filter(level));
        let subscriber = tracing_subscriber::registry().with(filter).with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(LogWriter(worker.clone())),
        );
        Ok(Self {
            directory: directory.to_owned(),
            dispatch: tracing::Dispatch::new(subscriber),
            reload,
            level: AtomicU8::new(level_code(level)),
            worker,
        })
    }
    pub fn level(&self) -> LogLevel {
        if self.level.load(Ordering::Acquire) == 1 {
            LogLevel::Debug
        } else {
            LogLevel::Info
        }
    }
    pub fn error(&self) -> Option<DomainError> {
        lock_unpoisoned(&self.worker.failure).clone()
    }
    pub fn set_level(&self, level: LogLevel) -> DomainResult<()> {
        self.reload
            .reload(level_filter(level))
            .map_err(|_| DomainError::new(ErrorKind::CommandFailed))?;
        self.level.store(level_code(level), Ordering::Release);
        Ok(())
    }
    pub fn with_default<R>(&self, run: impl FnOnce() -> R) -> R {
        tracing::dispatcher::with_default(&self.dispatch, run)
    }
    fn request<T>(
        &self,
        message: impl FnOnce(mpsc::SyncSender<DomainResult<T>>) -> LogMessage,
    ) -> DomainResult<T> {
        let (reply, receiver) = mpsc::sync_channel(1);
        self.worker
            .sender
            .send(message(reply))
            .map_err(|_| DomainError::new(ErrorKind::CommandFailed))?;
        receiver
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| DomainError::new(ErrorKind::CommandTimeout))?
    }
    pub fn flush(&self) -> DomainResult<()> {
        self.request(LogMessage::Flush)
    }
    pub fn record_crash(&self, text: &str) -> DomainResult<PathBuf> {
        let payload = bounded(redact_text(text), CRASH_LIMIT);
        self.request(|reply| LogMessage::Crash(payload, reply))
    }
    pub fn install_global(self) -> DomainResult<Arc<Self>> {
        tracing::dispatcher::set_global_default(self.dispatch.clone())
            .map_err(|_| DomainError::new(ErrorKind::CommandFailed))?;
        let logs = Arc::new(self);
        SESSION
            .set(logs.clone())
            .map_err(|_| DomainError::new(ErrorKind::CommandFailed))?;
        let owner = logs.clone();
        std::panic::set_hook(Box::new(move |panic| {
            let payload = panic
                .payload()
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| panic.payload().downcast_ref::<String>().map(String::as_str))
                .unwrap_or("Non-string panic payload");
            let mut text = format!(
                "WSLDesktop panic\n{}\n{}\n",
                panic
                    .location()
                    .map(ToString::to_string)
                    .unwrap_or_default(),
                redact_text(payload)
            );
            if let Ok(commands) = crate::command::command_log().try_lock() {
                for command in commands.entries().iter().rev().take(50) {
                    text.push_str(&format!("{command:?}\n"));
                }
            }
            if owner.record_crash(&text).is_err() {
                let _ = write_crash(&owner.directory, &bounded(redact_text(&text), CRASH_LIMIT));
            }
        }));
        tracing::info!(level = ?logs.level(), "WSLDesktop session started");
        Ok(logs)
    }
}
pub fn level() -> LogLevel {
    SESSION.get().map_or(LogLevel::Info, |logs| logs.level())
}
#[cfg(windows)]
pub(crate) fn local_privacy() -> DomainResult<wsldesktop_core::diagnostic::LocalPrivacy> {
    use crate::command::windows::query_win32_name;
    use windows::Win32::System::WindowsProgramming::{GetComputerNameW, GetUserNameW};
    Ok(wsldesktop_core::diagnostic::LocalPrivacy::new(
        &query_win32_name(GetUserNameW)?,
        &query_win32_name(GetComputerNameW)?,
        &crate::instance::current_user_sid()?,
    ))
}
pub fn set_level(level: LogLevel) -> DomainResult<()> {
    SESSION
        .get()
        .ok_or_else(|| DomainError::new(ErrorKind::UnsupportedCapability))?
        .set_level(level)
}
pub fn error() -> Option<DomainError> {
    SESSION.get().and_then(|logs| logs.error())
}
fn level_code(level: LogLevel) -> u8 {
    match level {
        LogLevel::Info => 0,
        LogLevel::Debug => 1,
    }
}
fn level_filter(level: LogLevel) -> LevelFilter {
    match level {
        LogLevel::Info => LevelFilter::INFO,
        LogLevel::Debug => LevelFilter::DEBUG,
    }
}

enum LogMessage {
    Record(Vec<u8>),
    Flush(mpsc::SyncSender<DomainResult<()>>),
    Crash(String, mpsc::SyncSender<DomainResult<PathBuf>>),
    Stop,
}
struct LogWorker {
    sender: mpsc::SyncSender<LogMessage>,
    worker: Mutex<Option<JoinHandle<()>>>,
    dropped: Arc<AtomicU64>,
    failure: Arc<Mutex<Option<DomainError>>>,
}
impl Drop for LogWorker {
    fn drop(&mut self) {
        let _ = self.sender.send(LogMessage::Stop);
        if let Some(worker) = self
            .worker
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            let _ = worker.join();
        }
    }
}
#[derive(Clone)]
struct LogWriter(Arc<LogWorker>);
impl<'a> MakeWriter<'a> for LogWriter {
    type Writer = LogEvent;
    fn make_writer(&'a self) -> Self::Writer {
        LogEvent {
            worker: self.0.clone(),
            bytes: Vec::new(),
        }
    }
}
struct LogEvent {
    worker: Arc<LogWorker>,
    bytes: Vec<u8>,
}
impl Write for LogEvent {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let count = bytes
            .len()
            .min(EVENT_LIMIT.saturating_sub(self.bytes.len()));
        self.bytes.extend_from_slice(&bytes[..count]);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Drop for LogEvent {
    fn drop(&mut self) {
        let mut text = bounded(
            redact_text(&String::from_utf8_lossy(&self.bytes)),
            EVENT_LIMIT - 1,
        );
        if !text.ends_with('\n') {
            text.push('\n');
        }
        if self
            .worker
            .sender
            .try_send(LogMessage::Record(text.into_bytes()))
            .is_err()
        {
            self.worker.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
}

struct FileLogs {
    directory: PathBuf,
    current: Option<(u64, usize, File, PathBuf)>,
    clock: Arc<dyn Fn() -> SystemTime + Send + Sync>,
    #[cfg(windows)]
    _pinned: crate::elevated::PinnedDirectory,
}
impl FileLogs {
    fn new(
        directory: &Path,
        clock: Arc<dyn Fn() -> SystemTime + Send + Sync>,
    ) -> DomainResult<Self> {
        #[cfg(windows)]
        let pinned = crate::elevated::PinnedDirectory::open(directory, true)?;
        #[cfg(not(windows))]
        std::fs::create_dir_all(directory).map_err(|e| write_io(directory, e))?;
        prune(directory, &[])?;
        Ok(Self {
            directory: directory.to_owned(),
            current: None,
            clock,
            #[cfg(windows)]
            _pinned: pinned,
        })
    }
    fn append(&mut self, bytes: &[u8]) -> DomainResult<()> {
        let now = (self.clock)();
        let day = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() / 86_400;
        if self
            .current
            .as_ref()
            .is_none_or(|(current_day, length, _, _)| {
                *current_day != day || *length + bytes.len() > FILE_LIMIT
            })
        {
            self.current = None;
            let (file, path) = new_file(&self.directory, &format!("app-{day:010}"), now)?;
            self.current = Some((day, 0, file, path));
            prune(&self.directory, &[&self.current.as_ref().unwrap().3])?;
        }
        let (_, length, file, path) = self.current.as_mut().unwrap();
        if let Err(error) = file.write_all(bytes) {
            let error = write_io(path, error);
            self.current = None;
            return Err(error);
        }
        *length += bytes.len();
        Ok(())
    }
    fn flush(&mut self) -> DomainResult<()> {
        if let Some((_, _, file, path)) = self.current.as_mut() {
            file.flush().map_err(|e| write_io(path, e))?;
        }
        Ok(())
    }
    fn crash(&mut self, text: &str) -> DomainResult<PathBuf> {
        let path = write_crash(&self.directory, text)?;
        let mut protected = vec![path.as_path()];
        if let Some((_, _, _, current)) = &self.current {
            protected.push(current.as_path());
        }
        prune(&self.directory, &protected)?;
        Ok(path)
    }
}
fn new_file(directory: &Path, prefix: &str, now: SystemTime) -> DomainResult<(File, PathBuf)> {
    let stamp = now
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    for sequence in 0..1000 {
        let path = directory.join(format!("{prefix}-{stamp:020}-{sequence:04}.log"));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((file, path)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(write_io(&path, error)),
        }
    }
    Err(DomainError::new(ErrorKind::CommandFailed))
}
fn write_crash(directory: &Path, text: &str) -> DomainResult<PathBuf> {
    let (mut file, path) = new_file(directory, "crash", SystemTime::now())?;
    file.write_all(text.as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(|e| write_io(&path, e))?;
    Ok(path)
}
fn prune(directory: &Path, protected: &[&Path]) -> DomainResult<()> {
    let mut files = Vec::new();
    for (ix, entry) in std::fs::read_dir(directory)
        .map_err(|e| write_io(directory, e))?
        .enumerate()
    {
        if ix >= 10_000 {
            return Err(DomainError::new(ErrorKind::SerializationFailed));
        }
        let entry = entry.map_err(|e| write_io(directory, e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".log") || !(name.starts_with("app-") || name.starts_with("crash-")) {
            continue;
        }
        let metadata =
            std::fs::symlink_metadata(entry.path()).map_err(|e| write_io(&entry.path(), e))?;
        if !metadata.is_file() || is_reparse(&metadata) {
            continue;
        }
        files.push((entry.path(), metadata.len(), name.starts_with("crash-")));
    }
    files.sort_by(|left, right| left.0.cmp(&right.0));
    while files.len() > 5
        || files.iter().map(|entry| entry.1).sum::<u64>() > 50 * 1024 * 1024
        || files.iter().filter(|entry| entry.2).count() > 3
    {
        let crash_count = files.iter().filter(|entry| entry.2).count();
        let victim = files.iter().position(|entry| {
            !protected.contains(&entry.0.as_path())
                && (if crash_count > 3 { entry.2 } else { !entry.2 })
        });
        let Some(ix) = victim else {
            break;
        };
        let (path, _, _) = files.remove(ix);
        std::fs::remove_file(&path).map_err(|e| write_io(&path, e))?;
    }
    Ok(())
}
fn bounded(mut text: String, limit: usize) -> String {
    let len = truncate_utf8(&text, limit).len();
    text.truncate(len);
    text
}
