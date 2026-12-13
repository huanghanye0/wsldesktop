use crate::{
    diagnostic::redact_text,
    error::{DomainError, DomainResult, ErrorKind},
};
use serde::Deserialize;
use std::collections::BTreeMap;
use yaml_rust2::{Yaml, YamlLoader};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialStore {
    WinCred,
    File,
}

pub fn credential_store(bytes: &[u8]) -> DomainResult<CredentialStore> {
    let text = std::str::from_utf8(bytes).map_err(|_| invalid())?;
    let documents = YamlLoader::load_from_str(text).map_err(|_| invalid())?;
    let Some(document) = documents.first() else {
        return Ok(CredentialStore::WinCred);
    };
    if !matches!(document, Yaml::Hash(_) | Yaml::Null) {
        return Err(invalid());
    }
    Ok(if document["credentialStore"].as_str() == Some("file") {
        CredentialStore::File
    } else {
        CredentialStore::WinCred
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegistryCredential {
    server: String,
    username: String,
}

impl RegistryCredential {
    pub fn new(server: impl Into<String>, username: impl Into<String>) -> Self {
        Self {
            server: redact_text(&server.into()),
            username: redact_text(&username.into()),
        }
    }
    pub fn server(&self) -> &str {
        &self.server
    }
    pub fn username(&self) -> &str {
        &self.username
    }
    pub fn display_name(&self) -> &str {
        if self.server == "https://index.docker.io/v1/" {
            "Docker Hub"
        } else {
            &self.server
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct CredentialFile {
    #[serde(default = "version_one")]
    version: u64,
    #[serde(default)]
    credentials: BTreeMap<String, CredentialEntry>,
}

#[derive(Deserialize)]
struct CredentialEntry {
    #[serde(rename = "UserName", default)]
    username: String,
}

pub fn parse_credential_index(bytes: &[u8]) -> DomainResult<Vec<RegistryCredential>> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let file: CredentialFile = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    if file.version != 1 {
        return Err(DomainError::new(ErrorKind::UnsupportedSchema {
            found: file.version,
            supported: 1,
        }));
    }
    Ok(file
        .credentials
        .into_iter()
        .map(|(server, entry)| RegistryCredential::new(server, entry.username))
        .collect())
}

fn version_one() -> u64 {
    1
}
fn invalid() -> DomainError {
    DomainError::new(ErrorKind::SerializationFailed)
}
