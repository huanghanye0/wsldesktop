use super::{ConfigDocument, ConfigFormat, WslcSetting, parse_ini_source};
use crate::error::{DomainError, DomainResult, ErrorKind};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ConfigChanges {
    semantic: bool,
    restart: bool,
    install_location: bool,
    credential_store: bool,
    storage_path: bool,
}

impl ConfigChanges {
    pub fn has_semantic_changes(self) -> bool {
        self.semantic
    }
    pub fn is_restart_required(self) -> bool {
        self.restart
    }
    pub fn is_install_location_changed(self) -> bool {
        self.install_location
    }
    pub fn is_credential_store_changed(self) -> bool {
        self.credential_store
    }
    pub fn is_storage_path_changed(self) -> bool {
        self.storage_path
    }
    pub fn between(before: &ConfigDocument, after: &ConfigDocument) -> DomainResult<Self> {
        if before.format() != after.format() {
            return Err(DomainError::new(ErrorKind::UnsupportedCapability));
        }
        if before.format() == ConfigFormat::WslcSettings {
            let mut after = wslc_values(after, false)?;
            let mut before = wslc_values(before, true)?;
            let semantic = before != after;
            let storage_path =
                before.get("session.storagePath") != after.get("session.storagePath");
            let credential_store =
                before.remove("credentialStore") != after.remove("credentialStore");
            return Ok(Self {
                semantic,
                restart: before != after,
                credential_store,
                storage_path,
                ..Self::default()
            });
        }
        let after_values = ini_values(after.source_text())?;
        let Ok(mut before_values) = ini_values(before.source_text()) else {
            return Ok(Self {
                semantic: true,
                restart: true,
                install_location: after_values.contains_key("general.distributioninstallpath"),
                ..Self::default()
            });
        };
        let mut after_values = after_values;
        let semantic = before_values != after_values;
        let install_location = if before.format() == ConfigFormat::WslConfig {
            before_values.remove("general.distributioninstallpath")
                != after_values.remove("general.distributioninstallpath")
        } else {
            false
        };
        Ok(Self {
            semantic,
            restart: before_values != after_values,
            install_location,
            ..Self::default()
        })
    }
}

fn ini_values(source: &str) -> DomainResult<BTreeMap<String, String>> {
    let mut values = BTreeMap::new();
    for entry in parse_ini_source(source)? {
        let mut key = entry.qualified_key();
        if entry.section() == "experimental"
            && ["networkingmode", "dnstunneling", "firewall", "autoproxy"].contains(&entry.key())
        {
            key = format!("wsl2.{}", entry.key());
        }
        let value = super::ini_value::canonical_value(&key, entry.value());
        values.entry(key).or_insert(value);
    }
    Ok(values)
}

fn wslc_values(
    document: &ConfigDocument,
    fallback: bool,
) -> DomainResult<BTreeMap<String, String>> {
    let ConfigDocument::WslcSettings(document) = document else {
        return Err(DomainError::new(ErrorKind::UnsupportedCapability));
    };
    let mut values = BTreeMap::new();
    for setting in WslcSetting::ALL {
        let value = match document.value(setting) {
            Ok(Some(value)) if value != "default" => value,
            Ok(_) => continue,
            Err(_) if fallback => continue,
            Err(error) => return Err(error),
        };
        if let Err(error) = setting.validate(&value) {
            if fallback {
                continue;
            }
            return Err(error);
        }
        let value = canonical_wslc_value(setting, &value);
        if setting
            .default_value()
            .map(|default| canonical_wslc_value(setting, default))
            .as_ref()
            == Some(&value)
        {
            continue;
        }
        values.insert(setting.path().into(), value);
    }
    Ok(values)
}

fn canonical_wslc_value(setting: WslcSetting, value: &str) -> String {
    match setting {
        WslcSetting::MemorySize | WslcSetting::MaxStorageSize => {
            (super::wslc_settings::binary_storage_bytes(value.trim_start()).unwrap() / 1_048_576)
                .to_string()
        }
        WslcSetting::CpuCount | WslcSetting::IdleTimeout => {
            value.parse::<u32>().unwrap().to_string()
        }
        _ => value.into(),
    }
}
