use super::{
    ConfigDocument, ConfigFormat, ConfigSnapshot, IniChange, WslcSetting, WslcSettingChange,
    parse_ini_source,
};
use crate::error::{DomainError, DomainResult, ErrorKind};

#[derive(Clone)]
pub struct ConfigDraft {
    baseline: ConfigSnapshot,
    source: String,
    document: DomainResult<ConfigDocument>,
}

impl std::fmt::Debug for ConfigDraft {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ConfigDraft")
            .field("format", &self.baseline.document().format())
            .field("source_bytes", &self.source.len())
            .field("dirty", &self.is_dirty())
            .finish()
    }
}

impl ConfigDraft {
    pub fn new(baseline: ConfigSnapshot) -> Self {
        Self {
            source: baseline.document().source_text().into(),
            document: validate_source(
                baseline.document().format(),
                baseline.document().source_text(),
            )
            .and_then(|_| {
                ConfigDocument::from_bytes(
                    baseline.document().format(),
                    baseline.document().bytes().to_vec(),
                )
            }),
            baseline,
        }
    }
    pub fn baseline(&self) -> &ConfigSnapshot {
        &self.baseline
    }
    pub fn source(&self) -> &str {
        &self.source
    }
    pub fn document(&self) -> DomainResult<&ConfigDocument> {
        self.document.as_ref().map_err(Clone::clone)
    }
    pub fn is_dirty(&self) -> bool {
        self.source != self.baseline.document().source_text()
    }
    pub fn set_source(&mut self, source: impl Into<String>) {
        self.source = source.into();
        self.document =
            validate_source(self.baseline.document().format(), &self.source).and_then(|_| {
                self.baseline
                    .document()
                    .with_source(&self.source)
                    .and_then(|bytes| {
                        ConfigDocument::from_bytes(self.baseline.document().format(), bytes)
                    })
            });
    }
    pub fn bytes(&self) -> DomainResult<&[u8]> {
        Ok(self.document()?.bytes())
    }
    pub fn changes(&self) -> DomainResult<super::ConfigChanges> {
        super::ConfigChanges::between(self.baseline.document(), self.document()?)
    }
    pub fn ini_value(&self, section: &str, key: &str) -> DomainResult<Option<String>> {
        match self.document()? {
            ConfigDocument::WslConfig(document) => document.value(section, key),
            ConfigDocument::WslConf(document) => document.value(section, key),
            _ => Err(DomainError::new(ErrorKind::UnsupportedCapability)),
        }
    }
    pub fn wslc_value(&self, setting: WslcSetting) -> DomainResult<Option<String>> {
        match self.document()? {
            ConfigDocument::WslcSettings(document) => document.value(setting),
            _ => Err(DomainError::new(ErrorKind::UnsupportedCapability)),
        }
    }
    pub fn set_ini(&mut self, section: &str, key: &str, value: Option<&str>) -> DomainResult<()> {
        let change = match value {
            Some(value) => IniChange::set(section, key, value),
            None => IniChange::unset(section, key),
        };
        let bytes = match self.document()? {
            ConfigDocument::WslConfig(document) => document.with_changes(&[change])?,
            ConfigDocument::WslConf(document) => document.with_changes(&[change])?,
            _ => return Err(DomainError::new(ErrorKind::UnsupportedCapability)),
        };
        self.apply_bytes(bytes)
    }
    pub fn set_wslc(&mut self, setting: WslcSetting, value: Option<&str>) -> DomainResult<()> {
        let change = match value {
            Some(value) => WslcSettingChange::set(setting, value),
            None => WslcSettingChange::restore_default(setting),
        };
        let ConfigDocument::WslcSettings(document) = self.document()? else {
            return Err(DomainError::new(ErrorKind::UnsupportedCapability));
        };
        self.apply_bytes(document.with_draft_changes(&[change])?)
    }
    pub fn accept_saved(&mut self, snapshot: ConfigSnapshot) -> DomainResult<()> {
        if snapshot.document().format() != self.baseline.document().format() {
            return Err(DomainError::new(ErrorKind::UnsupportedCapability));
        }
        *self = Self::new(snapshot);
        Ok(())
    }
    pub fn discard(&mut self) {
        *self = Self::new(self.baseline.clone());
    }
    pub fn deduplicate_ini(&mut self) -> DomainResult<()> {
        if self.baseline.document().format() == ConfigFormat::WslcSettings {
            return Err(DomainError::new(ErrorKind::UnsupportedCapability));
        }
        let source = super::ini_source::deduplicate_ini_source(&self.source)?;
        let bytes = self.baseline.document().with_source(&source)?;
        self.apply_bytes(bytes)
    }
    fn apply_bytes(&mut self, bytes: Vec<u8>) -> DomainResult<()> {
        let document = ConfigDocument::from_bytes(self.baseline.document().format(), bytes)?;
        validate_source(document.format(), document.source_text())?;
        self.source = document.source_text().into();
        self.document = Ok(document);
        Ok(())
    }
}

fn validate_source(format: ConfigFormat, source: &str) -> DomainResult<()> {
    if format == ConfigFormat::WslcSettings {
        yaml_rust2::YamlLoader::load_from_str(source).map_err(|error| {
            DomainError::new(ErrorKind::ConfigSyntaxError {
                line: u32::try_from(error.marker().line()).unwrap_or(u32::MAX),
                column: u32::try_from(error.marker().col() + 1).unwrap_or(u32::MAX),
            })
        })?;
    } else {
        parse_ini_source(source)?;
    }
    Ok(())
}
