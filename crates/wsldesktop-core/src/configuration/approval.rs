use super::{ConfigDocument, ConfigSnapshot, parse_ini_source};
use crate::error::{DomainError, DomainResult, ErrorKind, ValidationCode};
use crate::ports::WslDistro;
use sha2::{Digest, Sha256};

#[derive(Clone, Debug)]
pub struct ConfigSourceApproval {
    fingerprint: [u8; 32],
}

#[derive(Clone, Debug)]
pub struct DefaultUserApproval {
    distro: WslDistro,
    user: String,
    fingerprint: [u8; 32],
}
impl DefaultUserApproval {
    pub fn new(distro: &WslDistro, snapshot: &ConfigSnapshot) -> DomainResult<Self> {
        if distro.registry_id.is_none() || distro.is_orphaned {
            return Err(DomainError::new(ErrorKind::UnsupportedCapability));
        }
        let ConfigDocument::WslConf(document) = snapshot.document() else {
            return Err(DomainError::new(ErrorKind::UnsupportedCapability));
        };
        parse_ini_source(snapshot.document().source_text())?;
        let user = document
            .value("user", "default")?
            .filter(|user| {
                !user.is_empty()
                    && !user.starts_with('-')
                    && !user.chars().any(|ch| ch.is_control() || ch.is_whitespace())
            })
            .ok_or_else(|| {
                DomainError::new(ErrorKind::ValidationFailed {
                    field: "user.default".into(),
                    code: ValidationCode::InvalidValue,
                })
            })?;
        Ok(Self {
            distro: distro.clone(),
            user,
            fingerprint: Sha256::digest(document.with_changes(&[])?).into(),
        })
    }
    pub fn user(&self) -> &str {
        &self.user
    }
    pub fn matches_source(&self, distro: &WslDistro, user: &str, bytes: &[u8]) -> bool {
        self.distro.name.eq_ignore_ascii_case(&distro.name)
            && self.distro.registry_id == distro.registry_id
            && self.distro.base_path == distro.base_path
            && self.distro.version == distro.version
            && self.user == user
            && self.fingerprint == <[u8; 32]>::from(Sha256::digest(bytes))
    }
}
impl ConfigSourceApproval {
    pub fn new(snapshot: &ConfigSnapshot) -> DomainResult<Self> {
        let ConfigDocument::WslcSettings(document) = snapshot.document() else {
            return Err(DomainError::new(ErrorKind::UnsupportedCapability));
        };
        document.validate_values()?;
        Ok(Self {
            fingerprint: snapshot
                .fingerprint()
                .ok_or_else(|| DomainError::new(ErrorKind::ConfirmationRequired))?,
        })
    }
    pub fn matches_source(&self, bytes: &[u8]) -> bool {
        self.fingerprint == <[u8; 32]>::from(Sha256::digest(bytes))
    }
}
