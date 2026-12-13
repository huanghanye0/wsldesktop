use super::{
    LocaleChanged, aria_label_text, settings_col, workload_preferences::WorkloadPreferences,
};
use crate::coordinator::AppStores;
use gpui_kit::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, Role, SharedString, Styled,
    Subscription, Window,
    assets::IconName,
    component::{
        ActiveTheme, Disableable, Sizable,
        button::Button,
        checkbox::Checkbox,
        h_flex,
        select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState},
    },
    div,
    prelude::FluentBuilder,
};
use wsldesktop_core::{settings::CloseAction, telemetry::AppAutostartStatus};
use wsldesktop_ui::{
    primitives::{error_text, heading_sm},
    tr,
};

#[derive(Clone)]
pub(crate) struct CloseChoice(CloseAction);

impl SelectItem for CloseChoice {
    type Value = CloseAction;
    fn title(&self) -> SharedString {
        tr!(match self.0 {
            CloseAction::Ask => "desktop.close_ask",
            CloseAction::MinimizeToTray => "desktop.hide",
            CloseAction::Quit => "desktop.quit",
        })
        .into()
    }
    fn value(&self) -> &Self::Value {
        &self.0
    }
}

pub(crate) struct DesktopPreferences {
    stores: AppStores,
    close_action: Entity<SelectState<SearchableVec<CloseChoice>>>,
    workloads: Entity<WorkloadPreferences>,
    _subscriptions: Vec<Subscription>,
}

impl DesktopPreferences {
    pub(crate) fn new(stores: AppStores, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let close_action = cx.new(|cx| SelectState::new(close_choices(), None, window, cx));
        let workloads = cx.new(|cx| WorkloadPreferences::new(stores.clone(), window, cx));
        let selected = stores.settings().read(cx).preferences().close_action;
        close_action.update(cx, |s, cx| s.set_selected_value(&selected, window, cx));
        let subscriptions = vec![
            cx.subscribe(
                &close_action,
                |this, _, event: &SelectEvent<SearchableVec<CloseChoice>>, cx| {
                    if let SelectEvent::Confirm(Some(action)) = event {
                        this.stores.settings().update(cx, |s, cx| {
                            s.update_preferences(|p| p.close_action = *action, cx)
                        });
                    }
                },
            ),
            cx.observe_in(stores.settings(), window, |this, _, window, cx| {
                this.sync_close_action(false, window, cx);
            }),
            cx.subscribe_in(
                stores.settings(),
                window,
                |this, _, _: &LocaleChanged, window, cx| {
                    this.sync_close_action(true, window, cx);
                },
            ),
        ];
        stores
            .settings()
            .update(cx, |s, cx| s.request_autostart(None, cx));
        Self {
            stores,
            close_action,
            workloads,
            _subscriptions: subscriptions,
        }
    }

    fn sync_close_action(&self, refresh_items: bool, window: &mut Window, cx: &mut Context<Self>) {
        let action = self.stores.settings().read(cx).preferences().close_action;
        self.close_action.update(cx, |state, cx| {
            if refresh_items {
                state.set_items(close_choices(), window, cx);
            }
            state.set_selected_value(&action, window, cx);
        });
        cx.notify();
    }
}

impl Render for DesktopPreferences {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.stores.settings().read(cx);
        let (status, pending, preferences) = (
            store.autostart(),
            store.is_autostart_pending(),
            store.preferences(),
        );
        let status_text = tr!(if pending {
            "desktop.startup_pending"
        } else {
            match status {
                AppAutostartStatus::NotRegistered => "desktop.startup_off",
                AppAutostartStatus::Enabled => "desktop.startup_on",
                AppAutostartStatus::Disabled => "desktop.startup_disabled",
                AppAutostartStatus::Unknown => "desktop.startup_unknown",
            }
        });
        let status_el = aria_label_text("settings-autostart-status", Role::Status, status_text)
            .text_sm()
            .text_color(cx.theme().muted_foreground);
        let refresh = Button::new("settings-autostart-refresh")
            .small()
            .outline()
            .icon(IconName::RefreshCw)
            .label(tr!("desktop.tray_refresh"))
            .disabled(pending)
            .on_click(cx.listener(|this, _, _, cx| {
                this.stores
                    .settings()
                    .update(cx, |s, cx| s.request_autostart(None, cx))
            }));
        settings_col()
            .child(heading_sm(tr!("desktop.window_startup"), cx))
            .child(div().text_sm().child(tr!("desktop.close_action")))
            .child(
                Select::new(&self.close_action)
                    .id("desktop-close-action")
                    .placeholder(tr!("desktop.close_action"))
                    .accessibility_label(tr!("desktop.close_action")),
            )
            .child(
                Checkbox::new("settings-app-autostart")
                    .label(tr!("desktop.app_autostart"))
                    .checked(matches!(
                        status,
                        AppAutostartStatus::Enabled | AppAutostartStatus::Disabled
                    ))
                    .disabled(pending || status == AppAutostartStatus::Unknown)
                    .on_click(cx.listener(|this, enabled, _, cx| {
                        this.stores
                            .settings()
                            .update(cx, |s, cx| s.request_autostart(Some(*enabled), cx))
                    })),
            )
            .child(h_flex().gap_2().child(status_el).child(refresh))
            .when(status == AppAutostartStatus::Disabled, |view| {
                view.child(
                    h_flex().child(
                        Button::new("settings-windows-startup")
                            .label(tr!("desktop.windows_startup"))
                            .on_click(|_, _, cx| cx.open_url("ms-settings:startupapps")),
                    ),
                )
            })
            .when_some(store.autostart_other_executable(), |view, executable| {
                let msg = tr!("settings.autostart_other", path = executable.display());
                view.child(aria_label_text("settings-autostart-other", Role::Label, msg).text_sm())
                    .child(
                        h_flex().child(
                            Button::new("settings-autostart-use-current")
                                .outline()
                                .label(tr!("settings.autostart_use_current"))
                                .disabled(pending)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.stores
                                        .settings()
                                        .update(cx, |s, cx| s.request_autostart(Some(true), cx));
                                })),
                        ),
                    )
            })
            .when_some(store.autostart_error(), |view, error| {
                view.child(error_text(error, cx))
            })
            .child(
                Checkbox::new("settings-start-minimized")
                    .label(tr!("desktop.start_minimized"))
                    .checked(preferences.autostart_start_minimized)
                    .on_click(cx.listener(|this, v, _, cx| {
                        this.stores.settings().update(cx, |s, cx| {
                            s.update_preferences(|p| p.autostart_start_minimized = *v, cx)
                        })
                    })),
            )
            .child(
                Checkbox::new("settings-keepalive-prompt")
                    .label(tr!("desktop.remind_keepalive"))
                    .checked(!preferences.suppress_keepalive_exit_prompt)
                    .on_click(cx.listener(|this, v: &bool, _, cx| {
                        this.stores.settings().update(cx, |s, cx| {
                            s.update_preferences(|p| p.suppress_keepalive_exit_prompt = !*v, cx)
                        })
                    })),
            )
            .child(self.workloads.clone())
    }
}

fn close_choices() -> SearchableVec<CloseChoice> {
    SearchableVec::new(vec![
        CloseChoice(CloseAction::Ask),
        CloseChoice(CloseAction::MinimizeToTray),
        CloseChoice(CloseAction::Quit),
    ])
}
