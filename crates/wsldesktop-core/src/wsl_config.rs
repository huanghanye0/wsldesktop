use crate::error::{DomainError, DomainResult, ErrorKind, ValidationCode};
use sha2::{Digest, Sha256};
use std::{
    fmt,
    path::{Path, PathBuf},
};

#[derive(Clone)]
pub struct WslConfigDocument {
    bytes: Vec<u8>,
    text: String,
    encoding: Encoding,
}
#[derive(Clone, Copy)]
enum Encoding {
    Utf8 { bom: bool },
    Utf16Le,
}

impl fmt::Debug for WslConfigDocument {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WslConfigDocument")
            .field("bytes", &self.bytes.len())
            .finish()
    }
}

impl WslConfigDocument {
    pub fn from_bytes(bytes: Vec<u8>) -> DomainResult<Self> {
        let (text, encoding) = if bytes.starts_with(&[0xff, 0xfe]) {
            if !bytes.len().is_multiple_of(2) {
                return Err(invalid_config());
            }
            let units = bytes[2..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect::<Vec<_>>();
            (
                String::from_utf16(&units).map_err(|_| invalid_config())?,
                Encoding::Utf16Le,
            )
        } else {
            let bom = bytes.starts_with(&[0xef, 0xbb, 0xbf]);
            (
                std::str::from_utf8(if bom { &bytes[3..] } else { &bytes })
                    .map_err(|_| invalid_config())?
                    .to_string(),
                Encoding::Utf8 { bom },
            )
        };
        if text.contains('\0') {
            return Err(invalid_config());
        }
        Ok(Self {
            bytes,
            text,
            encoding,
        })
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub(crate) fn text(&self) -> &str {
        &self.text
    }
    pub fn fingerprint(&self) -> [u8; 32] {
        Sha256::digest(&self.bytes).into()
    }
    pub fn with_changes(
        &self,
        changes: &[crate::configuration::IniChange],
    ) -> DomainResult<Vec<u8>> {
        Ok(self.encode_text(&crate::configuration::patch_ini(&self.text, changes, true)?))
    }
    pub fn value(&self, section: &str, key: &str) -> DomainResult<Option<String>> {
        let value = find_key(&self.text, section, key)?.map(|(_, _, value)| value);
        if value.is_none() && crate::configuration::is_legacy_network_key(section, key) {
            Ok(find_key(&self.text, "experimental", key)?.map(|(_, _, value)| value))
        } else {
            Ok(value)
        }
    }
    pub fn install_location(&self) -> DomainResult<Option<PathBuf>> {
        let Some((_, _, value)) = find_install_key(&self.text)? else {
            return Ok(None);
        };
        if value.is_empty() {
            return Ok(None);
        }
        let path = PathBuf::from(value);
        validate_location(&path)?;
        Ok(Some(path))
    }
    pub fn with_install_location(&self, path: &Path) -> DomainResult<Vec<u8>> {
        validate_location(path)?;
        if self.install_location().ok().flatten().as_deref() == Some(path) {
            return Ok(self.bytes.clone());
        }
        let value = format!(
            "\"{}\"",
            path.to_string_lossy()
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
        );
        let newline = if self.text.contains("\r\n") || !self.text.contains('\n') {
            "\r\n"
        } else {
            "\n"
        };
        let text = if let Some((start, end, _)) = find_install_key(&self.text)? {
            format!("{}{}{}", &self.text[..start], value, &self.text[end..])
        } else if let Some(end) = general_header_end(&self.text) {
            let separator = if self.text[..end].ends_with('\n') {
                ""
            } else {
                newline
            };
            format!(
                "{}{separator}distributionInstallPath = {value}{newline}{}",
                &self.text[..end],
                &self.text[end..]
            )
        } else {
            let separator = if self.text.is_empty() {
                String::new()
            } else if self.text.ends_with('\n') {
                newline.into()
            } else {
                newline.repeat(2)
            };
            format!(
                "{}{separator}[general]{newline}distributionInstallPath = {value}{newline}",
                self.text
            )
        };
        Ok(self.encode_text(&text))
    }
    pub(crate) fn encode_text(&self, text: &str) -> Vec<u8> {
        match self.encoding {
            Encoding::Utf8 { bom } => {
                let mut bytes = if bom {
                    vec![0xef, 0xbb, 0xbf]
                } else {
                    Vec::new()
                };
                bytes.extend_from_slice(text.as_bytes());
                bytes
            }
            Encoding::Utf16Le => {
                let mut bytes = vec![0xff, 0xfe];
                bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
                bytes
            }
        }
    }
}

fn general_header_end(text: &str) -> Option<usize> {
    section_header_end(text, "general")
}

pub(crate) fn section_header_end(text: &str, target: &str) -> Option<usize> {
    let mut offset = 0;
    let mut continued_until = 0;
    for line in text.split_inclusive('\n') {
        if offset < continued_until {
            offset += line.len();
            continue;
        }
        let trimmed = line.trim_start_matches([' ', '\t']);
        if let Some((section, _)) = trimmed
            .strip_prefix('[')
            .and_then(|line| line.split_once(']'))
        {
            if section.eq_ignore_ascii_case(target) {
                return Some(offset + line.len());
            }
        } else if !trimmed.starts_with('#')
            && let Some(value_offset) = line.find('=')
        {
            let value_offset = value_offset + 1;
            let leading = line[value_offset..].len()
                - line[value_offset..].trim_start_matches([' ', '\t']).len();
            let start = offset + value_offset + leading;
            if let Ok((end, _)) = parse_value(&text[start..]) {
                continued_until = start + end;
            }
        }
        offset += line.len();
    }
    None
}

fn find_install_key(text: &str) -> DomainResult<Option<(usize, usize, String)>> {
    find_key(text, "general", "distributionInstallPath")
}

pub(crate) fn find_key(
    text: &str,
    target_section: &str,
    target_key: &str,
) -> DomainResult<Option<(usize, usize, String)>> {
    let mut in_section = false;
    let mut offset = 0;
    let mut continued_until = 0;
    for line in text.split_inclusive('\n') {
        if offset < continued_until {
            offset += line.len();
            continue;
        }
        let trimmed = line.trim_start_matches([' ', '\t']);
        if let Some(section) = trimmed
            .strip_prefix('[')
            .and_then(|line| line.split_once(']'))
        {
            in_section = section.0.eq_ignore_ascii_case(target_section);
        } else if !trimmed.starts_with('#')
            && let Some((key, _)) = trimmed.split_once('=')
        {
            let value_offset = line.find('=').expect("matched assignment") + 1;
            let leading = line[value_offset..].len()
                - line[value_offset..].trim_start_matches([' ', '\t']).len();
            let start = offset + value_offset + leading;
            let parsed = parse_value(&text[start..]);
            if in_section
                && key
                    .trim_end_matches([' ', '\t'])
                    .eq_ignore_ascii_case(target_key)
            {
                let (end, value) = parsed?;
                return Ok(Some((start, start + end, value)));
            }
            if let Ok((end, _)) = parsed {
                continued_until = start + end;
            }
        }
        offset += line.len();
    }
    Ok(None)
}

pub(crate) fn parse_value(input: &str) -> DomainResult<(usize, String)> {
    let mut chars = input.char_indices().peekable();
    let mut quoted = false;
    let mut value = String::new();
    let mut syntax_end = 0;
    let mut value_end = 0;
    while let Some((index, ch)) = chars.next() {
        if matches!(ch, '\r' | '\n') || ch == '#' && !quoted {
            break;
        }
        match ch {
            '"' => {
                quoted = !quoted;
                syntax_end = index + 1;
            }
            '\\' => {
                let (next_index, next) = chars.next().ok_or_else(invalid_config)?;
                if next == '\n' {
                    syntax_end = next_index + 1;
                    continue;
                }
                if next == '\r' && chars.peek().is_some_and(|(_, ch)| *ch == '\n') {
                    let (last_index, _) = chars.next().expect("line feed follows carriage return");
                    syntax_end = last_index + 1;
                    continue;
                }
                let decoded = match next {
                    '\\' => '\\',
                    '"' => '"',
                    'n' => '\n',
                    't' => '\t',
                    'b' => '\x08',
                    _ => return Err(invalid_config()),
                };
                value.push(decoded);
                syntax_end = next_index + next.len_utf8();
                value_end = value.len();
            }
            _ => {
                value.push(ch);
                if quoted || !matches!(ch, ' ' | '\t') {
                    value_end = value.len();
                }
                if !matches!(ch, ' ' | '\t') {
                    syntax_end = index + ch.len_utf8();
                }
            }
        }
    }
    if quoted {
        return Err(invalid_config());
    }
    value.truncate(value_end);
    Ok((syntax_end, value))
}

pub(crate) fn validate_location(path: &Path) -> DomainResult<()> {
    let text = path.to_string_lossy().replace('/', "\\");
    let extended = text.starts_with(r"\\?\");
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    let drive_absolute = text.as_bytes().get(1) == Some(&b':')
        && text.as_bytes().get(2) == Some(&b'\\')
        && text.as_bytes()[0].is_ascii_alphabetic();
    if text.is_empty()
        || text.starts_with(r"\\")
        || text.to_ascii_lowercase().starts_with("unc\\")
        || (!path.is_absolute() && !drive_absolute)
        || extended && !drive_absolute
        || text
            .split('\\')
            .enumerate()
            .any(|(ix, part)| part.contains(':') && !(ix == 0 && drive_absolute && part.len() == 2))
        || text
            .chars()
            .any(|ch| ch.is_control() || "\"*?<>|".contains(ch))
        || text
            .split('\\')
            .any(|part| matches!(part, "." | "..") || part.ends_with(['.', ' ']))
    {
        Err(DomainError::new(ErrorKind::InvalidPath {
            path: path.into(),
        }))
    } else {
        Ok(())
    }
}
fn invalid_config() -> DomainError {
    DomainError::new(ErrorKind::ValidationFailed {
        field: ".wslconfig".into(),
        code: ValidationCode::InvalidValue,
    })
}
