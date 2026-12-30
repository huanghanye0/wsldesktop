//! Formatting utilities exposed to TSX.

use nsh_core::prelude::*;

/// Formatting utilities for byte counts, elapsed durations, and timestamps.
#[module]
pub struct Format;

#[module]
impl Format {
    /// Formats a byte count using binary IEC units (`B`, `KiB`, `MiB`, `GiB`, `TiB`).
    pub fn format_bytes(bytes: u64) -> String {
        const UNITS: &[&str] = &["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
        if bytes < 1024 {
            return format!("{bytes} B");
        }
        let mut value = bytes as f64;
        let mut idx = 0usize;
        while value >= 1024.0 && idx + 1 < UNITS.len() {
            value /= 1024.0;
            idx += 1;
        }
        if value >= 100.0 {
            format!("{value:.0} {}", UNITS[idx])
        } else if value >= 10.0 {
            format!("{value:.1} {}", UNITS[idx])
        } else {
            format!("{value:.2} {}", UNITS[idx])
        }
    }

    /// Formats a duration in milliseconds as a concise human-readable string.
    pub fn format_duration(ms: u64) -> String {
        if ms < 1000 {
            return format!("{ms} ms");
        }
        let secs = ms / 1000;
        if secs < 60 {
            return format!("{:.1} s", ms as f64 / 1000.0);
        }
        let mins = secs / 60;
        let rem_secs = secs % 60;
        if mins < 60 {
            return format!("{mins}m {rem_secs}s");
        }
        let hours = mins / 60;
        let rem_mins = mins % 60;
        format!("{hours}h {rem_mins}m")
    }

    /// Formats a Unix millisecond timestamp as `YYYY-MM-DD HH:MM:SS` (UTC).
    pub fn format_time(unix_ms: u64) -> String {
        if unix_ms == 0 {
            return "-".to_owned();
        }
        let total_secs = unix_ms / 1000;
        let secs_of_day = total_secs % 86_400;
        let days = (total_secs / 86_400) as i64;
        let hour = secs_of_day / 3600;
        let min = (secs_of_day % 3600) / 60;
        let sec = secs_of_day % 60;

        // Howard Hinnant's civil-from-days algorithm.
        let z = days + 719_468;
        let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
        let doe = (z - era * 146_097) as u64;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let y = yoe as i64 + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = y + i64::from(m <= 2);
        format!("{year:04}-{m:02}-{d:02} {hour:02}:{min:02}:{sec:02}")
    }
}
