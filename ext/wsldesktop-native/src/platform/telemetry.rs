//! Pure Win32 host/process/storage telemetry sampler with zero WSL/WSLC wakeups.

use std::path::Path;
use std::sync::Mutex;

use crate::api::{DriveSpace, TelemetryRequest, TelemetrySnapshot};
use crate::runtime::settings::unix_now_ms;

/// Maximum files visited when aggregating directory disk usage.
pub const MAX_STORAGE_SCAN_FILES: usize = 10_000;

struct CpuBaseline {
    host_idle: u64,
    host_kernel: u64,
    host_user: u64,
    wsl_proc: u64,
    wslc_proc: u64,
}

/// Stateful telemetry sampler reusing process-enumeration buffers for low overhead.
pub struct TelemetrySampler {
    baseline: Mutex<Option<CpuBaseline>>,
    #[cfg(windows)]
    proc_buf: Mutex<Vec<u8>>,
}

impl TelemetrySampler {
    /// Creates a new telemetry sampler.
    pub fn new() -> Self {
        Self {
            baseline: Mutex::new(None),
            #[cfg(windows)]
            proc_buf: Mutex::new(Vec::with_capacity(512 * 1024)),
        }
    }

    /// Samples host memory, CPU, WSL/WSLC process usage, drive space, and disk footprints.
    pub fn sample(&self, request: &TelemetryRequest) -> TelemetrySnapshot {
        let mut snap = TelemetrySnapshot {
            sampled_at: unix_now_ms(),
            ..Default::default()
        };

        #[cfg(windows)]
        {
            let (mem_total, mem_used) = sample_memory_windows();
            snap.memory_total_bytes = mem_total;
            snap.memory_used_bytes = mem_used;

            let host_times = sample_host_cpu_times_windows();
            let proc_stats = self.sample_processes_windows();
            snap.wsl_memory_bytes = proc_stats.wsl_working_set;
            snap.wslc_memory_bytes = proc_stats.wslc_working_set;

            if let Ok(mut base_guard) = self.baseline.lock()
                && let Some((idle, kernel, user)) = host_times
            {
                if let Some(prev) = base_guard.as_ref() {
                    let d_idle = idle.saturating_sub(prev.host_idle);
                    let d_kernel = kernel.saturating_sub(prev.host_kernel);
                    let d_user = user.saturating_sub(prev.host_user);
                    let total = d_kernel.saturating_add(d_user);
                    if total > 0 {
                        let busy = total.saturating_sub(d_idle);
                        snap.host_cpu_percent =
                            Some((busy as f64 / total as f64 * 100.0).clamp(0.0, 100.0));
                        let d_wsl = proc_stats.wsl_cpu_100ns.saturating_sub(prev.wsl_proc);
                        let d_wslc = proc_stats.wslc_cpu_100ns.saturating_sub(prev.wslc_proc);
                        snap.wsl_cpu_percent =
                            Some((d_wsl as f64 / total as f64 * 100.0).clamp(0.0, 100.0));
                        snap.wslc_cpu_percent =
                            Some((d_wslc as f64 / total as f64 * 100.0).clamp(0.0, 100.0));
                    }
                }
                *base_guard = Some(CpuBaseline {
                    host_idle: idle,
                    host_kernel: kernel,
                    host_user: user,
                    wsl_proc: proc_stats.wsl_cpu_100ns,
                    wslc_proc: proc_stats.wslc_cpu_100ns,
                });
            }

            for drive in &request.drives {
                match sample_drive_windows(drive) {
                    Some(ds) => snap.drives.push(ds),
                    None => snap
                        .warnings
                        .push(format!("Unable to query free space on {drive}")),
                }
            }

            let mut wsl_bytes = 0u64;
            let mut count = 0usize;
            for p in &request.wsl_paths {
                wsl_bytes =
                    wsl_bytes.saturating_add(allocated_path_bytes(Path::new(p), &mut count));
            }
            snap.wsl_storage_bytes = wsl_bytes;

            let mut wslc_bytes = 0u64;
            let mut count2 = 0usize;
            for p in &request.wslc_paths {
                wslc_bytes =
                    wslc_bytes.saturating_add(allocated_path_bytes(Path::new(p), &mut count2));
            }
            snap.wslc_storage_bytes = wslc_bytes;
        }

        #[cfg(not(windows))]
        {
            let _ = request;
            snap.warnings
                .push("Pure Win32 telemetry is only available on Windows".to_owned());
        }

        snap
    }
}

impl Default for TelemetrySampler {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(windows)]
struct ProcessTotals {
    wsl_cpu_100ns: u64,
    wsl_working_set: u64,
    wslc_cpu_100ns: u64,
    wslc_working_set: u64,
}

#[cfg(windows)]
fn filetime_to_u64(ft: windows::Win32::Foundation::FILETIME) -> u64 {
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}

#[cfg(windows)]
fn sample_memory_windows() -> (u64, u64) {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    if unsafe { GlobalMemoryStatusEx(&mut status) }.is_ok() {
        let total = status.ullTotalPhys;
        let used = total.saturating_sub(status.ullAvailPhys);
        (total, used)
    } else {
        (0, 0)
    }
}

#[cfg(windows)]
fn sample_host_cpu_times_windows() -> Option<(u64, u64, u64)> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::GetSystemTimes;
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
    Some((
        filetime_to_u64(idle),
        filetime_to_u64(kernel),
        filetime_to_u64(user),
    ))
}

/// Zero-allocation ASCII case-insensitive UTF-16 slice matcher.
#[cfg(windows)]
fn utf16_eq_ignore_ascii_case(wide: &[u16], ascii_lower: &[u8]) -> bool {
    if wide.len() != ascii_lower.len() {
        return false;
    }
    for (&u, &b) in wide.iter().zip(ascii_lower.iter()) {
        if u > 127 || (u as u8).to_ascii_lowercase() != b {
            return false;
        }
    }
    true
}

#[cfg(windows)]
fn utf16_starts_with_ignore_ascii_case(wide: &[u16], prefix_lower: &[u8]) -> bool {
    if wide.len() < prefix_lower.len() {
        return false;
    }
    for (&u, &b) in wide[..prefix_lower.len()].iter().zip(prefix_lower.iter()) {
        if u > 127 || (u as u8).to_ascii_lowercase() != b {
            return false;
        }
    }
    true
}

#[cfg(windows)]
impl TelemetrySampler {
    fn sample_processes_windows(&self) -> ProcessTotals {
        use windows::Wdk::System::SystemInformation::{
            NtQuerySystemInformation, SystemProcessInformation,
        };
        use windows::Win32::Foundation::UNICODE_STRING;

        // `windows` 0.62 models the time fields as `Reserved1`; mirror the
        // documented layout so user/kernel CPU times remain readable.
        #[repr(C)]
        struct SystemProcessInformation {
            next_entry_offset: u32,
            number_of_threads: u32,
            working_set_private_size: i64,
            hard_fault_count: u32,
            number_of_threads_high_watermark: u32,
            cycle_time: u64,
            create_time: i64,
            user_time: i64,
            kernel_time: i64,
            image_name: UNICODE_STRING,
            base_priority: i32,
            unique_process_id: *mut core::ffi::c_void,
            inherited_from_unique_process_id: *mut core::ffi::c_void,
            handle_count: u32,
            session_id: u32,
            unique_process_key: usize,
            peak_virtual_size: usize,
            virtual_size: usize,
            page_fault_count: u32,
            peak_working_set_size: usize,
            working_set_size: usize,
        }
        const STATUS_INFO_LENGTH_MISMATCH: i32 = -1073741820; // 0xC0000004

        let mut totals = ProcessTotals {
            wsl_cpu_100ns: 0,
            wsl_working_set: 0,
            wslc_cpu_100ns: 0,
            wslc_working_set: 0,
        };

        let Ok(mut buf) = self.proc_buf.lock() else {
            return totals;
        };
        if buf.len() < 512 * 1024 {
            buf.resize(512 * 1024, 0);
        }

        let mut ret_len = 0u32;
        loop {
            let status = unsafe {
                NtQuerySystemInformation(
                    SystemProcessInformation,
                    buf.as_mut_ptr() as *mut _,
                    buf.len() as u32,
                    &mut ret_len,
                )
            };
            if status.0 == STATUS_INFO_LENGTH_MISMATCH {
                let next = (ret_len as usize)
                    .saturating_add(128 * 1024)
                    .min(64 * 1024 * 1024);
                if next <= buf.len() {
                    return totals;
                }
                buf.resize(next, 0);
                continue;
            }
            if status.0 < 0 {
                return totals;
            }
            break;
        }

        let mut offset = 0usize;
        while offset + std::mem::size_of::<SystemProcessInformation>() <= buf.len() {
            let entry = unsafe { &*(buf.as_ptr().add(offset) as *const SystemProcessInformation) };
            let name_len = (entry.image_name.Length as usize) / 2;
            if !entry.image_name.Buffer.is_null() && name_len > 0 {
                let name =
                    unsafe { std::slice::from_raw_parts(entry.image_name.Buffer.0, name_len) };
                let cpu =
                    (entry.kernel_time.max(0) as u64).saturating_add(entry.user_time.max(0) as u64);
                let ws = entry.working_set_size as u64;
                if utf16_eq_ignore_ascii_case(name, b"wslc.exe") {
                    totals.wslc_cpu_100ns = totals.wslc_cpu_100ns.saturating_add(cpu);
                    totals.wslc_working_set = totals.wslc_working_set.saturating_add(ws);
                } else if utf16_eq_ignore_ascii_case(name, b"wslservice.exe")
                    || utf16_eq_ignore_ascii_case(name, b"wsl.exe")
                    || utf16_eq_ignore_ascii_case(name, b"wslhost.exe")
                    || utf16_starts_with_ignore_ascii_case(name, b"vmmem")
                {
                    totals.wsl_cpu_100ns = totals.wsl_cpu_100ns.saturating_add(cpu);
                    totals.wsl_working_set = totals.wsl_working_set.saturating_add(ws);
                }
            }
            if entry.next_entry_offset == 0 {
                break;
            }
            offset = offset.saturating_add(entry.next_entry_offset as usize);
        }
        totals
    }
}

#[cfg(windows)]
fn sample_drive_windows(drive: &str) -> Option<DriveSpace> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows::core::PCWSTR;

    let wide: Vec<u16> = std::ffi::OsStr::new(drive)
        .encode_wide()
        .chain(Some(0))
        .collect();
    let mut free = 0u64;
    let mut total = 0u64;
    unsafe {
        GetDiskFreeSpaceExW(
            PCWSTR(wide.as_ptr()),
            Some(&mut free),
            Some(&mut total),
            None,
        )
    }
    .ok()?;
    Some(DriveSpace {
        drive: drive.to_owned(),
        free_bytes: free,
        total_bytes: total,
    })
}

/// Computes physical allocated bytes for a file or directory (capped at 10,000 files, skips reparse points).
#[cfg(windows)]
fn allocated_path_bytes(path: &Path, seen: &mut usize) -> u64 {
    if *seen >= MAX_STORAGE_SCAN_FILES {
        return 0;
    }
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return 0;
    }
    if meta.is_file() {
        *seen += 1;
        let is_vhd = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("vhdx") || e.eq_ignore_ascii_case("vhd"));
        if is_vhd {
            return crate::platform::virtual_disk::host_file_allocation(path)
                .0
                .unwrap_or(meta.len());
        }
        return meta.len();
    }
    if meta.is_dir() {
        let mut sum = 0u64;
        if let Ok(rd) = std::fs::read_dir(path) {
            for entry in rd.flatten() {
                if *seen >= MAX_STORAGE_SCAN_FILES {
                    break;
                }
                sum = sum.saturating_add(allocated_path_bytes(&entry.path(), seen));
            }
        }
        return sum;
    }
    0
}
