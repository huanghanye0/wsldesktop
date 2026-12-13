use super::ConfigTarget;
use crate::coordinator::AppCoordinator;
use gpui_kit::Context;
use std::path::PathBuf;
use wsldesktop_core::{
    configuration::HostConfigKind,
    migration::WslVersion,
    ports::{
        DistroState, WslDistro, WslEnvironment, WslSnapshot, WslcEnvironment, WslcSession,
        WslcSnapshot,
    },
};

pub(super) fn is_active_accessible(s: &WslcSession) -> bool {
    s.is_active && s.is_accessible
}

pub(super) fn is_same_session_instance(s: &WslcSession, expected: &WslcSession) -> bool {
    s.id == expected.id
        && s.runtime_id == expected.runtime_id
        && s.creator_pid == expected.creator_pid
        && is_active_accessible(s)
}

#[derive(Clone)]
pub(crate) enum ConfigRestartScope {
    Wsl,
    Distro {
        name: String,
        registry_id: Option<String>,
        base_path: Option<PathBuf>,
        version: WslVersion,
    },
    WslcSession(Box<WslcSession>),
    WslcUnknown,
}

impl ConfigRestartScope {
    pub(crate) fn distro(distro: &WslDistro) -> Self {
        Self::Distro {
            name: distro.name.clone(),
            registry_id: distro.registry_id.clone(),
            base_path: distro.base_path.clone(),
            version: distro.version,
        }
    }
    pub(crate) fn key(&self) -> String {
        match self {
            Self::Wsl => "wsl".into(),
            Self::Distro { name, .. } => format!("distro:{}", name.to_ascii_lowercase()),
            Self::WslcSession(s) => format!("wslc:{}", s.id),
            Self::WslcUnknown => "wslc-unknown".into(),
        }
    }
    fn matches_distro(&self, d: &WslDistro) -> bool {
        matches!(
            self,
            Self::Distro { name, registry_id, base_path, version }
                if name.eq_ignore_ascii_case(&d.name)
                    && registry_id == &d.registry_id
                    && base_path == &d.base_path
                    && version == &d.version
        )
    }
    pub(crate) fn matches_target(&self, target: &ConfigTarget) -> bool {
        match (self, target) {
            (Self::Wsl, ConfigTarget::Host(HostConfigKind::WslConfig)) => true,
            (Self::Distro { .. }, ConfigTarget::Distro(r)) => self.matches_distro(r.distro()),
            (
                Self::WslcSession(_) | Self::WslcUnknown,
                ConfigTarget::Host(HostConfigKind::WslcSettings),
            ) => true,
            _ => false,
        }
    }
    pub(crate) fn is_running(&self, snapshot: &WslSnapshot) -> bool {
        snapshot.distros.iter().any(|d| {
            d.state == DistroState::Running
                && match self {
                    Self::Wsl => d.version == WslVersion::Wsl2,
                    Self::Distro { .. } => self.matches_distro(d),
                    Self::WslcSession(_) | Self::WslcUnknown => false,
                }
        })
    }
    pub(crate) fn running_distro(&self, snapshot: &WslSnapshot) -> Option<WslDistro> {
        snapshot
            .distros
            .iter()
            .find(|d| d.state == DistroState::Running && self.matches_distro(d))
            .cloned()
    }
    pub(crate) fn is_wslc(&self) -> bool {
        matches!(self, Self::WslcSession(_) | Self::WslcUnknown)
    }
    pub(crate) fn running_session(&self, snapshot: &WslcSnapshot) -> Option<WslcSession> {
        let Self::WslcSession(expected) = self else {
            return None;
        };
        snapshot
            .sessions
            .iter()
            .find(|s| is_same_session_instance(s, expected))
            .cloned()
    }
}

impl AppCoordinator {
    pub(crate) fn reconcile_wsl_config_restarts(&mut self, cx: &mut Context<Self>) {
        let store = self.stores().wsl().read(cx);
        if store.error().is_some() || store.snapshot().environment != WslEnvironment::Ready {
            return;
        }
        let snapshot = store.snapshot().clone();
        self.stores().settings().update(cx, |store, cx| {
            store.retain_config_restarts(|s| s.is_wslc() || s.is_running(&snapshot), cx)
        });
    }
    pub(crate) fn reconcile_wslc_config_restarts(&mut self, cx: &mut Context<Self>) {
        let store = self.stores().wslc().read(cx);
        if store.error().is_some()
            || !matches!(
                store.snapshot().environment,
                WslcEnvironment::Ready | WslcEnvironment::Standby
            )
        {
            return;
        }
        let snapshot = store.snapshot().clone();
        self.stores().settings().update(cx, |store, cx| {
            let unknown = store
                .config_restarts()
                .any(|s| matches!(s, ConfigRestartScope::WslcUnknown));
            store.retain_config_restarts(
                |s| !s.is_wslc() || s.running_session(&snapshot).is_some(),
                cx,
            );
            if unknown {
                for s in snapshot.sessions.iter().filter(|s| is_active_accessible(s)) {
                    store.require_config_restart(
                        ConfigRestartScope::WslcSession(Box::new(s.clone())),
                        cx,
                    );
                }
            }
        });
    }
}
