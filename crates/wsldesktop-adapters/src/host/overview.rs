use crate::{is_not_found_domain_error, read_io, wsl_config::is_reparse};
use std::path::Path;
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    telemetry::{AppAutostartStatus, OverviewStatus},
};

pub(super) fn status(directory: &Path) -> DomainResult<OverviewStatus> {
    crate::wsl::validate_host_path(directory)?;
    let status = OverviewStatus::default()
        .with_autostart(super::autostart::status().unwrap_or(AppAutostartStatus::Unknown));
    let _root = match crate::elevated::PinnedDirectory::open(directory, false) {
        Ok(root) => root,
        Err(error) if is_not_found_domain_error(&error) => return Ok(status),
        Err(error) => return Err(error),
    };
    let io = |error| read_io(directory, error);
    let mut names = Vec::new();
    for (ix, entry) in std::fs::read_dir(directory).map_err(io)?.enumerate() {
        if ix >= 10_000 {
            return Err(DomainError::new(ErrorKind::SerializationFailed));
        }
        let entry = entry.map_err(io)?;
        let name = entry.file_name();
        let Some(name) = name
            .to_str()
            .filter(|name| name.starts_with("crash-") && name.ends_with(".log"))
        else {
            continue;
        };
        let metadata = std::fs::symlink_metadata(entry.path()).map_err(io)?;
        if metadata.is_file() && !is_reparse(&metadata) {
            names.push(name.to_owned());
        }
    }
    names.sort_unstable_by(|left, right| right.cmp(left));
    Ok(status.with_crash_logs(names))
}
