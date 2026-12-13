use crate::{
    diagnostic::{LocalPrivacy, REDACTED, redact_text},
    error::{DomainError, DomainResult, ErrorKind},
};
use serde_json::Value;

pub const BUNDLE_LIMIT_BYTES: usize = 25 * 1024 * 1024;
const SUMMARY_RESERVE: usize = 64 * 1024;

pub struct DiagnosticEntry {
    name: String,
    bytes: Vec<u8>,
}
impl DiagnosticEntry {
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

pub struct DiagnosticArchive {
    entries: Vec<DiagnosticEntry>,
}
impl DiagnosticArchive {
    pub fn entries(&self) -> &[DiagnosticEntry] {
        &self.entries
    }
    pub fn uncompressed_bytes(&self) -> usize {
        self.entries.iter().map(|entry| entry.bytes.len()).sum()
    }
}

pub struct DiagnosticBundle {
    privacy: LocalPrivacy,
    anonymize: bool,
    entries: Vec<DiagnosticEntry>,
}
impl DiagnosticBundle {
    pub fn new(privacy: LocalPrivacy, anonymize: bool) -> Self {
        Self {
            privacy,
            anonymize,
            entries: Vec::new(),
        }
    }
    pub fn add_json(&mut self, name: &str, mut value: Value) -> DomainResult<()> {
        self.sanitize_json(&mut value, "");
        let bytes = serde_json::to_vec_pretty(&value).map_err(|_| invalid())?;
        self.add(name, bytes)
    }
    pub fn add_text(&mut self, name: &str, text: &str) -> DomainResult<()> {
        if name.starts_with("logs/") && text.contains("DiagnosticContext {") {
            let text: String = text
                .split_inclusive('\n')
                .map(|line| {
                    if line.contains("DiagnosticContext {") {
                        "<command context omitted; see diagnostics/commands.json>\n"
                    } else {
                        line
                    }
                })
                .collect();
            return self.add(name, self.sanitize_text(&text).into_bytes());
        }
        if name == "configs/settings.yaml" {
            let mut documents =
                yaml_rust2::YamlLoader::load_from_str(text).map_err(|_| invalid())?;
            let mut output = String::new();
            for document in &mut documents {
                let mut credentials = std::collections::BTreeSet::new();
                yaml_credentials(document, false, &mut credentials);
                self.sanitize_yaml(document, "", &credentials)?;
                yaml_rust2::YamlEmitter::new(&mut output)
                    .dump(document)
                    .map_err(|_| invalid())?;
                output.push('\n');
            }
            return self.add(name, output.into_bytes());
        }
        self.add(name, self.sanitize_text(text).into_bytes())
    }
    fn sanitize_yaml(
        &self,
        node: &mut yaml_rust2::Yaml,
        key: &str,
        credentials: &std::collections::BTreeSet<yaml_rust2::Yaml>,
    ) -> DomainResult<()> {
        use yaml_rust2::Yaml;
        if credential_key(key) || credentials.contains(node) {
            *node = Yaml::String(REDACTED.into());
            return Ok(());
        }
        match node {
            Yaml::String(text) => {
                let contextual = self.sanitize_text(&format!("{key}={text}"));
                *text = contextual
                    .split_once('=')
                    .map(|(_, text)| text.to_owned())
                    .unwrap_or_else(|| self.sanitize_text(text));
            }
            Yaml::Hash(entries) => {
                for (mut key, mut value) in std::mem::take(entries) {
                    self.sanitize_yaml(&mut value, key.as_str().unwrap_or(""), credentials)?;
                    self.sanitize_yaml(&mut key, "", credentials)?;
                    entries.insert(key, value);
                }
            }
            Yaml::Array(values) => {
                for value in values {
                    self.sanitize_yaml(value, key, credentials)?;
                }
            }
            Yaml::Alias(_) | Yaml::BadValue => return Err(invalid()),
            _ => {}
        }
        Ok(())
    }
    fn add(&mut self, name: &str, bytes: Vec<u8>) -> DomainResult<()> {
        if !allowed_name(name) || self.entries.iter().any(|entry| entry.name == name) {
            return Err(invalid());
        }
        self.entries.push(DiagnosticEntry {
            name: name.to_owned(),
            bytes,
        });
        Ok(())
    }
    fn sanitize_text(&self, text: &str) -> String {
        if self.anonymize {
            self.privacy.anonymize(text)
        } else {
            redact_text(text)
        }
    }
    fn sanitize_json(&self, value: &mut Value, key: &str) {
        sanitize_json(value, key, &|text| self.sanitize_text(text));
    }
    pub fn finish(mut self, mut summary: Value) -> DomainResult<DiagnosticArchive> {
        self.sanitize_json(&mut summary, "");
        let summary = summary.as_object_mut().ok_or_else(invalid)?;
        summary.insert(
            "local_privacy_anonymized".into(),
            Value::Bool(self.anonymize),
        );
        summary.insert("uncompressed_limit_bytes".into(), BUNDLE_LIMIT_BYTES.into());
        let mut total: usize = self.entries.iter().map(|entry| entry.bytes.len()).sum();
        let budget = BUNDLE_LIMIT_BYTES - SUMMARY_RESERVE;
        let mut truncated = Vec::new();
        for entry in self
            .entries
            .iter_mut()
            .rev()
            .filter(|entry| entry.name.starts_with("logs/"))
        {
            if total <= budget {
                break;
            }
            let remove = (total - budget).min(entry.bytes.len());
            let mut boundary = remove;
            while boundary < entry.bytes.len() && entry.bytes[boundary] & 0xc0 == 0x80 {
                boundary += 1;
            }
            entry.bytes.drain(..boundary);
            total -= boundary;
            truncated.push(serde_json::json!({"file": entry.name, "removed_head_bytes": boundary}));
        }
        if total > budget {
            return Err(invalid());
        }
        summary.insert("truncated_logs".into(), Value::Array(truncated));
        let bytes = serde_json::to_vec_pretty(&summary).map_err(|_| invalid())?;
        if bytes.len() > SUMMARY_RESERVE {
            return Err(invalid());
        }
        self.entries.insert(
            0,
            DiagnosticEntry {
                name: "system-summary.json".into(),
                bytes,
            },
        );
        Ok(DiagnosticArchive {
            entries: self.entries,
        })
    }
}

fn yaml_credentials(
    node: &yaml_rust2::Yaml,
    sensitive: bool,
    credentials: &mut std::collections::BTreeSet<yaml_rust2::Yaml>,
) {
    use yaml_rust2::Yaml;
    match node {
        Yaml::String(_) | Yaml::Integer(_) | Yaml::Real(_) | Yaml::Boolean(_) if sensitive => {
            credentials.insert(node.clone());
        }
        Yaml::Hash(entries) => {
            for (key, value) in entries {
                yaml_credentials(
                    value,
                    sensitive || key.as_str().is_some_and(credential_key),
                    credentials,
                );
            }
        }
        Yaml::Array(values) => {
            for value in values {
                yaml_credentials(value, sensitive, credentials);
            }
        }
        _ => {}
    }
}

pub fn redact_json(value: &mut Value) {
    sanitize_json(value, "", &redact_text);
}

fn sanitize_json(value: &mut Value, key: &str, sanitize: &dyn Fn(&str) -> String) {
    if credential_key(key) {
        *value = Value::String(REDACTED.to_owned());
        return;
    }
    match value {
        Value::String(text) => {
            let contextual = sanitize(&format!("{key}={text}"));
            *text = contextual
                .split_once('=')
                .map(|(_, text)| text.to_owned())
                .unwrap_or_else(|| sanitize(text));
        }
        Value::Array(values) => values
            .iter_mut()
            .for_each(|value| sanitize_json(value, key, sanitize)),
        Value::Object(values) => {
            let original = std::mem::take(values);
            for (key, mut value) in original {
                sanitize_json(&mut value, &key, sanitize);
                values.insert(sanitize(&key), value);
            }
        }
        _ => {}
    }
}

fn allowed_name(name: &str) -> bool {
    matches!(
        name,
        "configs/.wslconfig"
            | "configs/settings.yaml"
            | "configs/settings.json"
            | "diagnostics/tasks.json"
            | "diagnostics/commands.json"
            | "diagnostics/migrations.json"
    ) || name.strip_prefix("logs/").is_some_and(|name| {
        !name.is_empty()
            && !name.contains(['/', '\\'])
            && name.ends_with(".log")
            && (name.starts_with("crash-") || name.starts_with("app-"))
    })
}
fn credential_key(key: &str) -> bool {
    matches!(
        key.to_ascii_lowercase().replace('-', "_").as_str(),
        "password" | "token" | "secret" | "api_key" | "authorization" | "bearer"
    )
}
fn invalid() -> DomainError {
    DomainError::new(ErrorKind::SerializationFailed)
}
