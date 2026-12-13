use super::restart::is_same_session_instance;
use crate::{
    coordinator::{AppCoordinator, AppStores},
    features::{settings::test_col, wslc::commands::WslcCommand},
    io::{catch_domain, run_in},
    services::AppServices,
};
use gpui_kit::{
    App, Context, Entity, IntoElement, Render, Styled, Subscription, Task, Window,
    component::{
        Disableable, WindowExt,
        button::{Button, ButtonVariants},
        input::{Editor, EditorState},
    },
    div,
    prelude::*,
    rems,
};
use std::sync::Arc;
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    ports::{WslcEnvironment, WslcGateway, WslcSession, WslcSnapshot},
    resource_lock::WslcResourceKind,
};
use wsldesktop_ui::{
    primitives::{
        StatusTone, cancel_dialog_button, dialog_actions, error_text, render_status_banner,
    },
    tr,
};

pub(super) fn open_session_restart(
    coordinator: Entity<AppCoordinator>,
    expected: WslcSession,
    window: &mut Window,
    cx: &mut App,
) {
    let name = expected.id.clone();
    let view = cx.new(|cx| SessionRestartDialog::new(coordinator, expected, window, cx));
    window.open_alert_dialog(cx, move |dialog, window, _| {
        let submit = view.downgrade();
        dialog
            .title(tr!("config.session_stop_title", name = name.clone()))
            .w(window.rem_size() * 32.)
            .child(view.clone())
            .footer(div())
            .on_ok(move |_, window, cx| {
                submit
                    .update(cx, |this, cx| this.submit(window, cx))
                    .unwrap_or(false)
            })
    });
}

fn fetch_running_containers(
    gateway: &Arc<dyn WslcGateway>,
    expected: &WslcSession,
) -> (DomainResult<WslcSnapshot>, DomainResult<Vec<String>>) {
    let runtime = catch_domain(|| gateway.discover());
    let names = catch_domain(|| {
        let snapshot = runtime.as_ref().map_err(Clone::clone)?;
        if snapshot.environment != WslcEnvironment::Ready || snapshot.diagnostic.is_some() {
            return Err(snapshot
                .diagnostic
                .clone()
                .unwrap_or_else(|| DomainError::new(ErrorKind::UnsupportedCapability)));
        }
        if !snapshot
            .sessions
            .iter()
            .any(|s| is_same_session_instance(s, expected))
        {
            return Err(DomainError::new(ErrorKind::UnsupportedCapability));
        }
        gateway
            .list_resource_kind(&expected.id, WslcResourceKind::Container)
            .map(|resources| {
                resources
                    .into_iter()
                    .filter(|r| r.is_running())
                    .map(|r| r.name)
                    .collect()
            })
    });
    (runtime, names)
}

struct SessionRestartDialog {
    coordinator: Entity<AppCoordinator>,
    stores: AppStores,
    expected: WslcSession,
    names: Entity<EditorState>,
    loaded: bool,
    error: Option<DomainError>,
    _task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl SessionRestartDialog {
    fn new(
        coordinator: Entity<AppCoordinator>,
        expected: WslcSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let names = cx.new(|cx| EditorState::new(window, cx).language("plaintext"));
        let stores = coordinator.read(cx).stores().clone();
        let subscriptions = vec![
            cx.observe(stores.wslc(), |_, _, cx| cx.notify()),
            cx.observe(stores.tasks(), |_, _, cx| cx.notify()),
            cx.observe(stores.settings(), |_, _, cx| cx.notify()),
        ];
        let gateway = cx.global::<AppServices>().wslc().clone();
        let target = expected.clone();
        let task = Some(run_in(
            window,
            cx,
            move || fetch_running_containers(&gateway, &target),
            |this, (runtime, names), window, cx| {
                this.coordinator
                    .update(cx, |c, cx| c.update_configuration_runtime(runtime, cx));
                match names {
                    Ok(names) => {
                        let text = if names.is_empty() {
                            tr!("wslc.no_running")
                        } else {
                            names.join("\n")
                        };
                        this.names
                            .update(cx, |state, cx| state.set_value(text, window, cx));
                        this.loaded = true;
                    }
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            },
        ));
        Self {
            coordinator,
            stores,
            expected,
            names,
            loaded: false,
            error: None,
            _task: task,
            _subscriptions: subscriptions,
        }
    }

    fn blocking_error(&self, cx: &App) -> Option<DomainError> {
        if let Some(error) = &self.error {
            return Some(error.clone());
        }
        let store = self.stores.wslc().read(cx);
        if let Some(error) = store.error() {
            return Some(error.clone());
        }
        if store.snapshot().environment != WslcEnvironment::Ready
            || !store.snapshot().sessions.contains(&self.expected)
        {
            return Some(DomainError::new(ErrorKind::UnsupportedCapability));
        }
        cx.global::<AppServices>()
            .locks()
            .check(WslcCommand::TerminateSession.locks(Some(&self.expected)))
            .err()
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.loaded || self.blocking_error(cx).is_some() {
            return false;
        }
        match self.coordinator.update(cx, |c, cx| {
            c.wslc_command(
                Some(self.expected.clone()),
                WslcCommand::TerminateSession,
                true,
                cx,
            )
        }) {
            Ok(()) => {
                window.close_dialog(cx);
                true
            }
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                false
            }
        }
    }
}

impl Render for SessionRestartDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let error = self
            .loaded
            .then(|| self.blocking_error(cx))
            .flatten()
            .or_else(|| self.error.clone());
        let confirm = Button::new("config-session-stop-confirm")
            .danger()
            .label(tr!("config.session_stop_confirm"))
            .disabled(!self.loaded || error.is_some())
            .on_click(cx.listener(|this, _, window, cx| {
                this.submit(window, cx);
            }));
        test_col("config-session-stop-view")
            .gap_3()
            .child(render_status_banner(
                "config-session-stop-warning",
                StatusTone::Warning,
                tr!("config.session_stop_body"),
                cx,
            ))
            .when(!self.loaded && self.error.is_none(), |view| {
                view.child(tr!("common.loading"))
            })
            .when_some(error.as_ref(), |view, error| {
                view.child(error_text(error, cx))
            })
            .when(self.loaded, |view| {
                view.child(
                    Editor::new(&self.names)
                        .readonly(true)
                        .aria_label(tr!("config.affected_containers"))
                        .h(rems(8.)),
                )
            })
            .child(
                dialog_actions(cx)
                    .child(cancel_dialog_button("config-session-stop-cancel"))
                    .child(confirm),
            )
    }
}

impl AppCoordinator {
    pub(crate) fn update_configuration_runtime(
        &mut self,
        runtime: DomainResult<WslcSnapshot>,
        cx: &mut Context<Self>,
    ) {
        self.stores().wslc().update(cx, |store, cx| {
            store.apply_configuration_snapshot(runtime, cx)
        });
    }
}
