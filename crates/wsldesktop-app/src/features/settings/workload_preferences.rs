use super::{LocaleChanged, WorkloadAutostartChange, settings_col};
use crate::{coordinator::AppStores, io::run_in, services::AppServices};
use gpui_kit::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled,
    Subscription, Task, Window,
    assets::IconName,
    component::{
        ActiveTheme, Disableable, Sizable, WindowExt,
        button::{Button, ButtonVariants},
        checkbox::Checkbox,
        h_flex,
        input::{Input, InputEvent, InputState},
    },
    div,
    prelude::FluentBuilder,
};
use std::collections::BTreeMap;
use wsldesktop_core::{
    error::{DomainResult, ErrorKind},
    settings::WslcContainerRef,
    telemetry::AppAutostartStatus,
};
use wsldesktop_ui::{
    primitives::{cancel_dialog_button, danger_text, error_text, heading_sm, muted_sm},
    tr,
};

pub(crate) struct WorkloadPreferences {
    stores: AppStores,
    delay: Entity<InputState>,
    container: Entity<InputState>,
    last_delay: u64,
    default_session: Option<DomainResult<String>>,
    delay_invalid: bool,
    container_invalid: bool,
    _lookup: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl WorkloadPreferences {
    pub(crate) fn new(stores: AppStores, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let last_delay = stores
            .settings()
            .read(cx)
            .preferences()
            .autostart_delay_secs;
        let delay = cx.new(|cx| InputState::new(window, cx).default_value(last_delay.to_string()));
        let container = cx.new(|cx| InputState::new(window, cx));
        let subscriptions = vec![
            cx.observe(stores.wsl(), |_, _, cx| cx.notify()),
            cx.observe_in(stores.settings(), window, |this, _, window, cx| {
                let seconds = this
                    .stores
                    .settings()
                    .read(cx)
                    .preferences()
                    .autostart_delay_secs;
                if seconds != this.last_delay {
                    this.last_delay = seconds;
                    this.delay
                        .update(cx, |i, cx| i.set_value(seconds.to_string(), window, cx));
                    this.delay_invalid = false;
                }
                cx.notify();
            }),
            cx.subscribe(stores.settings(), |_, _, _: &LocaleChanged, cx| cx.notify()),
            cx.subscribe_in(&delay, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change | InputEvent::PressEnter { .. }) {
                    this.save_delay(window, cx);
                }
            }),
            cx.subscribe_in(
                &container,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.add_container(window, cx);
                    }
                },
            ),
        ];
        let gateway = cx.global::<AppServices>().wslc().clone();
        let lookup = run_in(
            window,
            cx,
            move || gateway.default_session_name(),
            |this, result, _, cx| {
                this.default_session = Some(result);
                cx.notify();
            },
        );
        Self {
            stores,
            delay,
            container,
            last_delay,
            default_session: None,
            delay_invalid: false,
            container_invalid: false,
            _lookup: lookup,
            _subscriptions: subscriptions,
        }
    }

    fn change(&self, change: WorkloadAutostartChange, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.stores.settings().clone();
        let Err(error) = settings.update(cx, |s, cx| {
            s.request_workload_autostart(change.clone(), false, cx)
        }) else {
            return;
        };
        if error.kind() != &ErrorKind::ConfirmationRequired {
            crate::features::tasks::notify_error(error, None, window, cx);
            return;
        }
        window.open_dialog(cx, move |dialog, _, _| {
            let (click_settings, enter_settings) = (settings.clone(), settings.clone());
            let (click_change, enter_change) = (change.clone(), change.clone());
            let enable = Button::new("workload-link-enable")
                .primary()
                .label(tr!("desktop.link_app_enable"))
                .on_click(move |_, window, cx| {
                    if click_settings
                        .update(cx, |s, cx| {
                            s.request_workload_autostart(click_change.clone(), true, cx)
                        })
                        .is_ok()
                    {
                        window.close_dialog(cx);
                    }
                });
            dialog
                .title(tr!("desktop.link_app_title"))
                .child(div().text_sm().child(tr!("desktop.link_app_body")))
                .footer(
                    h_flex()
                        .gap_2()
                        .child(cancel_dialog_button("workload-link-cancel"))
                        .child(enable),
                )
                .on_ok(move |_, _, cx| {
                    enter_settings
                        .update(cx, |s, cx| {
                            s.request_workload_autostart(enter_change.clone(), true, cx)
                        })
                        .is_ok()
                })
        });
    }

    fn save_delay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Ok(seconds) = self.delay.read(cx).value().trim().parse::<u64>() {
            self.delay_invalid = false;
            self.change(WorkloadAutostartChange::DelaySecs(seconds), window, cx);
        } else {
            self.delay_invalid = true;
        }
        cx.notify();
    }

    fn add_container(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.stores.settings().read(cx).is_autostart_pending() {
            return;
        }
        let Some(Ok(session)) = &self.default_session else {
            return;
        };
        let id = self.container.read(cx).value().trim().to_owned();
        self.container_invalid = id.is_empty();
        if !self.container_invalid {
            self.change(
                WorkloadAutostartChange::WslcContainer(WslcContainerRef::new(session, id), true),
                window,
                cx,
            );
        }
        cx.notify();
    }
}

impl Render for WorkloadPreferences {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.stores.settings().read(cx);
        let preferences = store.preferences();
        let pending = store.is_autostart_pending();
        let mut names: BTreeMap<_, _> = self
            .stores
            .wsl()
            .read(cx)
            .snapshot()
            .distros
            .iter()
            .filter(|d| !d.is_managed && !d.is_orphaned)
            .map(|d| (d.name.to_lowercase(), d.name.clone()))
            .collect();
        for name in &preferences.autostart_wsl_distros {
            names
                .entry(name.to_lowercase())
                .or_insert_with(|| name.clone());
        }
        let wsl_store = self.stores.wsl().read(cx);
        let (refreshing, wsl_error, empty) = (
            wsl_store.is_refreshing(),
            wsl_store.error(),
            names.is_empty(),
        );
        let refresh = Button::new("settings-workload-refresh")
            .small()
            .outline()
            .icon(IconName::RefreshCw)
            .label(tr!("desktop.refresh_distros"))
            .disabled(refreshing)
            .on_click(cx.listener(|this, _, _, cx| {
                this.stores.wsl().update(cx, |s, cx| s.request_refresh(cx));
            }));
        let add_btn = Button::new("settings-workload-container-add")
            .outline()
            .icon(IconName::Plus)
            .label(tr!("desktop.add_container"))
            .disabled(pending || !matches!(self.default_session, Some(Ok(_))))
            .on_click(cx.listener(|this, _, window, cx| this.add_container(window, cx)));
        let distro_checks = names.into_values().map(|name| {
            let checked = preferences
                .autostart_wsl_distros
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(&name));
            Checkbox::new(SharedString::from(format!(
                "settings-workload-distro-{name}"
            )))
            .label(name.clone())
            .checked(checked)
            .disabled(pending)
            .on_click(cx.listener(move |this, enabled, window, cx| {
                this.change(
                    WorkloadAutostartChange::WslDistro(name.clone(), *enabled),
                    window,
                    cx,
                );
            }))
        });
        let container_checks =
            preferences
                .autostart_wslc_containers
                .iter()
                .cloned()
                .map(|container| {
                    let label = format!("{}/{}", container.session, container.id);
                    Checkbox::new(SharedString::from(format!(
                        "settings-workload-container-{label}"
                    )))
                    .label(label)
                    .checked(true)
                    .disabled(pending)
                    .on_click(cx.listener(
                        move |this, enabled, window, cx| {
                            this.change(
                                WorkloadAutostartChange::WslcContainer(container.clone(), *enabled),
                                window,
                                cx,
                            );
                        },
                    ))
                });
        settings_col()
            .pt_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .gap_2()
                    .justify_between()
                    .child(heading_sm(tr!("desktop.workloads"), cx))
                    .child(refresh),
            )
            .child(muted_sm(tr!("desktop.workloads_help"), cx))
            .when_some(store.autostart_error(), |view, error| {
                view.child(error_text(error, cx))
            })
            .when(store.autostart() == AppAutostartStatus::Disabled, |view| {
                view.child(muted_sm(tr!("desktop.startup_disabled"), cx))
                    .child(
                        h_flex().child(
                            Button::new("settings-workload-windows-startup")
                                .label(tr!("desktop.windows_startup"))
                                .on_click(|_, _, cx| cx.open_url("ms-settings:startupapps")),
                        ),
                    )
            })
            .child(
                h_flex()
                    .gap_2()
                    .child(div().text_sm().child(tr!("desktop.workload_delay")))
                    .child(
                        div().w_24().child(
                            Input::new(&self.delay)
                                .id("settings-workload-delay")
                                .aria_label(tr!("desktop.workload_delay")),
                        ),
                    ),
            )
            .when(self.delay_invalid, |view| {
                view.child(danger_text(tr!("desktop.delay_invalid"), cx))
            })
            .when(empty, |view| {
                view.child(muted_sm(tr!("desktop.no_workload_distros"), cx))
            })
            .when_some(wsl_error, |view, error| view.child(error_text(error, cx)))
            .children(distro_checks)
            .child(
                Checkbox::new("settings-workload-session")
                    .label(tr!("desktop.workload_session"))
                    .checked(preferences.autostart_wslc_default_session)
                    .disabled(pending)
                    .on_click(cx.listener(|this, enabled, window, cx| {
                        this.change(
                            WorkloadAutostartChange::WslcDefaultSession(*enabled),
                            window,
                            cx,
                        )
                    })),
            )
            .child(muted_sm(tr!("desktop.workload_containers"), cx))
            .when_some(self.default_session.as_ref(), |view, result| match result {
                Ok(session) => view.child(div().text_sm().child(session.clone())),
                Err(error) => view.child(error_text(error, cx)),
            })
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.container)
                                .id("settings-workload-container")
                                .aria_label(tr!("desktop.container_id")),
                        ),
                    )
                    .child(add_btn),
            )
            .when(self.container_invalid, |view| {
                view.child(danger_text(tr!("desktop.container_required"), cx))
            })
            .children(container_checks)
    }
}
