use crate::error::{DomainError, DomainResult, ErrorKind, ValidationCode};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fmt, ops::Range};
use yaml_rust2::{
    Yaml, YamlLoader,
    parser::{Event, Parser},
    scanner::TScalarStyle,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WslcSetting {
    CpuCount,
    MemorySize,
    MaxStorageSize,
    NetworkingMode,
    HostFileShareMode,
    DnsTunneling,
    HostLoopback,
    CredentialStore,
    PortRelay,
    DefaultBindingAddress,
    StoragePath,
    IdleTimeout,
}

impl WslcSetting {
    pub fn default_value(self) -> Option<&'static str> {
        match self {
            Self::MaxStorageSize => Some("1TB"),
            Self::NetworkingMode => Some("consomme"),
            Self::HostFileShareMode => Some("virtiofs"),
            Self::DnsTunneling => Some("true"),
            Self::HostLoopback => Some("host.wslc.internal"),
            Self::CredentialStore => Some("wincred"),
            Self::PortRelay => Some("virtionet"),
            Self::DefaultBindingAddress => Some("127.0.0.1"),
            Self::IdleTimeout => Some("30"),
            Self::CpuCount | Self::MemorySize | Self::StoragePath => None,
        }
    }
    pub fn validate(self, value: &str) -> DomainResult<()> {
        validate_setting(self, value)
    }
    pub const ALL: [Self; 12] = [
        Self::CpuCount,
        Self::MemorySize,
        Self::MaxStorageSize,
        Self::NetworkingMode,
        Self::HostFileShareMode,
        Self::DnsTunneling,
        Self::HostLoopback,
        Self::CredentialStore,
        Self::PortRelay,
        Self::DefaultBindingAddress,
        Self::StoragePath,
        Self::IdleTimeout,
    ];
    pub fn path(self) -> &'static str {
        match self {
            Self::CpuCount => "session.cpuCount",
            Self::MemorySize => "session.memorySize",
            Self::MaxStorageSize => "session.maxStorageSize",
            Self::NetworkingMode => "session.networkingMode",
            Self::HostFileShareMode => "session.hostFileShareMode",
            Self::DnsTunneling => "session.dnsTunneling",
            Self::HostLoopback => "session.hostLoopback",
            Self::CredentialStore => "credentialStore",
            Self::PortRelay => "experimental.portRelay",
            Self::DefaultBindingAddress => "session.defaultBindingAddress",
            Self::StoragePath => "session.storagePath",
            Self::IdleTimeout => "session.idleTimeout",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WslcSettingChange {
    setting: WslcSetting,
    value: String,
}

impl WslcSettingChange {
    pub fn set(setting: WslcSetting, value: impl Into<String>) -> Self {
        Self {
            setting,
            value: value.into(),
        }
    }
    pub fn restore_default(setting: WslcSetting) -> Self {
        Self::set(setting, "default")
    }
}

#[derive(Clone)]
pub struct WslcSettingsDocument {
    bytes: Vec<u8>,
    text: String,
    bom: bool,
    document: DomainResult<Yaml>,
}

impl fmt::Debug for WslcSettingsDocument {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WslcSettingsDocument")
            .field("bytes", &self.bytes.len())
            .finish()
    }
}

impl WslcSettingsDocument {
    pub fn from_bytes(bytes: Vec<u8>) -> DomainResult<Self> {
        let document = Self::from_source_bytes(bytes)?;
        document.document.as_ref().map_err(Clone::clone)?;
        Ok(document)
    }
    pub(super) fn from_source_bytes(bytes: Vec<u8>) -> DomainResult<Self> {
        let bom = bytes.starts_with(b"\xef\xbb\xbf");
        let text = std::str::from_utf8(if bom { &bytes[3..] } else { &bytes })
            .map_err(|_| invalid("settings.yaml"))?
            .to_owned();
        let document = validate_document(&text);
        Ok(Self {
            bytes,
            text,
            bom,
            document,
        })
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub(super) fn source_text(&self) -> &str {
        &self.text
    }
    pub fn fingerprint(&self) -> [u8; 32] {
        Sha256::digest(&self.bytes).into()
    }
    pub fn value(&self, setting: WslcSetting) -> DomainResult<Option<String>> {
        setting_from_document(self.document.as_ref().map_err(Clone::clone)?, setting)
    }
    pub fn validate_values(&self) -> DomainResult<()> {
        self.document.as_ref().map_err(Clone::clone)?;
        for setting in WslcSetting::ALL {
            if let Some(value) = self.value(setting)? {
                setting.validate(&value)?;
            }
        }
        Ok(())
    }
    pub fn unknown_paths(&self) -> DomainResult<Vec<String>> {
        let document = self.document.as_ref().map_err(Clone::clone)?;
        let known = known_paths();
        let mut unknown: Vec<Vec<String>> = Vec::new();
        for path in yaml_paths(document)? {
            if !known.contains(&path) && !unknown.iter().any(|prefix| path.starts_with(prefix)) {
                unknown.push(path);
            }
        }
        Ok(unknown.into_iter().map(|path| path.join(".")).collect())
    }
    pub fn validate_replacement(&self, replacement: &Self) -> DomainResult<()> {
        replacement.validate_values()?;
        let before = match &self.document {
            Ok(document) => yaml_paths(document)?,
            Err(_) => BTreeSet::new(),
        };
        let after = yaml_paths(replacement.document.as_ref().map_err(Clone::clone)?)?;
        let known = known_paths();
        for path in after.difference(&before) {
            if !known.contains(path) {
                return Err(invalid(&path.join(".")));
            }
        }
        Ok(())
    }
    pub fn with_changes(&self, changes: &[WslcSettingChange]) -> DomainResult<Vec<u8>> {
        self.patch_changes(changes, true)
    }
    pub(super) fn with_draft_changes(
        &self,
        changes: &[WslcSettingChange],
    ) -> DomainResult<Vec<u8>> {
        self.patch_changes(changes, false)
    }
    fn patch_changes(
        &self,
        changes: &[WslcSettingChange],
        validate_values: bool,
    ) -> DomainResult<Vec<u8>> {
        let mut text = self.text.clone();
        for change in changes {
            if validate_values {
                validate_setting(change.setting, &change.value)?;
            }
            let replacement = yaml_value(&change.value)?;
            let expected_node = YamlLoader::load_from_str(&replacement)
                .map_err(|_| invalid(change.setting.path()))?
                .remove(0);
            let expected = scalar_value(&expected_node)?;
            if setting_value(&text, change.setting)? == expected {
                continue;
            }
            let mut expected_document = YamlLoader::load_from_str(&text)
                .map_err(|_| invalid("settings.yaml"))?
                .into_iter()
                .next()
                .unwrap_or(Yaml::Null);
            replace_yaml_value(
                &mut expected_document,
                &change.setting.path().split('.').collect::<Vec<_>>(),
                expected_node,
            )?;
            match find_node(&text, change.setting.path())? {
                Some(SourceNode::Scalar { range, .. }) => {
                    replace_scalar(&mut text, range, &replacement)
                }
                Some(_) => return Err(DomainError::new(ErrorKind::UnsupportedCapability)),
                None => insert_setting(&mut text, change.setting, &replacement)?,
            }
            validate_document(&text)?;
            let document = YamlLoader::load_from_str(&text)
                .map_err(|_| invalid("settings.yaml"))?
                .into_iter()
                .next()
                .unwrap_or(Yaml::Null);
            if document != expected_document {
                return Err(DomainError::new(ErrorKind::UnsupportedCapability));
            }
        }
        let mut bytes = if self.bom {
            vec![0xef, 0xbb, 0xbf]
        } else {
            Vec::new()
        };
        bytes.extend_from_slice(text.as_bytes());
        Ok(bytes)
    }
}

fn known_paths() -> BTreeSet<Vec<String>> {
    let mut known = BTreeSet::new();
    for setting in WslcSetting::ALL {
        let path: Vec<_> = setting.path().split('.').map(str::to_owned).collect();
        for length in 1..=path.len() {
            known.insert(path[..length].to_vec());
        }
    }
    known
}

fn replace_yaml_value(node: &mut Yaml, path: &[&str], value: Yaml) -> DomainResult<()> {
    if path.is_empty() {
        *node = value;
        return Ok(());
    }
    if matches!(node, Yaml::Null | Yaml::BadValue) {
        *node = Yaml::Hash(Default::default());
    }
    let Yaml::Hash(entries) = node else {
        return Err(DomainError::new(ErrorKind::UnsupportedCapability));
    };
    let key = Yaml::String(path[0].into());
    if !entries.contains_key(&key) {
        entries.insert(key.clone(), Yaml::Null);
    }
    replace_yaml_value(entries.get_mut(&key).unwrap(), &path[1..], value)
}

fn yaml_paths(document: &Yaml) -> DomainResult<BTreeSet<Vec<String>>> {
    fn collect(
        node: &Yaml,
        prefix: &[String],
        paths: &mut BTreeSet<Vec<String>>,
    ) -> DomainResult<()> {
        if let Yaml::Hash(entries) = node {
            for (key, value) in entries {
                let key = scalar_value(key)?.ok_or_else(|| invalid("settings.yaml"))?;
                let mut path = prefix.to_vec();
                path.push(key);
                paths.insert(path.clone());
                collect(value, &path, paths)?;
            }
        }
        Ok(())
    }
    let mut paths = BTreeSet::new();
    collect(document, &[], &mut paths)?;
    Ok(paths)
}

fn setting_value(text: &str, setting: WslcSetting) -> DomainResult<Option<String>> {
    let documents = YamlLoader::load_from_str(text).map_err(|_| invalid("settings.yaml"))?;
    let Some(node) = documents.first() else {
        return Ok(None);
    };
    setting_from_document(node, setting)
}

fn setting_from_document(mut node: &Yaml, setting: WslcSetting) -> DomainResult<Option<String>> {
    for key in setting.path().split('.') {
        node = &node[key];
    }
    scalar_value(node)
}

fn scalar_value(node: &Yaml) -> DomainResult<Option<String>> {
    match node {
        Yaml::String(value) | Yaml::Real(value) => Ok(Some(value.clone())),
        Yaml::Boolean(value) => Ok(Some(value.to_string())),
        Yaml::Integer(value) => Ok(Some(value.to_string())),
        Yaml::Null | Yaml::BadValue => Ok(None),
        _ => Err(invalid("settings.yaml")),
    }
}

fn validate_document(text: &str) -> DomainResult<Yaml> {
    let documents = YamlLoader::load_from_str(text).map_err(|_| invalid("settings.yaml"))?;
    if documents.len() > 1
        || documents
            .first()
            .is_some_and(|document| !matches!(document, Yaml::Hash(_) | Yaml::Null))
    {
        return Err(invalid("settings.yaml"));
    }
    Ok(documents.into_iter().next().unwrap_or(Yaml::Null))
}

fn validate_setting(setting: WslcSetting, value: &str) -> DomainResult<()> {
    if value == "default" {
        return Ok(());
    }
    let value = if matches!(
        setting,
        WslcSetting::MemorySize | WslcSetting::MaxStorageSize
    ) {
        value.trim_start()
    } else {
        value
    };
    if value.is_empty() || value.chars().any(char::is_control) {
        return Err(invalid(setting.path()));
    }
    let valid = match setting {
        WslcSetting::CpuCount | WslcSetting::IdleTimeout => {
            value.parse::<u32>().is_ok_and(|value| value > 0)
        }
        WslcSetting::NetworkingMode => matches!(value, "none" | "nat" | "consomme"),
        WslcSetting::HostFileShareMode => matches!(value, "plan9" | "virtiofs"),
        WslcSetting::DnsTunneling => matches!(value, "true" | "false"),
        WslcSetting::CredentialStore => matches!(value, "file" | "wincred"),
        WslcSetting::PortRelay => matches!(value, "virtionet" | "wslrelay"),
        WslcSetting::DefaultBindingAddress => value.parse::<std::net::Ipv4Addr>().is_ok(),
        WslcSetting::StoragePath => windows_absolute_path(value),
        WslcSetting::MemorySize | WslcSetting::MaxStorageSize => {
            binary_storage_bytes(value.trim_start())
                .is_some_and(|bytes| (1..=u64::from(u32::MAX)).contains(&(bytes / 1_048_576)))
        }
        _ => true,
    };
    if valid {
        Ok(())
    } else {
        Err(invalid(setting.path()))
    }
}

fn windows_absolute_path(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.first().is_some_and(u8::is_ascii_alphabetic)
        && bytes.get(1) == Some(&b':')
        && bytes.get(2).is_some_and(|ch| matches!(ch, b'\\' | b'/'))
    {
        return true;
    }
    if bytes.len() < 3 || !matches!(bytes[0], b'\\' | b'/') || bytes[1] != bytes[0] {
        return false;
    }
    value[2..].find(['\\', '/']).is_some_and(|end| end > 0)
}

pub fn binary_storage_bytes(value: &str) -> Option<u64> {
    let (number, suffix) = if let Some((number, suffix)) = value.split_once(' ') {
        (number, suffix)
    } else {
        let end = value.rfind(|ch: char| ch.is_ascii_digit() || ch == '.')? + 1;
        (&value[..end], &value[end..])
    };
    let number = number.strip_prefix('+').unwrap_or(number);
    let suffix = suffix.to_ascii_lowercase();
    let multiplier = if suffix.is_empty() || suffix == "b" {
        1
    } else {
        if suffix.len() > 3
            || suffix.len() == 2 && !suffix.ends_with('b')
            || suffix.len() == 3 && !suffix.ends_with("ib")
        {
            return None;
        }
        let unit = "kmgtp".find(char::from(*suffix.as_bytes().first()?))?;
        1024u64.checked_pow(u32::try_from(unit + 1).ok()?)?
    };
    if !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()) {
        number.parse::<u64>().ok()?.checked_mul(multiplier)
    } else {
        let value = number.parse::<f64>().ok()?;
        let bytes = value * multiplier as f64;
        (value.is_finite() && value >= 0. && bytes.is_finite() && bytes < u64::MAX as f64)
            .then_some(bytes as u64)
    }
}

fn yaml_value(value: &str) -> DomainResult<String> {
    if value.is_empty() || value.eq_ignore_ascii_case("null") {
        return serde_json::to_string(value).map_err(|_| invalid("value"));
    }
    if value
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || "._/-".contains(ch))
    {
        Ok(value.to_owned())
    } else {
        serde_json::to_string(value).map_err(|_| invalid("value"))
    }
}

struct Frame {
    path: Vec<String>,
    key: Option<(String, usize)>,
    start: usize,
    flow: bool,
}

enum SourceNode {
    Scalar {
        range: Range<usize>,
        key_start: usize,
        is_null: bool,
    },
    Mapping {
        start: usize,
        end: usize,
        flow: bool,
    },
    Other,
}

fn find_node(text: &str, target: &str) -> DomainResult<Option<SourceNode>> {
    let target: Vec<String> = if target.is_empty() {
        Vec::new()
    } else {
        target.split('.').map(str::to_owned).collect()
    };
    let mut parser = Parser::new_from_str(text);
    let mut frames: Vec<Frame> = Vec::new();
    let mut skipped = 0;
    loop {
        let (event, marker) = parser.next_token().map_err(|_| invalid("settings.yaml"))?;
        if skipped > 0 {
            match event {
                Event::MappingStart(..) | Event::SequenceStart(..) => skipped += 1,
                Event::MappingEnd | Event::SequenceEnd => skipped -= 1,
                _ => {}
            }
            continue;
        }
        match event {
            Event::StreamEnd => break,
            Event::MappingStart(..) => {
                let (path, inherited_flow) = if let Some(parent) = frames.last_mut() {
                    let (key, _) = parent.key.take().ok_or_else(|| invalid("settings.yaml"))?;
                    (join_path(&parent.path, &key), parent.flow)
                } else {
                    (Vec::new(), false)
                };
                let start = marker_byte_offset(text, marker.index())?;
                frames.push(Frame {
                    path,
                    key: None,
                    start,
                    flow: inherited_flow || text.as_bytes().get(start) == Some(&b'{'),
                });
            }
            Event::MappingEnd => {
                if let Some(frame) = frames.pop()
                    && frame.path == target
                {
                    return Ok(Some(SourceNode::Mapping {
                        start: frame.start,
                        end: marker_byte_offset(text, marker.index())?,
                        flow: text.as_bytes().get(frame.start) == Some(&b'{'),
                    }));
                }
            }
            Event::SequenceStart(..) => {
                if let Some(frame) = frames.last_mut()
                    && let Some((key, _)) = frame.key.take()
                    && join_path(&frame.path, &key) == target
                {
                    return Ok(Some(SourceNode::Other));
                }
                skipped = 1;
            }
            Event::Scalar(value, style, _, _) => {
                if let Some(frame) = frames.last_mut() {
                    if let Some((key, key_start)) = frame.key.take() {
                        if join_path(&frame.path, &key) == target {
                            let range = if value.is_empty() && style == TScalarStyle::Plain {
                                empty_scalar_range(text, key_start)?
                            } else {
                                let limit = marker_byte_offset(
                                    text,
                                    parser
                                        .peek()
                                        .map_err(|_| invalid("settings.yaml"))?
                                        .1
                                        .index(),
                                )?;
                                let mut start = marker_byte_offset(text, marker.index())?;
                                if matches!(style, TScalarStyle::Literal | TScalarStyle::Folded) {
                                    let header = text[key_start..start]
                                        .lines()
                                        .next()
                                        .ok_or_else(|| invalid("settings.yaml"))?;
                                    let header = header.split('#').next().unwrap();
                                    start = key_start
                                        + header
                                            .rfind(['|', '>'])
                                            .ok_or_else(|| invalid("settings.yaml"))?;
                                }
                                scalar_range(text, start, style, frame.flow, limit)?
                            };
                            return Ok(Some(SourceNode::Scalar {
                                range,
                                key_start,
                                is_null: style == TScalarStyle::Plain
                                    && matches!(value.as_str(), "" | "null" | "~"),
                            }));
                        }
                    } else {
                        frame.key = Some((value, marker_byte_offset(text, marker.index())?));
                    }
                } else if target.is_empty() {
                    let start = marker_byte_offset(text, marker.index())?;
                    return Ok(Some(SourceNode::Scalar {
                        range: scalar_range(text, start, style, false, text.len())?,
                        key_start: start,
                        is_null: style == TScalarStyle::Plain
                            && matches!(value.as_str(), "" | "null" | "~"),
                    }));
                }
            }
            Event::Alias(_) => {
                if let Some(frame) = frames.last_mut() {
                    let (key, key_start) =
                        frame.key.take().ok_or_else(|| invalid("settings.yaml"))?;
                    if join_path(&frame.path, &key) == target {
                        let start = marker_byte_offset(text, marker.index())?;
                        return Ok(Some(SourceNode::Scalar {
                            range: scalar_range(
                                text,
                                start,
                                TScalarStyle::Plain,
                                frame.flow,
                                text.len(),
                            )?,
                            key_start,
                            is_null: false,
                        }));
                    }
                }
            }
            _ => {}
        }
    }
    Ok(None)
}

fn empty_scalar_range(text: &str, key_start: usize) -> DomainResult<Range<usize>> {
    let source = &text[key_start..];
    let colon = source.find(':').ok_or_else(|| invalid("settings.yaml"))?;
    let start = key_start + colon + 1;
    let whitespace = text[start..].len() - text[start..].trim_start_matches([' ', '\t']).len();
    Ok(start + whitespace..start + whitespace)
}

fn replace_scalar(text: &mut String, range: Range<usize>, value: &str) {
    let prefix =
        if range.is_empty() && text.as_bytes().get(range.start.wrapping_sub(1)) == Some(&b':') {
            " "
        } else {
            ""
        };
    let suffix = if range.is_empty() && text.as_bytes().get(range.end) == Some(&b'#') {
        " "
    } else {
        ""
    };
    let original = &text[range.clone()];
    let header_comment = if original.starts_with(['|', '>']) {
        original
            .lines()
            .next()
            .and_then(|line| {
                line.find('#').map(|ix| {
                    let start = line[..ix].trim_end().len();
                    &line[start..]
                })
            })
            .unwrap_or("")
    } else {
        ""
    };
    text.replace_range(range, &format!("{prefix}{value}{header_comment}{suffix}"));
}

fn insert_setting(text: &mut String, setting: WslcSetting, value: &str) -> DomainResult<()> {
    if let Some((parent, key)) = setting.path().split_once('.') {
        match find_node(text, parent)? {
            Some(mapping @ SourceNode::Mapping { .. }) => {
                insert_property(text, Some(mapping), key, value)
            }
            Some(SourceNode::Scalar {
                range,
                key_start,
                is_null: true,
            }) => {
                text.replace_range(range, "");
                let indent = indentation(text, key_start);
                let end = text[key_start..]
                    .find('\n')
                    .map_or(text.len(), |ix| key_start + ix + 1);
                let newline = newline(text);
                let separator = if text[..end].ends_with('\n') {
                    ""
                } else {
                    newline
                };
                text.insert_str(
                    end,
                    &format!("{separator}{indent}  {key}: {value}{newline}"),
                );
                Ok(())
            }
            Some(_) => Err(DomainError::new(ErrorKind::UnsupportedCapability)),
            None => {
                let root = find_node(text, "")?;
                let nested = if matches!(&root, Some(SourceNode::Mapping { flow: true, .. })) {
                    format!("{{{key}: {value}}}")
                } else {
                    format!("{}  {key}: {value}", newline(text))
                };
                insert_property(text, root, parent, &nested)
            }
        }
    } else {
        insert_property(text, find_node(text, "")?, setting.path(), value)
    }
}

fn insert_property(
    text: &mut String,
    node: Option<SourceNode>,
    key: &str,
    value: &str,
) -> DomainResult<()> {
    let gap = if value.starts_with(['\n', '\r']) {
        ""
    } else {
        " "
    };
    match node {
        Some(SourceNode::Mapping {
            start,
            end,
            flow: true,
        }) => {
            let separator = if text[start + 1..end].trim().is_empty() {
                ""
            } else {
                ", "
            };
            text.insert_str(end, &format!("{separator}{key}:{gap}{value}"));
        }
        Some(SourceNode::Mapping {
            start,
            end,
            flow: false,
        }) => {
            let newline = newline(text);
            let separator = if text[..end].ends_with('\n') {
                ""
            } else {
                newline
            };
            text.insert_str(
                end,
                &format!(
                    "{separator}{}{key}:{gap}{value}{newline}",
                    indentation(text, start)
                ),
            );
        }
        Some(SourceNode::Scalar {
            range,
            is_null: true,
            ..
        }) => {
            let newline = newline(text);
            let separator = if range.is_empty() && !text.is_empty() && !text.ends_with('\n') {
                newline
            } else {
                ""
            };
            let suffix = if range.is_empty() { newline } else { "" };
            text.replace_range(range, &format!("{separator}{key}:{gap}{value}{suffix}"));
        }
        None => {
            let newline = newline(text);
            let separator = if text.is_empty() || text.ends_with('\n') {
                ""
            } else {
                newline
            };
            text.push_str(&format!("{separator}{key}:{gap}{value}{newline}"));
        }
        _ => return Err(DomainError::new(ErrorKind::UnsupportedCapability)),
    }
    Ok(())
}

fn indentation(text: &str, start: usize) -> &str {
    let line = text[..start].rfind('\n').map_or(0, |ix| ix + 1);
    let length = text[line..].len() - text[line..].trim_start_matches(' ').len();
    &text[line..line + length]
}

fn newline(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

fn join_path(parent: &[String], key: &str) -> Vec<String> {
    let mut path = parent.to_vec();
    path.push(key.to_owned());
    path
}

fn marker_byte_offset(text: &str, character: usize) -> DomainResult<usize> {
    text.char_indices()
        .nth(character)
        .map(|(offset, _)| offset)
        .or_else(|| (character == text.chars().count()).then_some(text.len()))
        .ok_or_else(|| invalid("settings.yaml"))
}

fn scalar_range(
    text: &str,
    start: usize,
    style: TScalarStyle,
    flow: bool,
    limit: usize,
) -> DomainResult<Range<usize>> {
    let source = text.get(start..).ok_or_else(|| invalid("settings.yaml"))?;
    match style {
        TScalarStyle::Plain => {
            let mut previous = ' ';
            let mut end = source.len();
            for (ix, ch) in source.char_indices() {
                if ch == '#' && previous.is_whitespace()
                    || flow && ",]}".contains(ch)
                    || matches!(ch, '\r' | '\n') && source.starts_with('*')
                    || start + ix >= limit
                {
                    end = ix;
                    break;
                }
                previous = ch;
            }
            Ok(start..start + source[..end].trim_end().len())
        }
        TScalarStyle::SingleQuoted | TScalarStyle::DoubleQuoted => {
            let quote = if style == TScalarStyle::SingleQuoted {
                '\''
            } else {
                '"'
            };
            let mut chars = source.char_indices().skip(1).peekable();
            while let Some((ix, ch)) = chars.next() {
                if quote == '"' && ch == '\\' {
                    chars.next();
                } else if ch == quote {
                    if quote == '\'' && chars.peek().is_some_and(|(_, ch)| *ch == quote) {
                        chars.next();
                    } else {
                        return Ok(start..start + ix + 1);
                    }
                }
            }
            Err(invalid("settings.yaml"))
        }
        TScalarStyle::Literal | TScalarStyle::Folded => {
            let base_indent = indentation(text, start).len();
            let mut offset = 0;
            let mut end = source.lines().next().map_or(0, str::len);
            for (ix, line) in source[..limit.saturating_sub(start)]
                .split_inclusive('\n')
                .enumerate()
            {
                let content = line.trim_end_matches(['\r', '\n']);
                if ix > 0 && !content.trim().is_empty() {
                    let indent = content.len() - content.trim_start_matches(' ').len();
                    if indent <= base_indent {
                        break;
                    }
                    end = offset + content.len();
                }
                offset += line.len();
            }
            Ok(start..start + end)
        }
    }
}

fn invalid(field: &str) -> DomainError {
    DomainError::new(ErrorKind::ValidationFailed {
        field: field.into(),
        code: ValidationCode::InvalidValue,
    })
}
