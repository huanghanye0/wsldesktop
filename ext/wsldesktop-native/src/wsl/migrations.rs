//! WSL migration journal persistence and crash-resume support.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::api::MigrationRecord;
use crate::runtime::settings::{atomic_write_bytes, unix_now_ms};
use crate::wsl::registry::write_lxss_metadata;

fn migrations_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("migrations")
}

/// Lists all persisted migration journals, newest first.
pub fn list_migrations(data_dir: &Path) -> Vec<MigrationRecord> {
    let dir = migrations_dir(data_dir);
    let Ok(rd) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if let Ok(raw) = fs::read_to_string(&p)
            && let Ok(rec) = serde_json::from_str::<MigrationRecord>(&raw)
            && rec.phase != "Completed"
        {
            out.push(rec);
        }
    }
    out.sort_by_key(|m| std::cmp::Reverse(m.updated_at));
    out
}

pub(super) fn save_migration(data_dir: &Path, rec: &MigrationRecord) -> Result<(), String> {
    let path = migrations_dir(data_dir).join(format!("{}.json", rec.id));
    let bytes = serde_json::to_vec_pretty(rec)
        .map_err(|e| format!("ERR_IO: failed to serialize migration journal: {e}"))?;
    atomic_write_bytes(&path, &bytes)
}

pub(super) fn load_migration(data_dir: &Path, id: &str) -> Result<MigrationRecord, String> {
    if id.contains('/') || id.contains('\\') || id.contains("..") {
        return Err("ERR_INVALID_ARGUMENT: invalid migration id".to_owned());
    }
    let path = migrations_dir(data_dir).join(format!("{id}.json"));
    let raw = fs::read_to_string(&path)
        .map_err(|e| format!("ERR_NOT_FOUND: migration journal not found: {e}"))?;
    serde_json::from_str(&raw).map_err(|e| format!("ERR_IO: corrupt migration journal: {e}"))
}

pub(super) fn resume_migration_from_journal<F>(
    data_dir: &Path,
    journal: &mut MigrationRecord,
    version: u32,
    run: &F,
) -> Result<String, String>
where
    F: Fn(&[String], Duration) -> Result<crate::platform::CommandOutput, String>,
{
    let archive = journal
        .staging_archive
        .as_deref()
        .ok_or_else(|| "ERR_NOT_FOUND: staging archive missing from journal".to_owned())?;
    if !Path::new(archive).exists() {
        return Err("ERR_NOT_FOUND: staging archive no longer exists".to_owned());
    }
    let version = journal.version.unwrap_or(version);
    if journal.phase == "Exporting" || journal.phase == "Unregistering" {
        journal.phase = "Unregistering".to_owned();
        journal.updated_at = unix_now_ms();
        save_migration(data_dir, journal)?;
        let unreg = run(
            &["--unregister".to_owned(), journal.source_name.clone()],
            Duration::from_secs(120),
        )?;
        if !unreg.success() {
            journal.error = Some(unreg.stderr.trim().to_owned());
            save_migration(data_dir, journal)?;
            return Err(format!(
                "ERR_COMMAND_FAILED: unregister failed: {}",
                unreg.stderr.trim()
            ));
        }
        journal.phase = "Importing".to_owned();
        journal.updated_at = unix_now_ms();
        save_migration(data_dir, journal)?;
    }

    if journal.phase == "Importing" {
        fs::create_dir_all(&journal.target_location)
            .map_err(|e| format!("ERR_IO: failed to create migration target directory: {e}"))?;
        let imp = run(
            &[
                "--import".to_owned(),
                journal.target_name.clone(),
                journal.target_location.clone(),
                archive.to_owned(),
                "--version".to_owned(),
                version.to_string(),
            ],
            Duration::from_secs(3600),
        )?;
        if !imp.success() {
            journal.phase = "NeedsManualIntervention".to_owned();
            journal.error = Some(imp.stderr.trim().to_owned());
            save_migration(data_dir, journal)?;
            return Err(format!(
                "ERR_COMMAND_FAILED: import failed; backup kept at {archive}"
            ));
        }
        journal.phase = "RestoringMetadata".to_owned();
        journal.updated_at = unix_now_ms();
        save_migration(data_dir, journal)?;
    }

    write_lxss_metadata(&journal.target_name, journal.default_uid, journal.flags)?;
    journal.phase = "Verifying".to_owned();
    save_migration(data_dir, journal)?;
    let verify = run(
        &[
            "-d".to_owned(),
            journal.target_name.clone(),
            "--exec".to_owned(),
            "/bin/true".to_owned(),
        ],
        Duration::from_secs(60),
    )?;
    if !verify.success() {
        journal.phase = "NeedsManualIntervention".to_owned();
        journal.error = Some("post-migration verification failed".to_owned());
        save_migration(data_dir, journal)?;
        return Err("ERR_COMMAND_FAILED: post-migration verification failed".to_owned());
    }
    let _ = fs::remove_file(archive);
    journal.phase = "Completed".to_owned();
    journal.error = None;
    journal.updated_at = unix_now_ms();
    save_migration(data_dir, journal)?;
    Ok(format!(
        "Moved {} to {}",
        journal.source_name, journal.target_location
    ))
}
