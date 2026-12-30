//! Atomic settings persistence (`settings.json`, schema version 1).

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::api::AppSettings;

/// Current persisted schema version.
pub const SETTINGS_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedSettings {
    schema_version: u32,
    #[serde(flatten)]
    settings: AppSettings,
}

/// Returns the current wall clock timestamp in Unix milliseconds.
pub fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Returns the path to `settings.json` inside `data_dir`.
pub fn settings_path(data_dir: &Path) -> PathBuf {
    data_dir.join("settings.json")
}

/// Atomically writes `bytes` to `target` using a sibling temporary file and `sync_all`.
pub fn atomic_write_bytes(target: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            format!(
                "ERR_IO: failed to create directory {}: {e}",
                parent.display()
            )
        })?;
    }
    let stamp = unix_now_ms();
    let pid = std::process::id();
    let file_name = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let tmp = target.with_file_name(format!(".{file_name}.{pid}.{stamp}.tmp"));
    let write_res = (|| -> std::io::Result<()> {
        let mut f = File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "ERR_IO: failed to write temp file {}: {e}",
            tmp.display()
        ));
    }
    if let Err(e) = fs::rename(&tmp, target) {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "ERR_IO: failed to replace {}: {e}",
            target.display()
        ));
    }
    Ok(())
}

/// Moves a corrupt JSON file aside to `<path>.corrupt.<ts>`.
pub fn quarantine_corrupt(path: &Path) -> Option<PathBuf> {
    let dest = path.with_file_name(format!(
        "{}.corrupt.{}",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("file"),
        unix_now_ms()
    ));
    if fs::rename(path, &dest).is_ok() {
        Some(dest)
    } else {
        None
    }
}

/// Validates and normalizes user settings before saving.
pub fn validate_settings(settings: &AppSettings) -> Result<AppSettings, String> {
    let mut normalized = settings.clone();
    if !matches!(
        normalized.theme_preference.as_str(),
        "system" | "light" | "dark"
    ) {
        return Err(
            "ERR_INVALID_ARGUMENT: themePreference must be system, light, or dark".to_owned(),
        );
    }
    if !matches!(
        normalized.locale_preference.as_str(),
        "system" | "zh-CN" | "en"
    ) {
        return Err(
            "ERR_INVALID_ARGUMENT: localePreference must be system, zh-CN, or en".to_owned(),
        );
    }
    if !matches!(
        normalized.close_action.as_str(),
        "ask" | "minimizeToTray" | "quit"
    ) {
        return Err(
            "ERR_INVALID_ARGUMENT: closeAction must be ask, minimizeToTray, or quit".to_owned(),
        );
    }
    if !matches!(
        normalized.terminal_profile.kind.as_str(),
        "integrated" | "wtReuse" | "wtNew" | "conhost" | "custom"
    ) {
        return Err("ERR_INVALID_ARGUMENT: invalid terminalProfile.kind".to_owned());
    }
    if normalized.terminal_profile.kind == "custom" {
        let tpl = normalized
            .terminal_profile
            .template
            .as_deref()
            .unwrap_or("")
            .trim();
        validate_terminal_template(tpl)?;
    }
    normalized.ui_font_family = normalized
        .ui_font_family
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    normalized.default_install_location = normalized
        .default_install_location
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    normalized.default_image_registry = normalized
        .default_image_registry
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    normalized.sidebar_width = normalized.sidebar_width.clamp(180, 420);
    normalized.terminal_dock_height = normalized.terminal_dock_height.clamp(180, 520);
    normalized.autostart_delay_secs = normalized.autostart_delay_secs.min(120);
    Ok(normalized)
}

/// Ensures a custom terminal template contains `{command}` exactly once and no other braces.
pub fn validate_terminal_template(template: &str) -> Result<(), String> {
    if template.is_empty() {
        return Err("ERR_INVALID_TEMPLATE: custom terminal template cannot be empty".to_owned());
    }
    let placeholder = "{command}";
    let count = template.matches(placeholder).count();
    if count != 1 {
        return Err(
            "ERR_INVALID_TEMPLATE: template must contain {command} exactly once".to_owned(),
        );
    }
    let stripped = template.replace(placeholder, "");
    if stripped.contains('{') || stripped.contains('}') {
        return Err("ERR_INVALID_TEMPLATE: template must not contain extra braces".to_owned());
    }
    Ok(())
}

/// Loads `settings.json`, quarantining corrupt content and returning an optional warning.
pub fn load_settings(data_dir: &Path) -> (AppSettings, Option<String>) {
    let path = settings_path(data_dir);
    let Ok(raw) = fs::read_to_string(&path) else {
        return (AppSettings::default(), None);
    };
    match serde_json::from_str::<PersistedSettings>(&raw) {
        Ok(persisted) if persisted.schema_version == SETTINGS_SCHEMA_VERSION => {
            (persisted.settings, None)
        }
        Ok(persisted) => (
            persisted.settings,
            Some(format!(
                "Settings schema migrated from v{} to v{SETTINGS_SCHEMA_VERSION}",
                persisted.schema_version
            )),
        ),
        Err(err) => {
            // Try flat fallback without schema wrapper before quarantining.
            if let Ok(flat) = serde_json::from_str::<AppSettings>(&raw) {
                return (
                    flat,
                    Some("Loaded legacy settings format without schemaVersion".to_owned()),
                );
            }
            let backup = quarantine_corrupt(&path);
            let msg = match backup {
                Some(b) => format!("Corrupt settings.json moved to {}: {err}", b.display()),
                None => format!("Corrupt settings.json ignored: {err}"),
            };
            (AppSettings::default(), Some(msg))
        }
    }
}

/// Validates and atomically persists `settings.json`.
pub fn save_settings(data_dir: &Path, settings: &AppSettings) -> Result<AppSettings, String> {
    let validated = validate_settings(settings)?;
    let persisted = PersistedSettings {
        schema_version: SETTINGS_SCHEMA_VERSION,
        settings: validated.clone(),
    };
    let bytes = serde_json::to_vec_pretty(&persisted)
        .map_err(|e| format!("ERR_IO: failed to serialize settings: {e}"))?;
    atomic_write_bytes(&settings_path(data_dir), &bytes)?;
    Ok(validated)
}
