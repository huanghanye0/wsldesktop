use super::{DistroConfigDocument, WslcSettingsDocument};
use crate::{
    error::{DomainError, DomainResult, ErrorKind},
    wsl_config::WslConfigDocument,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigFormat {
    WslConfig,
    WslConf,
    WslcSettings,
}

impl ConfigFormat {
    pub fn default_source(self) -> &'static str {
        match self {
            Self::WslConfig | Self::WslConf => "",
            Self::WslcSettings => include_str!("../../fixtures/wslc-default-settings.yaml"),
        }
    }
}

#[derive(Clone, Debug)]
pub enum ConfigDocument {
    WslConfig(WslConfigDocument),
    WslConf(DistroConfigDocument),
    WslcSettings(WslcSettingsDocument),
}

impl ConfigDocument {
    pub fn source_text(&self) -> &str {
        match self {
            Self::WslConfig(document) => document.text(),
            Self::WslConf(document) => document.document.text(),
            Self::WslcSettings(document) => document.source_text(),
        }
    }
    pub fn with_source(&self, text: &str) -> DomainResult<Vec<u8>> {
        let bytes = match self {
            Self::WslConfig(document) => document.encode_text(text),
            Self::WslConf(_) => {
                DistroConfigDocument::from_bytes(text.as_bytes().to_vec())?.with_changes(&[])?
            }
            Self::WslcSettings(document) => {
                let mut bytes = if document.bytes().starts_with(b"\xef\xbb\xbf") {
                    vec![0xef, 0xbb, 0xbf]
                } else {
                    Vec::new()
                };
                bytes.extend_from_slice(text.as_bytes());
                bytes
            }
        };
        Self::from_bytes(self.format(), bytes.clone())?;
        Ok(bytes)
    }
    pub fn from_bytes(format: ConfigFormat, bytes: Vec<u8>) -> DomainResult<Self> {
        Ok(match format {
            ConfigFormat::WslConfig => Self::WslConfig(WslConfigDocument::from_bytes(bytes)?),
            ConfigFormat::WslConf => Self::WslConf(DistroConfigDocument::from_bytes(bytes)?),
            ConfigFormat::WslcSettings => {
                Self::WslcSettings(WslcSettingsDocument::from_bytes(bytes)?)
            }
        })
    }
    pub fn format(&self) -> ConfigFormat {
        match self {
            Self::WslConfig(_) => ConfigFormat::WslConfig,
            Self::WslConf(_) => ConfigFormat::WslConf,
            Self::WslcSettings(_) => ConfigFormat::WslcSettings,
        }
    }
    pub fn bytes(&self) -> &[u8] {
        match self {
            Self::WslConfig(document) => document.bytes(),
            Self::WslConf(document) => document.bytes(),
            Self::WslcSettings(document) => document.bytes(),
        }
    }
    pub fn fingerprint(&self) -> [u8; 32] {
        match self {
            Self::WslConfig(document) => document.fingerprint(),
            Self::WslConf(document) => document.fingerprint(),
            Self::WslcSettings(document) => document.fingerprint(),
        }
    }
    pub fn validate_replacement(&self, replacement: &Self) -> DomainResult<()> {
        if self.format() != replacement.format() {
            return Err(DomainError::new(ErrorKind::UnsupportedCapability));
        }
        if let (Self::WslcSettings(before), Self::WslcSettings(after)) = (self, replacement) {
            before.validate_replacement(after)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct ConfigSnapshot {
    document: ConfigDocument,
    exists: bool,
}

impl ConfigSnapshot {
    pub fn from_source_bytes(format: ConfigFormat, bytes: Option<Vec<u8>>) -> DomainResult<Self> {
        if format != ConfigFormat::WslcSettings {
            return Self::from_bytes(format, bytes);
        }
        let exists = bytes.is_some();
        Ok(Self {
            document: ConfigDocument::WslcSettings(WslcSettingsDocument::from_source_bytes(
                bytes.unwrap_or_default(),
            )?),
            exists,
        })
    }
    pub fn from_bytes(format: ConfigFormat, bytes: Option<Vec<u8>>) -> DomainResult<Self> {
        let exists = bytes.is_some();
        Ok(Self {
            document: ConfigDocument::from_bytes(format, bytes.unwrap_or_default())?,
            exists,
        })
    }
    pub fn document(&self) -> &ConfigDocument {
        &self.document
    }
    pub fn bytes(&self) -> Option<&[u8]> {
        self.exists.then(|| self.document.bytes())
    }
    pub fn fingerprint(&self) -> Option<[u8; 32]> {
        self.exists.then(|| self.document.fingerprint())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ConfigBackupId {
    timestamp_ns: u128,
    sequence: u64,
}

impl ConfigBackupId {
    pub fn new(timestamp_ns: u128, sequence: u64) -> Self {
        Self {
            timestamp_ns,
            sequence,
        }
    }
    pub fn parse(name: &str) -> DomainResult<Self> {
        let invalid = || DomainError::new(ErrorKind::InvalidIdentifier { value: name.into() });
        let (timestamp, sequence) = name
            .strip_suffix(".bak")
            .and_then(|name| name.split_once('-'))
            .ok_or_else(invalid)?;
        if !timestamp.bytes().all(|byte| byte.is_ascii_digit())
            || !sequence.bytes().all(|byte| byte.is_ascii_digit())
        {
            return Err(invalid());
        }
        let id = Self::new(
            timestamp.parse().map_err(|_| invalid())?,
            sequence.parse().map_err(|_| invalid())?,
        );
        if id.file_name() != name {
            return Err(invalid());
        }
        Ok(id)
    }
    pub fn file_name(self) -> String {
        format!("{:020}-{:08}.bak", self.timestamp_ns, self.sequence)
    }
    pub fn timestamp_ms(self) -> u64 {
        u64::try_from(self.timestamp_ns / 1_000_000).unwrap_or(u64::MAX)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigBackup {
    id: ConfigBackupId,
    bytes: u64,
    fingerprint: [u8; 32],
}

impl ConfigBackup {
    pub fn new(id: ConfigBackupId, bytes: u64, fingerprint: [u8; 32]) -> Self {
        Self {
            id,
            bytes,
            fingerprint,
        }
    }
    pub fn id(&self) -> ConfigBackupId {
        self.id
    }
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
    pub fn fingerprint(&self) -> [u8; 32] {
        self.fingerprint
    }
}

pub fn expired_config_backups(backups: &[ConfigBackup]) -> Vec<ConfigBackupId> {
    let mut ids: Vec<_> = backups.iter().map(ConfigBackup::id).collect();
    ids.sort_unstable_by(|left, right| right.cmp(left));
    ids.dedup();
    ids.into_iter().skip(5).collect()
}
