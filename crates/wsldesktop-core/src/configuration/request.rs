use super::{ConfigFormat, DefaultUserApproval};
use crate::ports::WslDistro;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum HostConfigKind {
    WslConfig,
    WslcSettings,
}
impl HostConfigKind {
    pub fn format(self) -> ConfigFormat {
        match self {
            Self::WslConfig => ConfigFormat::WslConfig,
            Self::WslcSettings => ConfigFormat::WslcSettings,
        }
    }
    pub fn backup_scope(self) -> &'static str {
        match self {
            Self::WslConfig => "wslconfig",
            Self::WslcSettings => "wslc-settings",
        }
    }
}

#[derive(Clone, Debug)]
pub struct HostConfigRequest {
    kind: HostConfigKind,
    backups: PathBuf,
}
impl HostConfigRequest {
    pub fn new(kind: HostConfigKind, backups_root: impl AsRef<Path>) -> Self {
        Self {
            kind,
            backups: backups_root.as_ref().join(kind.backup_scope()),
        }
    }
    pub fn kind(&self) -> HostConfigKind {
        self.kind
    }
    pub fn backups_directory(&self) -> &Path {
        &self.backups
    }
}

#[derive(Clone, Debug)]
pub struct GuestConfigRequest {
    distro: WslDistro,
    allow_wakeup: bool,
    backups: PathBuf,
    default_user_approval: Option<DefaultUserApproval>,
}
impl GuestConfigRequest {
    pub fn new(distro: WslDistro, backups_root: impl AsRef<Path>) -> Self {
        let scope = format!(
            "distro-{:x}",
            Sha256::digest(distro.name.to_ascii_lowercase().as_bytes())
        );
        Self {
            distro,
            allow_wakeup: false,
            backups: backups_root.as_ref().join(scope),
            default_user_approval: None,
        }
    }
    pub fn with_wakeup(mut self) -> Self {
        self.allow_wakeup = true;
        self
    }
    pub fn with_default_user_approval(mut self, approval: DefaultUserApproval) -> Self {
        self.default_user_approval = Some(approval);
        self
    }
    pub fn is_default_user_approved(&self, user: &str, bytes: &[u8]) -> bool {
        self.default_user_approval
            .as_ref()
            .is_some_and(|approval| approval.matches_source(&self.distro, user, bytes))
    }
    pub fn distro(&self) -> &WslDistro {
        &self.distro
    }
    pub fn is_wakeup_allowed(&self) -> bool {
        self.allow_wakeup
    }
    pub fn backups_directory(&self) -> &Path {
        &self.backups
    }
}
