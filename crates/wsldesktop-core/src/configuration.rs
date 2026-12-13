use crate::{
    error::{DomainError, DomainResult, ErrorKind, ValidationCode},
    wsl_config::{WslConfigDocument, find_key, section_header_end},
};
mod approval;
mod changes;
mod draft;
mod ini_source;
mod ini_value;
mod request;
mod snapshot;
mod wslc_settings;
pub use approval::{ConfigSourceApproval, DefaultUserApproval};
pub use changes::ConfigChanges;
pub use draft::ConfigDraft;
pub use ini_source::{ConfigIniEntry, parse_ini_source};
pub use ini_value::{parse_ini_bool, parse_ini_integer, parse_ini_size};
pub use request::{GuestConfigRequest, HostConfigKind, HostConfigRequest};
pub use snapshot::{
    ConfigBackup, ConfigBackupId, ConfigDocument, ConfigFormat, ConfigSnapshot,
    expired_config_backups,
};
pub use wslc_settings::binary_storage_bytes as parse_wslc_size;
pub use wslc_settings::{WslcSetting, WslcSettingChange, WslcSettingsDocument};

#[derive(Clone, Debug)]
pub struct DistroConfigDocument {
    document: WslConfigDocument,
}

impl DistroConfigDocument {
    pub fn from_bytes(bytes: Vec<u8>) -> DomainResult<Self> {
        Ok(Self {
            document: WslConfigDocument::from_bytes(bytes)?,
        })
    }
    pub fn bytes(&self) -> &[u8] {
        self.document.bytes()
    }
    pub fn fingerprint(&self) -> [u8; 32] {
        self.document.fingerprint()
    }
    pub fn value(&self, section: &str, key: &str) -> DomainResult<Option<String>> {
        Ok(find_key(self.document.text(), section, key)?.map(|(_, _, value)| value))
    }
    pub fn with_changes(&self, changes: &[IniChange]) -> DomainResult<Vec<u8>> {
        Ok(patch_ini(self.document.text(), changes, false)?
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .into_bytes())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IniChange {
    section: String,
    key: String,
    value: Option<String>,
}

impl IniChange {
    pub fn set(
        section: impl Into<String>,
        key: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        Self {
            section: section.into(),
            key: key.into(),
            value: Some(value.into()),
        }
    }
    pub fn unset(section: impl Into<String>, key: impl Into<String>) -> Self {
        Self {
            section: section.into(),
            key: key.into(),
            value: None,
        }
    }
}

pub(crate) fn patch_ini(
    text: &str,
    changes: &[IniChange],
    migrate_legacy: bool,
) -> DomainResult<String> {
    let mut text = text.to_owned();
    for change in changes {
        if [&change.section, &change.key].iter().any(|part| {
            part.is_empty()
                || part
                    .chars()
                    .any(|ch| ch.is_whitespace() || "[]=#\"".contains(ch))
        }) {
            return Err(invalid(&change.key));
        }
        if let Some(value) = &change.value {
            let replacement = ini_value(value)?;
            if let Some((start, end, current)) = find_key(&text, &change.section, &change.key)? {
                if current != *value {
                    text.replace_range(start..end, &replacement);
                }
            } else {
                insert_ini_key(&mut text, &change.section, &change.key, &replacement);
            }
        } else {
            remove_ini_key(&mut text, &change.section, &change.key)?;
        }
        if migrate_legacy && is_legacy_network_key(&change.section, &change.key) {
            remove_ini_key(&mut text, "experimental", &change.key)?;
        }
    }
    Ok(text)
}

pub(crate) fn is_legacy_network_key(section: &str, key: &str) -> bool {
    section.eq_ignore_ascii_case("wsl2")
        && ["networkingMode", "dnsTunneling", "firewall", "autoProxy"]
            .iter()
            .any(|known| key.eq_ignore_ascii_case(known))
}

fn remove_ini_key(text: &mut String, section: &str, key: &str) -> DomainResult<()> {
    while let Some((start, end, _)) = find_key(text, section, key)? {
        let line_start = text[..start].rfind('\n').map_or(0, |ix| ix + 1);
        let line_end = text[end..].find('\n').map_or(text.len(), |ix| end + ix + 1);
        let suffix = &text[end..line_end];
        let replacement = if let Some(comment) = suffix.find('#') {
            let indent =
                text[line_start..].len() - text[line_start..].trim_start_matches([' ', '\t']).len();
            format!(
                "{}{}",
                &text[line_start..line_start + indent],
                &suffix[comment..]
            )
        } else {
            String::new()
        };
        text.replace_range(line_start..line_end, &replacement);
    }
    Ok(())
}

fn insert_ini_key(text: &mut String, section: &str, key: &str, value: &str) {
    let newline = if text.contains("\r\n") || !text.contains('\n') {
        "\r\n"
    } else {
        "\n"
    };
    if let Some(end) = section_header_end(text, section) {
        let separator = if text[..end].ends_with('\n') {
            ""
        } else {
            newline
        };
        text.insert_str(end, &format!("{separator}{key} = {value}{newline}"));
    } else {
        let separator = if text.is_empty() {
            String::new()
        } else if text.ends_with('\n') {
            newline.into()
        } else {
            newline.repeat(2)
        };
        text.push_str(&format!(
            "{separator}[{section}]{newline}{key} = {value}{newline}"
        ));
    }
}

fn ini_value(value: &str) -> DomainResult<String> {
    if value.chars().any(|ch| ch.is_control() && ch != '\t') {
        return Err(invalid("value"));
    }
    if value.is_empty()
        || value
            .chars()
            .any(|ch| ch.is_whitespace() || "\\\"#".contains(ch))
    {
        Ok(format!(
            "\"{}\"",
            value
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('\t', "\\t")
        ))
    } else {
        Ok(value.to_owned())
    }
}

fn invalid(field: &str) -> DomainError {
    DomainError::new(ErrorKind::ValidationFailed {
        field: field.into(),
        code: ValidationCode::InvalidValue,
    })
}
