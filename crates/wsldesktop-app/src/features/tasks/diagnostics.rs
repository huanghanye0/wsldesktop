use crate::{
    coordinator::{AppRuntime, AppStores, CoordinatorEvent},
    features::settings::LocaleChanged,
    io::run_named_in_domain,
    services::AppServices,
};
use gpui_kit::{
    component::{
        ActiveTheme, Disableable, Sizable, StyledExt, WindowExt,
        button::Button,
        h_flex,
        input::{Textarea, TextareaState},
        link::Link,
        notification::Notification,
        v_flex,
    },
    prelude::*,
    *,
};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    task::TaskId,
};
use wsldesktop_ui::{
    command,
    primitives::{dialog_actions, error_text},
    tr,
};

struct ErrorNotice;

pub(crate) fn request(event: CoordinatorEvent, cx: &mut App) {
    let coordinator = cx.global::<AppRuntime>().coordinator().clone();
    coordinator.update(cx, |_, cx| cx.emit(event));
}

pub(crate) fn is_environment_error(error: &DomainError) -> bool {
    matches!(
        error.kind(),
        ErrorKind::WslNotInstalled
            | ErrorKind::WslServiceUnavailable
            | ErrorKind::WslcNotInstalled
            | ErrorKind::WslcDisabledByPolicy
            | ErrorKind::RebootRequired
    )
}

pub(crate) fn notify_error(
    error: DomainError,
    task: Option<TaskId>,
    window: &mut Window,
    cx: &mut App,
) {
    if is_environment_error(&error) {
        request(CoordinatorEvent::EnvironmentError(error), cx);
        return;
    }
    if matches!(error.kind(), ErrorKind::UacCancelled | ErrorKind::Cancelled) {
        window.push_notification(Notification::info(wsldesktop_ui::error::render(&error)), cx);
        return;
    }
    let focus = cx.focus_handle().tab_stop(true);
    if let ErrorKind::ResourceLocked { holder_task_id, .. } = error.kind() {
        let holder = *holder_task_id;
        window.push_notification(
            Notification::info(wsldesktop_ui::error::render(&error))
                .id1::<ErrorNotice>(("locked", holder.value()))
                .action(move |_, _, _| {
                    let focus = focus.clone();
                    Button::new(("error-notice-task", holder.value()))
                        .small()
                        .outline()
                        .label(tr!("diagnostics.view_task"))
                        .track_focus(&focus)
                        .on_click(move |_, window, cx| {
                            focus.focus(window, cx);
                            request(CoordinatorEvent::ShowTask(holder), cx);
                        })
                }),
            cx,
        );
        return;
    }
    let id = task
        .map(TaskId::value)
        .or_else(|| {
            error
                .diagnostic()
                .map(|context| context.command_id().value())
        })
        .unwrap_or(0);
    window.push_notification(
        Notification::error(summary(&error))
            .id1::<ErrorNotice>(("error", id))
            .action(move |_, _, _| {
                let error = error.clone();
                let focus = focus.clone();
                Button::new(("error-notice-details", id))
                    .small()
                    .outline()
                    .label(tr!("diagnostics.view_details"))
                    .track_focus(&focus)
                    .on_click(move |_, window, cx| {
                        focus.focus(window, cx);
                        open_error_details(error.clone(), task, window, cx);
                    })
            }),
        cx,
    );
}

pub(crate) fn summary(error: &DomainError) -> String {
    error
        .diagnostic()
        .and_then(|context| context.raw_summary())
        .map(str::to_owned)
        .unwrap_or_else(|| wsldesktop_ui::error::render(error))
}

pub(crate) fn copy_diagnostic_in<E: 'static>(
    text: String,
    window: &mut Window,
    cx: &mut Context<E>,
    on_done: impl FnOnce(&mut E, Option<DomainError>, &mut Window, &mut Context<E>) + 'static,
) -> DomainResult<Task<()>> {
    let host = cx.global::<AppServices>().host().clone();
    run_named_in_domain(
        "diagnostic-copy",
        window,
        cx,
        move || host.local_privacy().map(|privacy| privacy.anonymize(&text)),
        move |this, result, window, cx| {
            let error = match result {
                Ok(text) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    window.push_notification(Notification::success(tr!("common.copied")), cx);
                    None
                }
                Err(error) => Some(error),
            };
            on_done(this, error, window, cx);
            cx.notify();
        },
    )
}

pub(crate) fn open_error_details(
    error: DomainError,
    task: Option<TaskId>,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| ErrorDetails::new(error, task, window, cx));
    let width = window.rem_size() * 32.;
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(tr!("diagnostics.error_details"))
            .w(width)
            .child(view.clone())
            .on_ok(|_, _, _| false)
    });
}

struct ErrorDetails {
    error: DomainError,
    task: Option<TaskId>,
    stores: AppStores,
    output: Entity<TextareaState>,
    copy_task: Option<Task<()>>,
    copy_error: Option<DomainError>,
    subscriptions: Vec<Subscription>,
}
impl ErrorDetails {
    fn new(
        error: DomainError,
        task: Option<TaskId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let stores = cx
            .global::<AppRuntime>()
            .coordinator()
            .read(cx)
            .stores()
            .clone();
        let output = cx.new(|cx| TextareaState::new(window, cx).soft_wrap(false));
        let subscriptions = vec![cx.subscribe_in(
            stores.settings(),
            window,
            |this, _, _: &LocaleChanged, window, cx| this.refresh_output(window, cx),
        )];
        let mut this = Self {
            error,
            task,
            stores,
            output,
            copy_task: None,
            copy_error: None,
            subscriptions,
        };
        this.refresh_output(window, cx);
        this
    }
    fn text(&self) -> String {
        format!(
            "{}\n\n{}",
            wsldesktop_ui::error::render(&self.error),
            self.error
                .diagnostic()
                .map(command::details)
                .unwrap_or_else(|| tr!("diagnostics.no_command"))
        )
    }
    fn refresh_output(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.text();
        self.output
            .update(cx, |state, cx| state.set_value(text, window, cx));
        cx.notify();
    }
    fn has_current_command(&self, cx: &App) -> bool {
        if self
            .task
            .is_some_and(|id| !self.stores.tasks().read(cx).is_current_session_task(id))
        {
            return false;
        }
        self.error.diagnostic().is_some_and(|context| {
            cx.global::<AppServices>()
                .command_log()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .entries()
                .iter()
                .any(|entry| entry.command_id() == context.command_id())
        })
    }
    fn copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.copy_task.is_some() {
            return;
        }
        self.copy_error = None;
        match copy_diagnostic_in(self.text(), window, cx, |this, error, _, _| {
            this.copy_task = None;
            this.copy_error = error;
        }) {
            Ok(task) => self.copy_task = Some(task),
            Err(error) => self.copy_error = Some(error),
        }
        cx.notify();
    }
    fn repairs(&self) -> AnyElement {
        let navigate = |id: &'static str, label: String, event: CoordinatorEvent| {
            Button::new(id)
                .small()
                .outline()
                .label(label)
                .on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    request(event.clone(), cx);
                })
        };
        let mut actions = h_flex().gap_2().flex_wrap();
        match self.error.kind() {
            ErrorKind::DiskSpaceInsufficient { .. } => {
                actions = actions
                    .child(navigate(
                        "error-storage-settings",
                        tr!("diagnostics.storage_settings"),
                        CoordinatorEvent::OpenStorageSettings,
                    ))
                    .child(navigate(
                        "error-manage-disks",
                        tr!("diagnostics.manage_disks"),
                        CoordinatorEvent::OpenWslDisks,
                    ))
            }
            ErrorKind::WslNotInstalled => {
                actions = actions.child(navigate(
                    "error-enable-wsl",
                    tr!("diagnostics.enable_wsl"),
                    CoordinatorEvent::EnableWsl,
                ))
            }
            ErrorKind::WslServiceUnavailable => {
                actions = actions.child(navigate(
                    "error-update-wsl",
                    tr!("diagnostics.update_wsl"),
                    CoordinatorEvent::UpdateWsl,
                ))
            }
            ErrorKind::WslcNotInstalled | ErrorKind::WslcDisabledByPolicy => {
                actions = actions
                    .child(
                        Link::new("error-install-wslc")
                            .href("https://github.com/microsoft/WSL/releases")
                            .child(tr!("diagnostics.install_wslc")),
                    )
                    .child(navigate(
                        "error-hide-wslc",
                        tr!("diagnostics.hide_wslc"),
                        CoordinatorEvent::HideWslc,
                    ))
            }
            ErrorKind::UnsupportedCapability
                if self.error.diagnostic().is_some_and(|context| {
                    context.engine() == wsldesktop_core::diagnostic::CommandEngine::Wslc
                }) =>
            {
                actions = actions.child(
                    Link::new("error-upgrade-wslc")
                        .href("https://github.com/microsoft/WSL/releases")
                        .child(tr!("diagnostics.install_wslc")),
                )
            }
            _ => {}
        }
        actions.into_any_element()
    }
}
impl Render for ErrorDetails {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _ = &self.subscriptions;
        let can_locate = self.has_current_command(cx);
        let command = self.error.diagnostic().map(|context| context.command_id());
        v_flex()
            .id("error-details-dialog")
            .test_support()
            .key_context("ErrorDetails")
            .gap_3()
            .child(
                div()
                    .id("error-summary")
                    .test_support()
                    .font_semibold()
                    .truncate()
                    .child(summary(&self.error)),
            )
            .child(
                div()
                    .text_sm()
                    .child(wsldesktop_ui::error::render(&self.error)),
            )
            .child(self.repairs())
            .child(
                Textarea::new(&self.output)
                    .readonly(true)
                    .aria_label(tr!("diagnostics.error_details"))
                    .font_family(cx.theme().mono_font_family.clone())
                    .h(window.rem_size() * 12.),
            )
            .when_some(self.copy_error.as_ref(), |view, error| {
                view.child(
                    error_text(error, cx)
                        .id("error-copy-failure")
                        .test_support(),
                )
            })
            .child(
                dialog_actions(cx)
                    .flex_wrap()
                    .child(
                        Button::new("error-copy")
                            .outline()
                            .icon(gpui_kit::assets::IconName::Copy)
                            .label(tr!("diagnostics.copy_error"))
                            .loading(self.copy_task.is_some())
                            .disabled(self.copy_task.is_some())
                            .on_click(cx.listener(|this, _, window, cx| this.copy(window, cx))),
                    )
                    .child(
                        Button::new("error-show-command")
                            .outline()
                            .label(tr!("diagnostics.show_command"))
                            .disabled(!can_locate)
                            .when(!can_locate, |button| {
                                button.tooltip(tr!("diagnostics.command_not_retained"))
                            })
                            .on_click(move |_, window, cx| {
                                if let Some(id) = command {
                                    window.close_dialog(cx);
                                    request(CoordinatorEvent::ShowCommandLog(id), cx);
                                }
                            }),
                    ),
            )
    }
}
