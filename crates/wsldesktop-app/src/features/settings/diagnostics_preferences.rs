use super::test_col;
use crate::{
    coordinator::{AppRuntime, AppStores},
    services::AppServices,
};
use gpui_kit::{
    App, IntoElement, ParentElement, RenderOnce, Styled, Window,
    assets::IconName,
    base::TestSupportExt,
    component::{Disableable, Sizable, button::Button, h_flex, switch::Switch},
    prelude::*,
};
use wsldesktop_core::diagnostic::LogLevel;
use wsldesktop_ui::{
    primitives::{error_text, heading_sm},
    tr,
};

#[derive(IntoElement)]
pub(crate) struct DiagnosticsPreferences {
    stores: AppStores,
}

impl DiagnosticsPreferences {
    pub(crate) fn new(stores: AppStores) -> Self {
        Self { stores }
    }
}

impl RenderOnce for DiagnosticsPreferences {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let store = self.stores.settings().read(cx);
        let error = store
            .log_level_error()
            .cloned()
            .or_else(|| cx.global::<AppServices>().host().log_error());
        let debug = self.stores.settings().clone();
        let background = debug.clone();
        test_col("settings-diagnostics")
            .w_full()
            .min_w_0()
            .gap_2()
            .child(heading_sm(tr!("diagnostics.preferences"), cx))
            .child(
                Switch::new("settings-debug-logging")
                    .label(tr!("diagnostics.debug_logging"))
                    .checked(store.log_level() == LogLevel::Debug)
                    .disabled(store.is_log_level_pending())
                    .on_click(move |value, _, cx| {
                        let level = if *value {
                            LogLevel::Debug
                        } else {
                            LogLevel::Info
                        };
                        debug.update(cx, |store, cx| store.request_log_level(level, cx));
                    }),
            )
            .child(
                Switch::new("settings-background-probes")
                    .label(tr!("diagnostics.background_probes"))
                    .checked(store.is_background_probe_logging_enabled())
                    .on_click(move |value, _, cx| {
                        background.update(cx, |store, cx| {
                            store.set_include_background_probes(*value, cx)
                        })
                    }),
            )
            .child(
                h_flex().child(
                    Button::new("settings-export-diagnostics")
                        .outline()
                        .small()
                        .icon(IconName::FileArchive)
                        .label(tr!("diagnostics.export_title"))
                        .on_click(|_, window, cx| {
                            let coordinator = cx.global::<AppRuntime>().coordinator().clone();
                            super::diagnostic_export::open_export_dialog(
                                coordinator,
                                Vec::new(),
                                window,
                                cx,
                            );
                        }),
                ),
            )
            .when_some(error, |view, error| {
                view.child(
                    error_text(&error, cx)
                        .id("settings-log-error")
                        .test_support(),
                )
            })
    }
}
