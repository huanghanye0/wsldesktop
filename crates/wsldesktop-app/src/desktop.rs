use crate::{
    MainWindowView,
    coordinator::{AppCoordinator, CoordinatorEvent},
    features::{
        tasks::{diagnostics, notify_error},
        wslc::commands::{ContainerCommand, WslcCommand},
    },
    io::spawn_io,
    services::AppServices,
    shell::{CloseIntent, MainWindowEvent},
};
use async_channel::{Receiver, Sender};
use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::{
    ActiveTheme, Icon, Sizable, StyledExt, TitleBar, WindowExt,
    button::{Button, ButtonVariant, ButtonVariants},
    checkbox::Checkbox,
    dialog::DialogButtonProps,
    h_flex,
    notification::Notification,
    v_flex,
};
use gpui_kit::{
    AnyWindowHandle, App, AppContext, Bounds, Context, Div, Entity, Global, ParentElement,
    QuitMode, SharedString, Styled, Subscription, SystemNotification, Task, WeakEntity, Window,
    WindowBounds, WindowOptions, WindowVisibility, div, point, prelude::*, px, size,
};
use std::{cell::Cell, rc::Rc, sync::Arc};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    instance::ActivationRequest,
    persistence::PersistenceWarning,
    ports::DistroState,
    settings::{AppSettings, CloseAction, WindowState},
    task::{TaskId, TaskKind, TaskRecord},
    tray::{TrayAction, TrayRegistration, TraySink},
    wsl_lifecycle::{DistroCommand, WslConfirmation},
};
use wsldesktop_ui::{
    primitives::{
        StatusTone, dialog_lead_icon, dialog_notice, metadata_chip, muted_sm, muted_xs,
        semantic_tag,
    },
    task, tr,
};

mod shutdown;

pub struct DesktopRuntime {
    coordinator: Entity<AppCoordinator>,
    window: Option<AnyWindowHandle>,
    view: Option<WeakEntity<MainWindowView>>,
    state: WindowState,
    warnings: Vec<PersistenceWarning>,
    startup_error: Option<DomainError>,
    tray: Option<Box<dyn TrayRegistration>>,
    tray_ready: bool,
    _subscriptions: Vec<Subscription>,
    view_subscription: Option<Subscription>,
    tasks: Vec<Task<()>>,
    departure: Option<Task<()>>,
    cancelling_for_exit: bool,
    terminating: bool,
}

struct ExitSnapshot {
    preferences: AppSettings,
    records: Vec<TaskRecord>,
}

struct DesktopOwner(Entity<DesktopRuntime>);
impl Global for DesktopOwner {}

struct NativeTraySink {
    actions: Sender<TrayAction>,
    status: Sender<DomainResult<()>>,
}
impl TraySink for NativeTraySink {
    fn status_changed(&self, result: DomainResult<()>) {
        let _ = self.status.try_send(result);
    }
    fn action(&self, action: TrayAction) {
        let _ = self.actions.try_send(action);
    }
}

impl DesktopRuntime {
    pub fn current(cx: &App) -> &Entity<Self> {
        &cx.global::<DesktopOwner>().0
    }

    pub fn install(
        coordinator: Entity<AppCoordinator>,
        state: WindowState,
        warnings: Vec<PersistenceWarning>,
        startup_error: Option<DomainError>,
        cx: &mut App,
    ) -> Entity<Self> {
        cx.set_app_identity("WSLDesktop", "WSLDesktop");
        cx.set_quit_mode(QuitMode::Explicit);
        let desktop = cx.new(|cx: &mut Context<Self>| {
            let weak = cx.entity().downgrade();
            let task_store = coordinator.read(cx).stores().tasks().clone();
            let subscriptions = vec![
                cx.subscribe(&coordinator, |this, _, event, cx| {
                    this.on_coordinator_event(event, cx)
                }),
                cx.on_window_closed(move |cx, id| {
                    defer_desktop(&weak, cx, move |this, _| {
                        if this.window.is_some_and(|handle| handle.window_id() == id) {
                            this.window = None;
                            this.view = None;
                            this.view_subscription = None;
                        }
                    });
                }),
                cx.observe(&task_store, |this, _, cx| {
                    if this.cancelling_for_exit && !this.has_active_tasks(cx) {
                        this.cancelling_for_exit = false;
                        this.request_departure(CloseIntent::Quit, cx);
                    }
                }),
            ];
            let mut this = Self {
                coordinator,
                window: None,
                view: None,
                state,
                warnings,
                startup_error,
                tray: None,
                tray_ready: false,
                _subscriptions: subscriptions,
                view_subscription: None,
                tasks: Vec::new(),
                departure: None,
                cancelling_for_exit: false,
                terminating: false,
            };
            this.start_tray(cx);
            this
        });
        cx.set_global(DesktopOwner(desktop.clone()));
        let weak = desktop.downgrade();
        cx.on_system_notification_response(move |response, cx| {
            let _ = weak.update(cx, |desktop, cx| {
                desktop.open_notification(&response.tag, cx);
            });
        });
        desktop
    }

    pub fn main_window(&self) -> Option<AnyWindowHandle> {
        self.window
    }

    pub fn is_departing(&self) -> bool {
        self.departure.is_some()
    }

    pub fn main_view(&self) -> Option<WeakEntity<MainWindowView>> {
        self.view.clone()
    }

    fn spawn_receiver<T: 'static>(
        &mut self,
        receiver: Receiver<T>,
        mut on_item: impl FnMut(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.tasks.push(cx.spawn(async move |this, cx| {
            while let Ok(item) = receiver.recv().await {
                if this.update(cx, |this, cx| on_item(this, item, cx)).is_err() {
                    break;
                }
            }
        }));
    }

    fn with_window(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut Window, &mut App)) {
        if let Some(window) = self.window {
            let _ = window.update(cx, |_, window, cx| f(window, cx));
        }
    }

    fn show_and_update(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Window, &mut App)) {
        if self.show_main_window(cx).is_ok() {
            self.with_window(cx, f);
        }
    }

    fn task_records<R>(&self, cx: &App, f: impl FnOnce(&[TaskRecord]) -> R) -> R {
        f(self
            .coordinator
            .read(cx)
            .stores()
            .tasks()
            .read(cx)
            .records())
    }

    fn prefs<R>(&self, cx: &App, f: impl FnOnce(&AppSettings) -> R) -> R {
        f(self
            .coordinator
            .read(cx)
            .stores()
            .settings()
            .read(cx)
            .preferences())
    }

    fn update_preferences(&self, cx: &mut Context<Self>, mutate: impl FnOnce(&mut AppSettings)) {
        let settings = self.coordinator.read(cx).stores().settings().clone();
        settings.update(cx, |store, cx| {
            let mut prefs = store.preferences().clone();
            mutate(&mut prefs);
            store.set_preferences(prefs, cx);
        });
    }

    fn exit_snapshot(&self, cx: &App) -> ExitSnapshot {
        ExitSnapshot {
            preferences: self.prefs(cx, Clone::clone),
            records: self.task_records(cx, <[TaskRecord]>::to_vec),
        }
    }

    fn exit_snapshot_changed(&self, snapshot: &ExitSnapshot, cx: &App) -> bool {
        self.prefs(cx, |p| p != &snapshot.preferences)
            || self.task_records(cx, |r| r != snapshot.records)
    }

    fn window_state_changed(&self, expected: &WindowState, cx: &mut App) -> bool {
        self.window
            .and_then(|window| read_window_state(window, cx))
            .is_some_and(|current| &current != expected)
    }

    fn view_matches(
        &self,
        cx: &App,
        predicate: impl FnOnce(&MainWindowView, &App) -> bool,
    ) -> bool {
        self.view
            .as_ref()
            .and_then(WeakEntity::upgrade)
            .is_some_and(|view| predicate(view.read(cx), cx))
    }

    fn open_danger_alert<E: IntoElement + 'static>(
        &self,
        title: String,
        ok_text: String,
        body: impl Fn(&mut Window, &mut App) -> E + 'static,
        on_ok: impl Fn(&mut Window, &mut App) -> bool + 'static,
        cx: &mut Context<Self>,
    ) {
        let on_ok = Rc::new(on_ok);
        self.with_window(cx, move |window, cx| {
            window.open_alert_dialog(cx, move |dialog, window, cx| {
                let on_ok = on_ok.clone();
                dialog
                    .title(title.clone())
                    .width(window.rem_size() * 28.)
                    .centered()
                    .child(body(window, cx))
                    .button_props(
                        DialogButtonProps::default()
                            .show_cancel(true)
                            .ok_text(ok_text.clone())
                            .ok_variant(ButtonVariant::Danger),
                    )
                    .on_ok(move |_, window, cx| on_ok(window, cx))
            });
        });
    }

    pub fn bind_activation(
        &mut self,
        receiver: Receiver<ActivationRequest>,
        identity: ActivationRequest,
        cx: &mut Context<Self>,
    ) {
        self.spawn_receiver(
            receiver,
            move |this, request, cx| {
                if this.show_main_window(cx).is_ok()
                    && (request.sender_exe_path() != identity.sender_exe_path()
                        || request.sender_data_dir() != identity.sender_data_dir())
                {
                    let executable = identity.sender_exe_path().display().to_string();
                    let data_dir = identity.sender_data_dir().display().to_string();
                    this.with_window(cx, move |window, cx| {
                        window.push_notification(
                            Notification::info(tr!(
                                "desktop.other_instance",
                                executable = executable,
                                data_dir = data_dir
                            )),
                            cx,
                        );
                    });
                }
            },
            cx,
        );
    }

    pub fn show_main_window(&mut self, cx: &mut Context<Self>) -> DomainResult<()> {
        if self.terminating || self.departure.is_some() {
            return Err(DomainError::new(ErrorKind::Cancelled));
        }
        if let Some(window) = self.window
            && window.update(cx, |_, _, _| {}).is_ok()
        {
            self.activate_main_window(window, cx);
            return Ok(());
        }
        let (coordinator, warnings, error) = (
            self.coordinator.clone(),
            self.warnings.clone(),
            self.startup_error.clone(),
        );
        let (handle, view) = gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(restored_bounds(&self.state, cx)),
                window_min_size: Some(size(px(960.), px(620.))),
                ..TitleBar::window_options()
            },
            cx,
            move |window, cx| {
                cx.new(|cx| {
                    MainWindowView::new(coordinator, window, cx)
                        .with_managed_close()
                        .with_startup_warnings(warnings)
                        .with_startup_error(error)
                })
            },
        )
        .map_err(|_| DomainError::new(ErrorKind::CommandFailed))?;
        self.window = Some(handle);
        self.view = Some(view.downgrade());
        self.view_subscription = Some(cx.subscribe(&view, |this, _, event, cx| match event {
            MainWindowEvent::CloseRequested => this.request_close(cx),
            MainWindowEvent::CloseApproved(intent) => this.approve_departure(*intent, cx),
        }));
        self.activate_main_window(handle, cx);
        Ok(())
    }

    fn activate_main_window(&self, handle: AnyWindowHandle, cx: &mut Context<Self>) {
        #[cfg(windows)]
        if let Ok(Some(native)) = handle.update(cx, |_, window, _| {
            match raw_window_handle::HasWindowHandle::window_handle(window)
                .ok()?
                .as_raw()
            {
                raw_window_handle::RawWindowHandle::Win32(native) => Some(native.hwnd),
                _ => None,
            }
        }) {
            cx.spawn(async move |this, cx| {
                let receiver = spawn_io(move || wsldesktop_adapters::window::reveal(native));
                if let Ok(result) = receiver.recv().await {
                    let _ = this.update(cx, |this, cx| {
                        if this.terminating
                            || !this
                                .window
                                .is_some_and(|current| current.window_id() == handle.window_id())
                        {
                            return;
                        }
                        let _ = handle.update(cx, |_, window, cx| match result {
                            Ok(()) => window.activate_window(),
                            Err(error) => notify_error(error, None, window, cx),
                        });
                    });
                }
            })
            .detach();
            return;
        }
        let _ = handle.update(cx, |_, window, _| window.activate_window());
    }

    fn start_tray(&mut self, cx: &mut Context<Self>) {
        let services = cx.global::<AppServices>();
        let snapshots = services.tray_snapshots();
        let snapshot = snapshots.try_recv().unwrap_or_default();
        let (status_sender, status) = async_channel::bounded(4);
        let sink = Arc::new(NativeTraySink {
            actions: services.tray_action_sender(),
            status: status_sender,
        });
        match services.host().start_tray(snapshot, sink) {
            Ok(tray) => self.tray = Some(tray),
            Err(error) => {
                self.startup_error = Some(error);
                let _ = self.show_main_window(cx);
            }
        }
        self.spawn_receiver(
            status,
            |this, result, cx| {
                this.tray_ready = result.is_ok();
                if let Err(error) = result
                    && !this.terminating
                    && this.departure.is_none()
                {
                    this.notify_error(error, cx);
                }
            },
            cx,
        );
        self.spawn_receiver(
            snapshots,
            |this, snapshot, cx| {
                if let Some(tray) = &this.tray
                    && let Err(error) = tray.update(snapshot)
                {
                    this.tray_ready = false;
                    if !this.terminating && this.departure.is_none() {
                        this.notify_error(error, cx);
                    }
                }
            },
            cx,
        );
    }

    fn on_coordinator_event(&mut self, event: &CoordinatorEvent, cx: &mut Context<Self>) {
        if self.terminating {
            return;
        }
        let stores = self.coordinator.read(cx).stores().clone();
        match event {
            CoordinatorEvent::OperationFailed {
                error,
                task: Some(id),
            } if !self.window.is_some_and(|handle| {
                handle
                    .update(cx, |_, w, _| w.visibility() == WindowVisibility::Visible)
                    .unwrap_or(false)
            }) && !matches!(
                error.kind(),
                ErrorKind::Cancelled | ErrorKind::UacCancelled | ErrorKind::ResourceLocked { .. }
            ) =>
            {
                show_system_notification(
                    cx,
                    format!("wsldesktop/task-failed/{}", id.value()),
                    tr!("diagnostics.task_failed"),
                    diagnostics::summary(error),
                );
            }
            CoordinatorEvent::ShowMainWindow => {
                let _ = self.show_main_window(cx);
            }
            CoordinatorEvent::RequestQuit | CoordinatorEvent::QuitBlocked => {
                self.request_departure(CloseIntent::Quit, cx)
            }
            CoordinatorEvent::WorkloadAutoStartFinished(id) => {
                let locale = stores.settings().read(cx).locale().tag();
                let message = stores
                    .tasks()
                    .read(cx)
                    .records()
                    .iter()
                    .find(|record| record.id == *id && record.outcome.is_some())
                    .map(|record| {
                        (
                            task::kind_in_locale(record.kind, locale),
                            task::summary_in_locale(record, locale),
                        )
                    });
                if let Some((title, body)) = message {
                    show_system_notification(cx, "wsldesktop/workload-auto-start", title, body);
                }
            }
            CoordinatorEvent::TrayActionRequested(TrayAction::ShutdownWsl) => {
                self.confirm_shutdown(cx);
            }
            CoordinatorEvent::TrayActionRequested(TrayAction::Refresh) => {
                stores
                    .wsl()
                    .update(cx, |store, cx| store.request_refresh(cx));
                if !stores.settings().read(cx).preferences().hide_wslc_nav {
                    stores
                        .wslc()
                        .update(cx, |store, cx| store.request_tray_refresh(cx));
                }
            }
            CoordinatorEvent::TrayActionRequested(TrayAction::OpenDistro(name)) => {
                let distro = stores
                    .wsl()
                    .read(cx)
                    .snapshot()
                    .distros
                    .iter()
                    .find(|distro| &distro.name == name)
                    .cloned();
                if let Some(distro) = distro
                    && let Err(error) = self.coordinator.update(cx, |c, cx| {
                        c.instant_wsl(distro, DistroCommand::Terminal, Default::default(), cx)
                    })
                {
                    self.notify_error(error, cx);
                }
            }
            CoordinatorEvent::TrayActionRequested(TrayAction::OpenContainer(container)) => {
                let session = stores
                    .wslc()
                    .read(cx)
                    .snapshot()
                    .sessions
                    .iter()
                    .find(|session| session.id == container.session)
                    .cloned();
                let command = WslcCommand::Containers {
                    ids: vec![container.id.clone()],
                    command: ContainerCommand::Exec,
                };
                if let Err(error) = self
                    .coordinator
                    .update(cx, |c, cx| c.wslc_command(session, command, false, cx))
                {
                    self.notify_error(error, cx);
                }
            }
            _ => {}
        }
    }

    fn open_notification(&mut self, tag: &str, cx: &mut Context<Self>) {
        let id = tag
            .strip_prefix("wsldesktop/task-failed/")
            .and_then(|id| id.parse::<u64>().ok())
            .map(TaskId::new);
        if (id.is_none() && tag != "wsldesktop/workload-auto-start")
            || self.show_main_window(cx).is_err()
        {
            return;
        }
        let record = self.task_records(cx, |records| {
            records
                .iter()
                .find(|r| id.map_or(r.kind == TaskKind::WorkloadAutoStart, |id| r.id == id))
                .cloned()
        });
        self.coordinator.update(cx, |_, cx| {
            let task_id = record.as_ref().map(|r| r.id).unwrap_or(TaskId::new(0));
            cx.emit(CoordinatorEvent::ShowTask(task_id));
            if let Some(record) = record
                && let Some(error) = record.error
            {
                cx.emit(CoordinatorEvent::ShowErrorDetails {
                    error,
                    task: Some(record.id),
                });
            }
        });
    }

    pub fn request_close(&mut self, cx: &mut Context<Self>) {
        if self.departure.is_some() || self.cancelling_for_exit {
            return;
        }
        match self.prefs(cx, |p| p.close_action) {
            CloseAction::MinimizeToTray => self.request_departure(CloseIntent::Hide, cx),
            CloseAction::Quit => self.request_departure(CloseIntent::Quit, cx),
            CloseAction::Ask => self.open_close_prompt(cx),
        }
    }

    fn apply_close_choice(&mut self, intent: CloseIntent, remember: bool, cx: &mut Context<Self>) {
        if remember {
            let action = if intent == CloseIntent::Hide {
                CloseAction::MinimizeToTray
            } else {
                CloseAction::Quit
            };
            self.update_preferences(cx, |prefs| prefs.close_action = action);
        }
        self.request_departure(intent, cx);
    }

    fn open_close_prompt(&mut self, cx: &mut Context<Self>) {
        let weak = cx.entity().downgrade();
        let remember = Rc::new(Cell::new(false));
        self.show_and_update(cx, move |window, cx| {
            window.open_dialog(cx, move |dialog, window, cx| {
                let make_action = |intent: CloseIntent| {
                    let (weak, remember) = (weak.clone(), remember.clone());
                    move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
                        window.close_dialog(cx);
                        let remembered = remember.get();
                        defer_desktop(&weak, cx, move |this, cx| {
                            this.apply_close_choice(intent, remembered, cx)
                        });
                    }
                };
                let body = v_flex()
                    .id("desktop-close-dialog")
                    .test_support()
                    .w_full()
                    .gap_3()
                    .child(
                        h_flex()
                            .items_start()
                            .gap_3()
                            .child(dialog_lead_icon(
                                IconName::Minimize2,
                                StatusTone::Primary,
                                cx,
                            ))
                            .child(
                                muted_sm(tr!("desktop.close_description"), cx)
                                    .flex_1()
                                    .min_w_0(),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap_2()
                            .child(close_option_card(
                                IconName::Minimize2,
                                StatusTone::Primary,
                                tr!("desktop.hide"),
                                tr!("desktop.hide_description"),
                                true,
                                cx,
                            ))
                            .child(close_option_card(
                                IconName::Power,
                                StatusTone::Danger,
                                tr!("desktop.quit"),
                                tr!("desktop.quit_description"),
                                false,
                                cx,
                            )),
                    )
                    .child(
                        v_flex()
                            .gap_1()
                            .pt_2()
                            .border_t_1()
                            .border_color(cx.theme().border.opacity(0.7))
                            .child(toggle_checkbox(
                                "desktop-remember",
                                tr!("desktop.remember"),
                                &remember,
                            ))
                            .child(muted_xs(tr!("desktop.remember_hint"), cx)),
                    );
                let footer = h_flex()
                    .w_full()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("desktop-close-cancel")
                            .ghost()
                            .small()
                            .label(tr!("common.cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("desktop-quit")
                            .outline()
                            .danger()
                            .small()
                            .icon(IconName::Power)
                            .label(tr!("desktop.quit"))
                            .on_click(make_action(CloseIntent::Quit)),
                    )
                    .child(
                        Button::new("desktop-hide")
                            .primary()
                            .small()
                            .icon(IconName::Minimize2)
                            .label(tr!("desktop.hide"))
                            .on_click(make_action(CloseIntent::Hide)),
                    );
                dialog
                    .title(tr!("desktop.close_title"))
                    .w(window.rem_size() * 29.)
                    .centered()
                    .child(body)
                    .footer(footer)
            });
        });
    }

    pub fn request_departure(&mut self, intent: CloseIntent, cx: &mut Context<Self>) {
        if self.departure.is_some()
            || self.cancelling_for_exit
            || self.show_main_window(cx).is_err()
        {
            return;
        }
        let view = self.view.clone().unwrap();
        self.with_window(cx, move |window, cx| {
            let _ = view.update(cx, |view, cx| view.request_departure(intent, window, cx));
        });
    }

    fn has_active_tasks(&self, cx: &App) -> bool {
        self.task_records(cx, |r| r.iter().any(|t| task::is_active(t.state)))
    }

    fn active_task_ids(&self, cx: &App) -> Vec<TaskId> {
        self.task_records(cx, |r| {
            r.iter()
                .filter(|t| task::is_active(t.state))
                .map(|t| t.id)
                .collect()
        })
    }

    fn confirm_shutdown(&mut self, cx: &mut Context<Self>) {
        let coordinator = self.coordinator.clone();
        let names = coordinator
            .read(cx)
            .stores()
            .wsl()
            .read(cx)
            .snapshot()
            .distros
            .iter()
            .filter(|d| d.state == DistroState::Running)
            .map(|d| d.name.clone())
            .collect::<Vec<_>>()
            .join(", ");
        self.show_and_update(cx, move |window, cx| {
            window.open_alert_dialog(cx, move |dialog, _, _| {
                let coordinator = coordinator.clone();
                dialog
                    .title(tr!("wsl.shutdown"))
                    .child(tr!("desktop.shutdown_body", distros = names.clone()))
                    .button_props(
                        DialogButtonProps::default()
                            .show_cancel(true)
                            .ok_text(tr!("wsl.shutdown_commit")),
                    )
                    .on_ok(move |_, window, cx| {
                        let res = coordinator.update(cx, |c, cx| {
                            c.shutdown_wsl(WslConfirmation::default().with_interruption(), cx)
                        });
                        match res {
                            Ok(()) => true,
                            Err(error) => {
                                notify_error(error, None, window, cx);
                                false
                            }
                        }
                    })
            });
        });
    }

    fn approve_departure(&mut self, intent: CloseIntent, cx: &mut Context<Self>) {
        if self.departure.is_some() {
            return;
        }
        if intent == CloseIntent::Hide && !self.tray_ready {
            self.notify_error(DomainError::new(ErrorKind::CommandFailed), cx);
            return;
        }
        if intent == CloseIntent::Quit && self.has_active_tasks(cx) {
            self.confirm_cancel_tasks(cx);
            return;
        }
        let keepalive: Vec<_> = cx
            .global::<AppServices>()
            .keepalive_distros()
            .map(str::to_owned)
            .collect();
        if intent == CloseIntent::Quit
            && !keepalive.is_empty()
            && !self.prefs(cx, |p| p.suppress_keepalive_exit_prompt)
        {
            self.confirm_release_keepalive(keepalive, cx);
            return;
        }
        self.persist_departure(intent, cx);
    }

    fn cancel_active_tasks_for_exit(&mut self, cx: &mut Context<Self>) -> bool {
        if self
            .coordinator
            .read(cx)
            .stores()
            .tasks()
            .read(cx)
            .is_quit_blocked()
        {
            return false;
        }
        self.cancelling_for_exit = true;
        for id in self.active_task_ids(cx) {
            if !self.task_records(cx, |r| {
                r.iter().any(|t| t.id == id && task::is_active(t.state))
            }) {
                continue;
            }
            if let Err(error) = self.coordinator.update(cx, |c, cx| c.cancel(id, cx)) {
                self.cancelling_for_exit = false;
                let weak = cx.entity().downgrade();
                defer_desktop(&weak, cx, move |this, cx| this.notify_error(error, cx));
                return false;
            }
        }
        if !self.has_active_tasks(cx) {
            self.cancelling_for_exit = false;
            let weak = cx.entity().downgrade();
            defer_desktop(&weak, cx, |this, cx| {
                this.request_departure(CloseIntent::Quit, cx)
            });
        }
        true
    }

    fn confirm_cancel_tasks(&mut self, cx: &mut Context<Self>) {
        let weak = cx.entity().downgrade();
        let active_count = self.active_task_ids(cx).len();
        self.open_danger_alert(
            tr!("desktop.tasks_title"),
            tr!("desktop.cancel_exit"),
            move |_, cx| {
                h_flex()
                    .items_start()
                    .gap_3()
                    .child(dialog_lead_icon(
                        IconName::TriangleAlert,
                        StatusTone::Warning,
                        cx,
                    ))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().foreground)
                                    .child(tr!("desktop.tasks_body")),
                            )
                            .when(active_count > 0, |col| {
                                col.child(h_flex().child(semantic_tag(
                                    StatusTone::Warning,
                                    tr!("desktop.active_tasks_count", count = active_count),
                                    cx,
                                )))
                            }),
                    )
            },
            move |_, cx| {
                weak.update(cx, Self::cancel_active_tasks_for_exit)
                    .unwrap_or(false)
            },
            cx,
        );
    }

    fn confirm_release_keepalive(&mut self, names: Vec<String>, cx: &mut Context<Self>) {
        let weak = cx.entity().downgrade();
        let suppress = Rc::new(Cell::new(false));
        let suppress_body = suppress.clone();
        self.open_danger_alert(
            tr!("desktop.keepalive_title"),
            tr!("desktop.quit"),
            move |_, cx| {
                let theme = cx.theme();
                v_flex()
                    .w_full()
                    .gap_3()
                    .child(dialog_notice(
                        IconName::TriangleAlert,
                        StatusTone::Warning,
                        tr!("desktop.keepalive_body", distros = names.join(", ")),
                        None,
                        cx,
                    ))
                    .child(
                        v_flex()
                            .gap_1p5()
                            .px_3()
                            .py_2()
                            .rounded(theme.radius)
                            .bg(theme.background)
                            .border_1()
                            .border_color(theme.border.opacity(0.8))
                            .child(
                                muted_xs(tr!("desktop.keepalive_distros_label"), cx).font_medium(),
                            )
                            .child(h_flex().flex_wrap().gap_1p5().children(
                                names.iter().map(|name| metadata_chip(name.clone(), cx)),
                            )),
                    )
                    .child(toggle_checkbox(
                        "desktop-suppress-keepalive",
                        tr!("desktop.suppress_keepalive"),
                        &suppress_body,
                    ))
            },
            move |_, cx| {
                let allowed = weak
                    .update(cx, |this, cx| {
                        if this.has_active_tasks(cx) {
                            return false;
                        }
                        if suppress.get() {
                            this.update_preferences(cx, |prefs| {
                                prefs.suppress_keepalive_exit_prompt = true
                            });
                        }
                        true
                    })
                    .unwrap_or(false);
                if allowed {
                    defer_desktop(&weak, cx, |this, cx| {
                        this.persist_departure(CloseIntent::Quit, cx)
                    });
                }
                allowed
            },
            cx,
        );
    }

    fn persist_departure(&mut self, intent: CloseIntent, cx: &mut Context<Self>) {
        let Some(window) = self.window else {
            return;
        };
        let Some(state) = read_window_state(window, cx) else {
            return;
        };
        let store = cx.global::<AppServices>().persistence().clone();
        let receiver = spawn_io(move || store.save_window_state(&state).map(|_| state));
        self.departure = Some(cx.spawn(async move |this, cx| {
            let result = recv_domain(receiver).await;
            let _ = this.update(cx, |this, cx| {
                this.departure = None;
                let state = match result {
                    Ok(state) => state,
                    Err(error) => {
                        this.notify_error(error, cx);
                        return;
                    }
                };
                if read_window_state(window, cx).is_some_and(|current| current != state) {
                    this.persist_departure(intent, cx);
                    return;
                }
                this.state = state;
                if !this.view_matches(cx, |view, cx| view.is_departure_allowed(intent, cx)) {
                    this.request_departure(intent, cx);
                    return;
                }
                if intent == CloseIntent::Hide {
                    if !this.tray_ready {
                        this.notify_error(DomainError::new(ErrorKind::CommandFailed), cx);
                        return;
                    }
                    let _ = window.update(cx, |_, window, _| window.remove_window());
                } else if this.has_active_tasks(cx) {
                    this.request_departure(intent, cx);
                } else {
                    this.flush_and_quit(cx);
                }
            });
        }));
    }

    fn flush_and_quit(&mut self, cx: &mut Context<Self>) {
        let snapshot = self.exit_snapshot(cx);
        let receiver = self
            .coordinator
            .update(cx, |coordinator, cx| coordinator.flush_for_exit(cx));
        self.departure = Some(cx.spawn(async move |this, cx| {
            let result = recv_domain(receiver).await;
            let _ = this.update(cx, |this, cx| {
                this.departure = None;
                if let Err(error) = result {
                    this.notify_error(error, cx);
                    return;
                }
                if !this.view_matches(cx, |view, cx| {
                    view.is_departure_allowed(CloseIntent::Quit, cx)
                }) || this.has_active_tasks(cx)
                {
                    this.request_departure(CloseIntent::Quit, cx);
                    return;
                }
                if this.exit_snapshot_changed(&snapshot, cx) {
                    this.flush_and_quit(cx);
                    return;
                }
                let expected = this.state.clone();
                if this.window_state_changed(&expected, cx) {
                    this.persist_departure(CloseIntent::Quit, cx);
                    return;
                }
                if let Some(holder) = cx.global::<AppServices>().locks().holders().first() {
                    this.notify_error(
                        DomainError::new(ErrorKind::ResourceLocked {
                            holder_task_id: holder.task_id,
                            holder_kind: holder.kind,
                        }),
                        cx,
                    );
                    return;
                }
                this.terminating = true;
                if let Some(window) = this.window {
                    let _ = window.update(cx, |_, window, _| window.remove_window());
                }
                let receiver = this.release_resources(cx);
                this.departure = Some(cx.spawn(async move |_, cx| {
                    if receiver.recv().await.is_ok() {
                        cx.update(|cx| cx.quit());
                    }
                }));
            });
        }));
    }

    fn release_resources(&mut self, cx: &mut Context<Self>) -> Receiver<()> {
        let keepalive = cx.global_mut::<AppServices>().take_all_keepalive();
        let tray = self.tray.take();
        spawn_io(move || {
            drop(keepalive);
            drop(tray);
        })
    }

    fn notify_error(&mut self, error: DomainError, cx: &mut Context<Self>) {
        self.show_and_update(cx, move |window, cx| notify_error(error, None, window, cx));
    }
}

fn show_system_notification(
    cx: &mut App,
    tag: impl Into<SharedString>,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
) {
    cx.show_system_notification(SystemNotification {
        tag: tag.into(),
        title: title.into(),
        body: body.into(),
        actions: Vec::new(),
    });
}

async fn recv_domain<T>(receiver: Receiver<DomainResult<T>>) -> DomainResult<T> {
    receiver
        .recv()
        .await
        .unwrap_or_else(|_| Err(DomainError::new(ErrorKind::CommandFailed)))
}

fn defer_desktop(
    weak: &WeakEntity<DesktopRuntime>,
    cx: &mut App,
    f: impl FnOnce(&mut DesktopRuntime, &mut Context<DesktopRuntime>) + 'static,
) {
    let weak = weak.clone();
    cx.defer(move |cx| {
        let _ = weak.update(cx, f);
    });
}

fn toggle_checkbox(id: &'static str, label: String, state: &Rc<Cell<bool>>) -> Checkbox {
    Checkbox::new(id)
        .label(label)
        .checked(state.get())
        .on_click({
            let state = state.clone();
            move |checked, window, _| {
                state.set(*checked);
                window.refresh();
            }
        })
}

fn close_option_card(
    icon: IconName,
    tone: StatusTone,
    title: String,
    description: String,
    recommended: bool,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let (bg, border) = if recommended {
        (
            theme
                .primary
                .opacity(if theme.is_dark() { 0.09 } else { 0.05 }),
            theme
                .primary
                .opacity(if theme.is_dark() { 0.35 } else { 0.26 }),
        )
    } else {
        (theme.background, theme.border.opacity(0.8))
    };
    h_flex()
        .w_full()
        .items_start()
        .gap_2p5()
        .px_3()
        .py_2p5()
        .rounded(theme.radius)
        .bg(bg)
        .border_1()
        .border_color(border)
        .child(
            div()
                .pt_0p5()
                .flex_shrink_0()
                .child(Icon::new(icon).small().text_color(tone.color(cx))),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .text_sm()
                                .font_medium()
                                .text_color(theme.foreground)
                                .child(title),
                        )
                        .when(recommended, |row| {
                            row.child(semantic_tag(
                                StatusTone::Primary,
                                tr!("desktop.recommended"),
                                cx,
                            ))
                        }),
                )
                .child(muted_xs(description, cx)),
        )
}

fn read_window_state(window: AnyWindowHandle, cx: &mut App) -> Option<WindowState> {
    window
        .update(cx, |_, window, _| captured_state(window.window_bounds()))
        .ok()
}

fn captured_state(bounds: WindowBounds) -> WindowState {
    let geometry = bounds.get_bounds();
    let mut state = WindowState::default();
    state.x = Some(f32::from(geometry.origin.x).round() as i32);
    state.y = Some(f32::from(geometry.origin.y).round() as i32);
    state.width = f32::from(geometry.size.width).round() as u32;
    state.height = f32::from(geometry.size.height).round() as u32;
    state.maximized = matches!(bounds, WindowBounds::Maximized(_));
    state
}

fn restored_bounds(state: &WindowState, cx: &App) -> WindowBounds {
    let mut dimensions = size(
        px(state.width.max(960) as f32),
        px(state.height.max(620) as f32),
    );
    if let Some(display) = cx.displays().first() {
        let bounds = display.bounds();
        dimensions.width = dimensions.width.min(bounds.size.width.max(px(960.)));
        dimensions.height = dimensions.height.min(bounds.size.height.max(px(620.)));
    }
    let bounds = state
        .x
        .zip(state.y)
        .map(|(x, y)| Bounds::new(point(px(x as f32), px(y as f32)), dimensions))
        .filter(|bounds| {
            cx.displays().iter().any(|display| {
                let display = display.bounds();
                bounds.origin.x >= display.origin.x
                    && bounds.origin.y >= display.origin.y
                    && bounds.origin.x + bounds.size.width <= display.origin.x + display.size.width
                    && bounds.origin.y + bounds.size.height
                        <= display.origin.y + display.size.height
            })
        })
        .unwrap_or_else(|| Bounds::centered(None, dimensions, cx));
    if state.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    }
}
