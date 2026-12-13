use crate::error::{DomainError, DomainResult, ErrorKind};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigIniEntry {
    section: String,
    key: String,
    value: String,
    line: u32,
}

impl ConfigIniEntry {
    pub fn section(&self) -> &str {
        &self.section
    }
    pub fn key(&self) -> &str {
        &self.key
    }
    pub fn value(&self) -> &str {
        &self.value
    }
    pub fn line(&self) -> u32 {
        self.line
    }
    pub fn qualified_key(&self) -> String {
        if self.section.is_empty() {
            self.key.clone()
        } else {
            format!("{}.{}", self.section, self.key)
        }
    }
}

pub fn parse_ini_source(text: &str) -> DomainResult<Vec<ConfigIniEntry>> {
    let mut entries = Vec::new();
    let mut section = String::new();
    let mut offset = 0;
    let mut continued_until = 0;
    for (ix, line) in text.split_inclusive('\n').enumerate() {
        let line_number = u32::try_from(ix + 1).unwrap_or(u32::MAX);
        if offset < continued_until {
            offset += line.len();
            continue;
        }
        let content = line
            .trim_start_matches([' ', '\t'])
            .trim_end_matches(['\r', '\n']);
        let column = u32::try_from(line.len() - line.trim_start_matches([' ', '\t']).len() + 1)
            .unwrap_or(u32::MAX);
        let invalid = || {
            DomainError::new(ErrorKind::ConfigSyntaxError {
                line: line_number,
                column,
            })
        };
        if content.is_empty() || content.starts_with('#') {
            offset += line.len();
            continue;
        }
        if let Some(header) = content.strip_prefix('[') {
            let (name, suffix) = header.split_once(']').ok_or_else(invalid)?;
            if !valid_name(name)
                || !suffix.trim().is_empty() && !suffix.trim_start().starts_with('#')
            {
                return Err(invalid());
            }
            section = name.to_ascii_lowercase();
        } else {
            let (key, _) = content.split_once('=').ok_or_else(invalid)?;
            let key = key.trim_end_matches([' ', '\t']);
            if !valid_name(key) {
                return Err(invalid());
            }
            let start = offset + line.find('=').unwrap() + 1;
            let start =
                start + text[start..].len() - text[start..].trim_start_matches([' ', '\t']).len();
            let (end, value) =
                crate::wsl_config::parse_value(&text[start..]).map_err(|_| invalid())?;
            continued_until = start + end;
            entries.push(ConfigIniEntry {
                section: section.clone(),
                key: key.to_ascii_lowercase(),
                value,
                line: line_number,
            });
        }
        offset += line.len();
    }
    Ok(entries)
}

fn valid_name(name: &str) -> bool {
    name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && name.bytes().all(|ch| ch.is_ascii_alphanumeric())
}

pub(super) fn deduplicate_ini_source(text: &str) -> DomainResult<String> {
    let entries = parse_ini_source(text)?;
    let mut seen = std::collections::BTreeSet::new();
    let mut offsets = Vec::new();
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        offsets.push(offset);
        offset += line.len();
    }
    let mut removals = Vec::new();
    for entry in entries {
        if seen.insert(entry.qualified_key()) {
            continue;
        }
        let start = offsets[entry.line() as usize - 1];
        let value_start = start + text[start..].find('=').unwrap() + 1;
        let value_start = value_start + text[value_start..].len()
            - text[value_start..].trim_start_matches([' ', '\t']).len();
        let (length, _) = crate::wsl_config::parse_value(&text[value_start..])?;
        let value_end = value_start + length;
        let end = text[value_end..]
            .find('\n')
            .map_or(text.len(), |ix| value_end + ix + 1);
        let suffix = &text[value_end..end];
        let replacement = suffix.find('#').map_or_else(String::new, |comment| {
            let indent = text[start..].len() - text[start..].trim_start_matches([' ', '\t']).len();
            format!("{}{}", &text[start..start + indent], &suffix[comment..])
        });
        removals.push((start, end, replacement));
    }
    let mut result = text.to_owned();
    for (start, end, replacement) in removals.into_iter().rev() {
        result.replace_range(start..end, &replacement);
    }
    Ok(result)
}
