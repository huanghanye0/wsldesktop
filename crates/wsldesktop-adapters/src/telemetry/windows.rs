use super::ProcessSample;
use crate::{
    command::windows::{compressed_file_size, eq_utf16_ascii_lower, wide_os, win32_err},
    invalid_path, is_not_found_domain_error, read_io,
    wsl_config::is_reparse,
};
use std::{
    cell::RefCell,
    collections::BTreeSet,
    marker::PhantomData,
    mem::{align_of, size_of},
    ops::ControlFlow,
    path::{Component, Path, PathBuf, Prefix},
};
use windows::{
    Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation},
    Win32::{
        Foundation::{FILETIME, STATUS_INFO_LENGTH_MISMATCH},
        Storage::FileSystem::GetDiskFreeSpaceExW,
        System::{
            SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
            Threading::GetSystemTimes,
            WindowsProgramming::SYSTEM_PROCESS_INFORMATION,
        },
    },
    core::PCWSTR,
};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind, IoOperation},
    ports::{DiskTelemetry, HostTelemetrySnapshot},
    telemetry::{
        HostCpuSample, ProcessCpuSample, StorageEngine, TelemetryRequest, TelemetryWorkload,
    },
};

thread_local! {
    static PROCESS_BUFFER: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn sample(request: &TelemetryRequest) -> DomainResult<HostTelemetrySnapshot> {
    let mut memory = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    unsafe { GlobalMemoryStatusEx(&mut memory) }.map_err(|_| invalid_sample())?;
    let (wsl_memory_bytes, wslc_memory_bytes, cpu) = sample_workload_processes(request)?;
    let (mut idle, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }
        .map_err(|_| invalid_sample())?;
    let ticks =
        |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    let total = ticks(kernel)
        .checked_add(ticks(user))
        .ok_or_else(invalid_sample)?;
    let mut snapshot = HostTelemetrySnapshot::default();
    snapshot.memory_total_bytes = memory.ullTotalPhys;
    snapshot.memory_available_bytes = memory.ullAvailPhys;
    snapshot.wsl_memory_bytes = wsl_memory_bytes;
    snapshot.wslc_memory_bytes = wslc_memory_bytes;
    snapshot.cpu_sample = Some(HostCpuSample::new(total, ticks(idle), cpu));
    let mut roots = BTreeSet::new();
    for path in request.disk_roots() {
        match drive_root(path) {
            Ok(root) => {
                roots.insert(root);
            }
            Err(error) => snapshot.warnings.push(error),
        }
    }
    for root in roots {
        let wide = wide_os(root.as_os_str());
        let (mut free_bytes, mut total_bytes) = (0, 0);
        if let Err(error) = unsafe {
            GetDiskFreeSpaceExW(
                PCWSTR(wide.as_ptr()),
                Some(&mut free_bytes),
                Some(&mut total_bytes),
                None,
            )
        } {
            snapshot
                .warnings
                .push(DomainError::new(ErrorKind::IoFailure {
                    operation: IoOperation::Read,
                    path: root,
                    code: Some(win32_err(error)),
                }));
            continue;
        }
        let mut disk = DiskTelemetry::default();
        disk.root = root;
        disk.free_bytes = free_bytes;
        disk.total_bytes = total_bytes;
        snapshot.disks.push(disk);
    }
    let mut seen = BTreeSet::new();
    let mut failed = BTreeSet::new();
    for storage in request.storage_paths() {
        if failed.contains(&storage.engine()) {
            continue;
        }
        let total = match storage.engine() {
            StorageEngine::Wsl => &mut snapshot.wsl_storage_bytes,
            StorageEngine::Wslc => &mut snapshot.wslc_storage_bytes,
        };
        let bytes = if storage.is_session_collection() {
            session_storage_bytes(storage.engine(), storage.path(), &mut seen)
        } else {
            single_storage_bytes(storage.engine(), storage.path(), &mut seen)
        };
        match bytes {
            Ok(bytes) => {
                *total = Some(
                    total
                        .unwrap_or(0)
                        .checked_add(bytes)
                        .ok_or_else(invalid_sample)?,
                );
            }
            Err(error) => {
                *total = None;
                failed.insert(storage.engine());
                snapshot.warnings.push(error);
            }
        }
    }
    Ok(snapshot)
}

fn allow_missing<T>(result: DomainResult<T>) -> DomainResult<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if is_not_found_domain_error(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

fn add_pinned_file_bytes(
    engine: StorageEngine,
    path: &Path,
    seen: &mut BTreeSet<(StorageEngine, String)>,
    total: &mut u64,
) -> DomainResult<()> {
    if seen.insert((engine, path.to_string_lossy().to_lowercase())) {
        *total = total
            .checked_add(storage_size_in_pinned_parent(path)?)
            .ok_or_else(invalid_sample)?;
    }
    Ok(())
}

fn single_storage_bytes(
    engine: StorageEngine,
    path: &Path,
    seen: &mut BTreeSet<(StorageEngine, String)>,
) -> DomainResult<u64> {
    crate::wsl::validate_host_path(path)?;
    let Some(_parent) = allow_missing(crate::wsl_config::pin_parent(path))? else {
        return Ok(0);
    };
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(read_io(path, error)),
    };
    let mut bytes = 0u64;
    if !metadata.is_dir() {
        add_pinned_file_bytes(engine, path, seen, &mut bytes)?;
        return Ok(bytes);
    }
    let _root = crate::elevated::PinnedDirectory::open(path, false)?;
    for name in ["storage.vhdx", "swap.vhdx"] {
        add_pinned_file_bytes(engine, &path.join(name), seen, &mut bytes)?;
    }
    let volumes = path.join("volumes");
    let Some(_volumes) = allow_missing(crate::elevated::PinnedDirectory::open(&volumes, false))?
    else {
        return Ok(bytes);
    };
    for (ix, entry) in std::fs::read_dir(&volumes)
        .map_err(|e| read_io(&volumes, e))?
        .enumerate()
    {
        if ix >= 10_000 {
            return Err(invalid_sample());
        }
        let entry_path = entry.map_err(|e| read_io(&volumes, e))?.path();
        if entry_path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("vhdx"))
        {
            add_pinned_file_bytes(engine, &entry_path, seen, &mut bytes)?;
        }
    }
    Ok(bytes)
}

fn session_storage_bytes(
    engine: StorageEngine,
    path: &Path,
    seen: &mut BTreeSet<(StorageEngine, String)>,
) -> DomainResult<u64> {
    crate::wsl::validate_host_path(path)?;
    let Some(_root) = allow_missing(crate::elevated::PinnedDirectory::open(path, false))? else {
        return Ok(0);
    };
    let mut bytes = 0u64;
    let mut file_count = 0usize;
    for (ix, entry) in std::fs::read_dir(path)
        .map_err(|e| read_io(path, e))?
        .enumerate()
    {
        if ix >= 10_000 {
            return Err(invalid_sample());
        }
        let entry = entry.map_err(|e| read_io(path, e))?;
        let entry_path = entry.path();
        if entry
            .file_type()
            .map_err(|e| read_io(&entry_path, e))?
            .is_dir()
        {
            let before = seen.len();
            let sub_bytes = single_storage_bytes(engine, &entry_path, seen)?;
            file_count += seen.len().saturating_sub(before).max(2);
            if file_count > 10_000 {
                return Err(invalid_sample());
            }
            bytes = bytes.checked_add(sub_bytes).ok_or_else(invalid_sample)?;
        }
    }
    Ok(bytes)
}

fn storage_size_in_pinned_parent(path: &Path) -> DomainResult<u64> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    let file = match std::fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(read_io(path, error)),
    };
    let metadata = file.metadata().map_err(|e| read_io(path, e))?;
    if !metadata.is_file() || is_reparse(&metadata) {
        return Err(invalid_path(path));
    }
    compressed_file_size(&wide_os(path.as_os_str())).map_err(|_| invalid_sample())
}

fn drive_root(path: &Path) -> DomainResult<PathBuf> {
    crate::wsl::validate_host_path(path)?;
    if let Some(Component::Prefix(prefix)) = path.components().next()
        && let Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) = prefix.kind()
    {
        return Ok(PathBuf::from(format!(
            "{}:\\",
            char::from(drive.to_ascii_uppercase())
        )));
    }
    Err(invalid_path(path))
}

fn invalid_sample() -> DomainError {
    DomainError::new(ErrorKind::CommandFailed)
}

fn with_process_information<T>(
    decode: impl FnOnce(&[u64], usize) -> DomainResult<T>,
) -> DomainResult<T> {
    PROCESS_BUFFER.with(|cell| {
        let mut buffer = cell.borrow_mut();
        if buffer.is_empty() {
            buffer.resize(128 * 1024, 0);
        }
        let mut result = None;
        for _ in 0..8 {
            let capacity =
                u32::try_from(buffer.len() * size_of::<u64>()).map_err(|_| invalid_sample())?;
            let mut length = 0;
            let status = unsafe {
                NtQuerySystemInformation(
                    SystemProcessInformation,
                    buffer.as_mut_ptr().cast(),
                    capacity,
                    &mut length,
                )
            };
            if status == STATUS_INFO_LENGTH_MISMATCH {
                let required = usize::try_from(length)
                    .map_err(|_| invalid_sample())?
                    .checked_add(64 * 1024)
                    .ok_or_else(invalid_sample)?
                    .max(buffer.len() * size_of::<u64>() * 2);
                if required > 64 * 1024 * 1024 {
                    return Err(invalid_sample());
                }
                buffer.resize(required.div_ceil(size_of::<u64>()), 0);
                continue;
            }
            if status.0 < 0 {
                return Err(invalid_sample());
            }
            let length = usize::try_from(length).map_err(|_| invalid_sample())?;
            if length == 0 || length > capacity as usize {
                return Err(invalid_sample());
            }
            result = Some(decode(&buffer, length));
            if buffer.len() * size_of::<u64>() > 8 * 1024 * 1024 && length < 4 * 1024 * 1024 {
                buffer.truncate((length + 128 * 1024).div_ceil(size_of::<u64>()));
                buffer.shrink_to_fit();
            }
            break;
        }
        result.unwrap_or_else(|| Err(invalid_sample()))
    })
}

struct ProcessEntry<'a> {
    raw: SYSTEM_PROCESS_INFORMATION,
    start: usize,
    end: usize,
    _buffer: PhantomData<&'a [u64]>,
}

impl<'a> ProcessEntry<'a> {
    fn pid(&self) -> DomainResult<u32> {
        u32::try_from(self.raw.UniqueProcessId.0 as usize).map_err(|_| invalid_sample())
    }
    fn field(&self, index: usize) -> u64 {
        u64::from_le_bytes(self.raw.Reserved1[index..index + 8].try_into().unwrap())
    }
    fn image_units(&self) -> DomainResult<&'a [u16]> {
        let bytes = usize::from(self.raw.ImageName.Length);
        if bytes == 0 {
            return Ok(&[]);
        }
        let address = self.raw.ImageName.Buffer.0 as usize;
        if !bytes.is_multiple_of(2)
            || bytes > usize::from(self.raw.ImageName.MaximumLength)
            || !address.is_multiple_of(align_of::<u16>())
            || address < self.start
            || address > self.end
            || bytes > self.end - address
        {
            return Err(invalid_sample());
        }
        Ok(unsafe { std::slice::from_raw_parts(self.raw.ImageName.Buffer.0, bytes / 2) })
    }
    fn into_sample(self) -> DomainResult<ProcessSample> {
        let units = self.image_units()?;
        Ok(ProcessSample {
            pid: self.pid()?,
            session_id: self.raw.SessionId,
            name: if units.is_empty() {
                String::new()
            } else {
                String::from_utf16_lossy(units)
            },
            private_working_set_bytes: self.field(0),
            working_set_bytes: self.raw.WorkingSetSize as u64,
            created_100ns: self.field(24),
            kernel_time_100ns: self.field(40),
            user_time_100ns: self.field(32),
        })
    }
}

fn walk_processes(
    buffer: &[u64],
    length: usize,
    mut visit: impl FnMut(ProcessEntry<'_>) -> DomainResult<ControlFlow<()>>,
) -> DomainResult<()> {
    let pointer = buffer.as_ptr().cast::<u8>();
    let start = pointer as usize;
    let end = start.checked_add(length).ok_or_else(invalid_sample)?;
    let mut offset = 0usize;
    loop {
        if offset
            .checked_add(size_of::<SYSTEM_PROCESS_INFORMATION>())
            .is_none_or(|next| next > length)
        {
            return Err(invalid_sample());
        }
        let raw = unsafe {
            pointer
                .add(offset)
                .cast::<SYSTEM_PROCESS_INFORMATION>()
                .read_unaligned()
        };
        let next_offset = raw.NextEntryOffset;
        if visit(ProcessEntry {
            raw,
            start,
            end,
            _buffer: PhantomData,
        })?
        .is_break()
        {
            return Ok(());
        }
        if next_offset == 0 {
            return Ok(());
        }
        let stride = usize::try_from(next_offset).map_err(|_| invalid_sample())?;
        if stride < size_of::<SYSTEM_PROCESS_INFORMATION>() {
            return Err(invalid_sample());
        }
        offset = offset.checked_add(stride).ok_or_else(invalid_sample)?;
    }
}

pub(super) fn processes() -> DomainResult<Vec<ProcessSample>> {
    with_process_information(|buffer, length| {
        let mut processes = Vec::new();
        walk_processes(buffer, length, |entry| {
            processes.push(entry.into_sample()?);
            Ok(ControlFlow::Continue(()))
        })?;
        Ok(processes)
    })
}

pub(super) fn process_by_pid(target_pid: u32) -> DomainResult<Option<ProcessSample>> {
    with_process_information(|buffer, length| {
        let mut found = None;
        walk_processes(buffer, length, |entry| {
            if entry.pid()? == target_pid {
                found = Some(entry.into_sample()?);
                return Ok(ControlFlow::Break(()));
            }
            Ok(ControlFlow::Continue(()))
        })?;
        Ok(found)
    })
}

fn match_workload_utf16(units: &[u16], sessions: &[(&str, Vec<u16>)]) -> Option<TelemetryWorkload> {
    let stem = if units.len() >= 4 && eq_utf16_ascii_lower(&units[units.len() - 4..], b".exe") {
        &units[..units.len() - 4]
    } else {
        units
    };
    if stem.len() < 5 || !eq_utf16_ascii_lower(&stem[..5], b"vmmem") {
        return None;
    }
    let suffix = &stem[5..];
    if suffix.is_empty() || eq_utf16_ascii_lower(suffix, b"wsl") {
        return Some(TelemetryWorkload::Wsl);
    }
    sessions
        .iter()
        .find(|(_, expected_suffix)| {
            suffix.len() == expected_suffix.len()
                && suffix.iter().zip(expected_suffix).all(|(&a, &b)| {
                    let a = if a < 128 {
                        u16::from((a as u8).to_ascii_lowercase())
                    } else {
                        a
                    };
                    a == b
                })
        })
        .map(|(session, _)| TelemetryWorkload::WslcSession((*session).to_owned()))
}

fn sample_workload_processes(
    request: &TelemetryRequest,
) -> DomainResult<(u64, u64, Vec<ProcessCpuSample>)> {
    let sessions: Vec<(&str, Vec<u16>)> = request
        .active_wslc_sessions()
        .iter()
        .map(|session| {
            (
                session.as_str(),
                session.to_ascii_lowercase().encode_utf16().collect(),
            )
        })
        .collect();
    with_process_information(|buffer, length| {
        let (mut wsl_memory_bytes, mut wslc_memory_bytes) = (0u64, 0u64);
        let mut cpu = Vec::new();
        walk_processes(buffer, length, |entry| {
            if entry.raw.SessionId == 0 {
                let units = entry.image_units()?;
                if !units.is_empty()
                    && let Some(workload) = match_workload_utf16(units, &sessions)
                {
                    let memory = match workload {
                        TelemetryWorkload::Wsl => &mut wsl_memory_bytes,
                        TelemetryWorkload::WslcSession(_) => &mut wslc_memory_bytes,
                    };
                    *memory = memory
                        .checked_add(entry.field(0))
                        .ok_or_else(invalid_sample)?;
                    cpu.push(ProcessCpuSample::new(
                        entry.pid()?,
                        entry.field(24),
                        workload,
                        entry
                            .field(40)
                            .checked_add(entry.field(32))
                            .ok_or_else(invalid_sample)?,
                    ));
                }
            }
            Ok(ControlFlow::Continue(()))
        })?;
        Ok((wsl_memory_bytes, wslc_memory_bytes, cpu))
    })
}
