use super::{ConfigRestartScope, ConfigSaved, ConfigTarget, restart::is_active_accessible};
use crate::coordinator::AppCoordinator;
use gpui_kit::Context;
use wsldesktop_core::{
    configuration::{ConfigDocument, HostConfigKind},
    ports::{DistroState, WslcEnvironment},
};

impl AppCoordinator {
    pub(crate) fn configuration_saved(&mut self, event: &ConfigSaved, cx: &mut Context<Self>) {
        if let Some(runtime) = event.wslc_runtime() {
            self.stores().wslc().update(cx, |store, cx| {
                store.apply_configuration_snapshot(runtime.clone(), cx)
            });
            self.stores().settings().update(cx, |store, cx| {
                store.retain_config_restarts(|scope| !scope.is_wslc(), cx);
                match runtime {
                    Ok(snapshot)
                        if matches!(
                            snapshot.environment,
                            WslcEnvironment::Ready | WslcEnvironment::Standby
                        ) && snapshot.diagnostic.is_none() =>
                    {
                        for session in snapshot.sessions.iter().filter(|s| is_active_accessible(s))
                        {
                            store.require_config_restart(
                                ConfigRestartScope::WslcSession(Box::new(session.clone())),
                                cx,
                            );
                        }
                    }
                    _ => store.require_config_restart(ConfigRestartScope::WslcUnknown, cx),
                }
            });
        }
        if event.changes().is_restart_required() {
            let scope = match event.target() {
                ConfigTarget::Host(HostConfigKind::WslConfig) => ConfigRestartScope::Wsl
                    .is_running(self.stores().wsl().read(cx).snapshot())
                    .then_some(ConfigRestartScope::Wsl),
                ConfigTarget::Distro(request) if request.distro().state == DistroState::Running => {
                    Some(ConfigRestartScope::distro(request.distro()))
                }
                _ => None,
            };
            if let Some(scope) = scope {
                self.stores()
                    .settings()
                    .update(cx, |store, cx| store.require_config_restart(scope, cx));
            }
        }
        if event.changes().is_install_location_changed()
            && let ConfigDocument::WslConfig(document) = event.snapshot().document()
        {
            let location = document.install_location().ok().flatten();
            self.stores().settings().update(cx, |store, cx| {
                store.update_preferences(|prefs| prefs.default_install_location = location, cx);
            });
        }
        if matches!(
            event.target(),
            ConfigTarget::Host(HostConfigKind::WslcSettings)
        ) && event.changes().is_credential_store_changed()
        {
            self.stores()
                .wslc()
                .update(cx, |store, cx| store.refresh_registry_source(cx));
        }
        if matches!(event.target(), ConfigTarget::Distro(_)) {
            self.stores()
                .wsl()
                .update(cx, |store, cx| store.request_refresh(cx));
        }
    }
}
