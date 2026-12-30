//! Rotating configuration backups with path-traversal-safe reads.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::api::ConfigBackup;
use crate::config::{MAX_BACKUPS, yaml::sha256_hex};
use crate::runtime::settings::atomic_write_bytes;

static BACKUP_SEQ: AtomicU64 = AtomicU64::new(1);

fn backup_dir(data_dir: &Path, target_key: &str) -> PathBuf {
    let safe: String = target_key
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    data_dir.join("backups").join(safe)
}

/// Writes a rotating backup (max 5 kept) with `<20-digit-nanos>-<8-digit-seq>.bak`.
pub fn write_backup(
    data_dir: &Path,
    target_key: &str,
    bytes: &[u8],
) -> Result<ConfigBackup, String> {
    let dir = backup_dir(data_dir, target_key);
    fs::create_dir_all(&dir).map_err(|e| format!("ERR_IO: failed to create backup dir: {e}"))?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = BACKUP_SEQ.fetch_add(1, Ordering::Relaxed);
    let id = format!("{nanos:020}-{seq:08}.bak");
    let path = dir.join(&id);
    atomic_write_bytes(&path, bytes)?;

    let mut entries: Vec<String> = fs::read_dir(&dir)
        .map_err(|e| format!("ERR_IO: failed to read backup dir: {e}"))?
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.ends_with(".bak"))
        .collect();
    entries.sort();
    while entries.len() > MAX_BACKUPS {
        let oldest = entries.remove(0);
        let _ = fs::remove_file(dir.join(oldest));
    }

    Ok(ConfigBackup {
        id,
        created_at: (nanos / 1_000_000) as u64,
        bytes: bytes.len() as u64,
        fingerprint: sha256_hex(bytes),
    })
}

/// Lists up to 5 backups for `target_key`, newest first.
pub fn list_backups(data_dir: &Path, target_key: &str) -> Vec<ConfigBackup> {
    let dir = backup_dir(data_dir, target_key);
    let Ok(rd) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !name.ends_with(".bak") {
            continue;
        }
        let Ok(bytes) = fs::read(entry.path()) else {
            continue;
        };
        let nanos: u128 = name
            .split('-')
            .next()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        out.push(ConfigBackup {
            id: name,
            created_at: (nanos / 1_000_000) as u64,
            bytes: bytes.len() as u64,
            fingerprint: sha256_hex(&bytes),
        });
    }
    out.sort_by(|a, b| b.id.cmp(&a.id));
    out
}

/// Reads backup bytes by ID, rejecting path traversal.
pub fn read_backup_bytes(
    data_dir: &Path,
    target_key: &str,
    backup_id: &str,
) -> Result<Vec<u8>, String> {
    if backup_id.contains('/')
        || backup_id.contains('\\')
        || backup_id.contains("..")
        || !backup_id.ends_with(".bak")
    {
        return Err("ERR_INVALID_ARGUMENT: invalid backup id".to_owned());
    }
    let path = backup_dir(data_dir, target_key).join(backup_id);
    fs::read(&path).map_err(|e| format!("ERR_NOT_FOUND: backup not found ({e})"))
}
