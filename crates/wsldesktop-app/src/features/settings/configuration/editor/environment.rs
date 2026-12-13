use super::{ConfigEditor, ConfigTarget};
use crate::features::settings::test_col;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, IntoElement, ParentElement, Styled, Window,
    component::{
        Disableable,
        button::{Button, ButtonVariants},
        h_flex,
    },
    prelude::*,
};
use wsldesktop_core::{
    configuration::{HostConfigKind, parse_ini_bool},
    ports::{WslEnvironment, WslcEnvironment},
};
use wsldesktop_ui::{
    primitives::{heading_sm, muted_xs},
    tr,
};

fn guidance_panel(
    id: &'static str,
    title: String,
    body: String,
    actions: impl IntoElement,
    cx: &App,
) -> AnyElement {
    test_col(id)
        .gap_1()
        .child(heading_sm(title, cx))
        .child(muted_xs(body, cx))
        .child(actions)
        .into_any_element()
}

impl ConfigEditor {
    pub(super) fn render_environment_guidance(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if matches!(self.target, ConfigTarget::Host(HostConfigKind::WslConfig)) {
            let store = self.stores.wsl().read(cx);
            if store.snapshot().environment == WslEnvironment::NotInstalled
                || store.snapshot().environment != WslEnvironment::ServiceUnavailable
                    && store.error().is_none()
            {
                return None;
            }
            let enabled = self
                .model
                .as_ref()
                .and_then(|model| model.ini_value("wsl2", "safeMode").ok().flatten())
                .is_some_and(|value| parse_ini_bool(&value) == Some(true));
            return Some(guidance_panel(
                "config-wsl-environment",
                tr!("wslc.service"),
                tr!("config.safe_mode_body"),
                Button::new("config-safe-mode")
                    .outline()
                    .label(tr!("config.use_safe_mode"))
                    .disabled(self.readonly() || !self.safe_mode_supported(cx) || enabled)
                    .on_click(
                        cx.listener(|this, _, window, cx| this.prepare_safe_mode(window, cx)),
                    ),
                cx,
            ));
        }
        if !matches!(
            self.target,
            ConfigTarget::Host(HostConfigKind::WslcSettings)
        ) {
            return None;
        }
        let store = self.stores.wslc().read(cx);
        let (title, body, command) = match store.snapshot().environment {
            WslcEnvironment::NotInstalled => (
                "wslc.missing",
                "config.wslc_requirement",
                Some(("config.copy_install", "wsl --install --no-distribution")),
            ),
            WslcEnvironment::UnsupportedVersion => (
                "wslc.unsupported",
                "config.wslc_requirement",
                Some(("config.copy_update", "wsl --update")),
            ),
            WslcEnvironment::ServiceUnavailable => {
                ("wslc.service", "config.service_configuration", None)
            }
            WslcEnvironment::DisabledByPolicy => ("wslc.policy", "wslc.policy_body", None),
            WslcEnvironment::PermissionDenied => ("wslc.permission", "wslc.permission_body", None),
            _ if store.error().is_some() => (
                "config.runtime_probe_failed",
                "config.service_configuration",
                None,
            ),
            _ => return None,
        };
        let state = self.stores.wslc().clone();
        Some(guidance_panel(
            "config-wslc-environment",
            tr!(title),
            tr!(body),
            h_flex()
                .gap_2()
                .when_some(command, |view, (label, command)| {
                    view.child(
                        Button::new("config-wslc-copy-command")
                            .outline()
                            .label(tr!(label))
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(command.into()))
                            }),
                    )
                })
                .child(
                    Button::new("config-wslc-probe")
                        .ghost()
                        .label(tr!("common.refresh"))
                        .on_click(move |_, _, cx| {
                            state.update(cx, |store, cx| store.request_refresh(cx))
                        }),
                ),
            cx,
        ))
    }

    fn safe_mode_supported(&self, cx: &Context<Self>) -> bool {
        let version = self.stores.wsl().read(cx).snapshot().version.as_deref();
        self.windows_build.is_some_and(|build| build >= 22000)
            && (version.is_none() || super::version_at_least(version, [0, 66, 2]))
    }

    fn prepare_safe_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.readonly() || !self.safe_mode_supported(cx) || self.model.is_none() {
            return;
        }
        self.advanced = true;
        self.form = true;
        self.update_model(window, cx, |model| {
            model.set_ini("wsl2", "safeMode", Some("true")).err()
        });
        self.scroll.scroll_to_top_of_item(1);
    }
}
