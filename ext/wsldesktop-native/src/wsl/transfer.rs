//! Streaming progress-aware gzip compression and verified HTTPS downloads.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use flate2::Compression;
use flate2::write::GzEncoder;
use sha2::{Digest, Sha256};

use crate::api::TaskProgress;
use crate::runtime::tasks::{CancellationToken, TaskEngine};
use crate::wsl::catalog::validate_allowlisted_https_url;

pub(super) fn stream_gzip(
    input: &Path,
    output: &Path,
    token: &CancellationToken,
    task_id: u64,
    tasks: &TaskEngine,
) -> Result<(), String> {
    let total = fs::metadata(input).map(|m| m.len()).unwrap_or(0);
    let mut reader = File::open(input).map_err(|e| format!("ERR_IO: {e}"))?;
    let writer = File::create(output).map_err(|e| format!("ERR_IO: {e}"))?;
    let mut encoder = GzEncoder::new(writer, Compression::default());
    let mut buf = vec![0u8; 64 * 1024];
    let mut copied = 0u64;
    loop {
        if token.is_cancelled() {
            let _ = fs::remove_file(output);
            return Err("ERR_CANCELLED: gzip compression cancelled".to_owned());
        }
        let n = reader.read(&mut buf).map_err(|e| format!("ERR_IO: {e}"))?;
        if n == 0 {
            break;
        }
        encoder
            .write_all(&buf[..n])
            .map_err(|e| format!("ERR_IO: {e}"))?;
        copied = copied.saturating_add(n as u64);
        tasks.update_progress(
            task_id,
            TaskProgress {
                kind: "bytes".to_owned(),
                completed: None,
                total: None,
                transferred_bytes: Some(copied),
                total_bytes: Some(total),
                layers: Vec::new(),
            },
        );
    }
    let inner = encoder.finish().map_err(|e| format!("ERR_IO: {e}"))?;
    let _ = inner.sync_all();
    Ok(())
}

pub(super) fn download_with_verify(
    url: &str,
    expected_sha256: Option<&str>,
    dest: &Path,
    token: &CancellationToken,
    task_id: u64,
    tasks: &TaskEngine,
) -> Result<(), String> {
    let agent = ureq::Agent::new_with_config(
        ureq::config::Config::builder()
            .timeout_global(Some(Duration::from_secs(600)))
            .max_redirects(5)
            .build(),
    );
    use ureq::ResponseExt;
    let resp = agent
        .get(url)
        .call()
        .map_err(|e| format!("ERR_NETWORK: download failed: {e}"))?;
    let final_url = resp.get_uri().to_string();
    validate_allowlisted_https_url(&final_url)?;
    let total = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok());
    let mut reader = resp.into_body().into_reader();
    let mut file = File::create(dest).map_err(|e| format!("ERR_IO: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut received = 0u64;
    loop {
        if token.is_cancelled() {
            drop(file);
            let _ = fs::remove_file(dest);
            return Err("ERR_CANCELLED: download cancelled".to_owned());
        }
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("ERR_NETWORK: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n])
            .map_err(|e| format!("ERR_IO: {e}"))?;
        received = received.saturating_add(n as u64);
        tasks.update_progress(
            task_id,
            TaskProgress {
                kind: "bytes".to_owned(),
                completed: None,
                total: None,
                transferred_bytes: Some(received),
                total_bytes: total,
                layers: Vec::new(),
            },
        );
    }
    let _ = file.sync_all();
    if let Some(expected) = expected_sha256.filter(|s| !s.trim().is_empty()) {
        let actual: String = hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if !actual.eq_ignore_ascii_case(expected.trim()) {
            let _ = fs::remove_file(dest);
            return Err(format!(
                "ERR_NETWORK: SHA-256 mismatch (expected {expected}, got {actual})"
            ));
        }
    }
    Ok(())
}
