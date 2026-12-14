use crate::{
    coordinator::{AppCoordinator, AppStores, CoordinatorEvent},
    features::{
        overview::{OverviewAction, OverviewView},
        settings::{
            LocaleChanged,
            about::AboutPane,
            configuration::{ConfigEditor, ConfigTarget},
            desktop_preferences::DesktopPreferences,
            diagnostics_preferences::DiagnosticsPreferences,
            install_location::InstallLocationEditor,
        },
        tasks::{self as task_ui, view::TasksView},
        terminal::IntegratedTerminalDock,
        wsl::{
            self, DetailsRequested, DistroDetailsView, DistroListRequested, InstallRequested,
            WslView,
        },
        wslc::{
            self, ResourceRequested, RunRequested, WslcView, session::SessionChoice,
            sync::WslcSynchronization,
        },
    },
    navigation::{NavigationSnapshot, Route, WslcPage},
};
use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::{
    ActiveTheme, Collapsible, Disableable, Icon, IndexPath, Selectable, Sizable, StyledExt,
    TitleBar, WindowExt,
    alert::Alert,
    button::{Button, ButtonVariant, ButtonVariants},
    command::{Command, CommandGroup, CommandItem, CommandState},
    dialog::DialogButtonProps,
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu, PopupMenuItem},
    notification::Notification,
    progress::Progress,
    select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState},
    separator::Separator,
    sidebar::{Sidebar, SidebarCollapsible, SidebarGroup, SidebarItem, SidebarMenuItem},
    status_bar::StatusBar,
    switch::Switch,
    tab::{Tab, TabBar},
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Div, Entity, FocusHandle, Focusable, IntoElement,
    KeyBinding, MouseButton, NoAction, ParentElement, Render, Role, ScrollHandle, SharedString,
    Stateful, Styled, Subscription, Task as GpuiTask, Window, WindowVisibility, div,
    linear_color_stop, linear_gradient, prelude::*, rems,
};
use std::{
    cell::Cell,
    rc::{Rc, Weak},
};
use wsldesktop_core::{
    configuration::HostConfigKind,
    diagnostic::CommandId,
    error::{DomainError, ErrorKind},
    persistence::PersistenceWarning,
    ports::{DistroState, ElevatedAction, WslDistro, WslEnvironment, WslcEnvironment, WslcSession},
    resource_lock::WslcResourceKind,
    settings::{AppSettings, LocalePreference, TerminalProfile, ThemePreference},
    task::TaskId,
    wsl_lifecycle::{DistroCommand, WslConfirmation, command_available},
};
use wsldesktop_ui::{
    primitives::{
        StatusTone, brand_emblem, dialog_notice, error_text, scroll_pane, status_dot,
        status_pill_button, surface_panel,
    },
    task, tr,
};

gpui_kit::actions!(
    shell,
    [
        ShowSearch,
        ToggleTheme,
        Refresh,
        ToggleSidebar,
        ToggleTerminal,
        NavigateOverview,
        NavigateWsl,
        NavigateWslc,
        NavigateTasks,
        NavigateSettings,
        NavigateBack,
    ]
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseIntent {
    Hide,
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MainWindowEvent {
    CloseRequested,
    CloseApproved(CloseIntent),
}

pub fn init(cx: &mut App) {
    wsldesktop_ui::theme::install(cx);
    crate::features::settings::init_update_view(cx);
    wslc::init(cx);
    let ctx = Some("WSLDesktop");
    cx.bind_keys([
        KeyBinding::new("ctrl-k", ShowSearch, ctx),
        KeyBinding::new("ctrl-shift-p", ShowSearch, ctx),
        KeyBinding::new("f5", Refresh, ctx),
        KeyBinding::new("ctrl-r", Refresh, ctx),
        KeyBinding::new("ctrl-b", ToggleSidebar, ctx),
        KeyBinding::new("ctrl-j", ToggleTerminal, ctx),
        KeyBinding::new("ctrl-`", ToggleTerminal, ctx),
        KeyBinding::new("ctrl-1", NavigateOverview, ctx),
        KeyBinding::new("ctrl-2", NavigateWsl, ctx),
        KeyBinding::new("ctrl-3", NavigateWslc, ctx),
        KeyBinding::new("ctrl-4", NavigateTasks, ctx),
        KeyBinding::new("ctrl-5", NavigateSettings, ctx),
        KeyBinding::new("ctrl-,", NavigateSettings, ctx),
        KeyBinding::new("alt-left", NavigateBack, ctx),
        KeyBinding::new("enter", NoAction, Some("ErrorDetails")),
    ]);
}

pub struct DirtyDraft {
    state: Rc<DraftState>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum SettingsPage {
    #[default]
    General,
    WslConfig,
    WslcSettings,
    About,
}
#[derive(Clone)]
enum NavigationDetail {
    Command(CommandId),
    Task(TaskId),
    Settings(SettingsPage),
    Resource(WslcResourceKind, String),
}
struct DraftState {
    dirty: Cell<bool>,
    saving: Cell<bool>,
}
impl DirtyDraft {
    pub fn set_dirty(&self, dirty: bool) {
        self.state.dirty.set(dirty);
    }
    pub fn has_unsaved_changes(&self) -> bool {
        self.state.dirty.get()
    }
    pub(crate) fn set_saving(&self, saving: bool) {
        self.state.saving.set(saving);
    }
}

pub struct MainWindowView {
    environment_error: Option<DomainError>,
    coordinator: Entity<AppCoordinator>,
    stores: AppStores,
    focus: FocusHandle,
    search: Entity<CommandState>,
    language: Entity<SelectState<SearchableVec<SharedString>>>,
    ui_font: Entity<SelectState<SearchableVec<FontChoice>>>,
    terminal_profile: Entity<SelectState<SearchableVec<TerminalProfileChoice>>>,
    image_registry: Entity<InputState>,
    image_registry_draft: Option<DirtyDraft>,
    image_registry_error: Option<DomainError>,
    session: Entity<SelectState<SearchableVec<SessionChoice>>>,
    tasks: Entity<TasksView>,
    overview: Entity<OverviewView>,
    wsl_view: Entity<WslView>,
    distro_details: Option<Entity<DistroDetailsView>>,
    distro_details_subscription: Option<Subscription>,
    wslc_view: Entity<WslcView>,
    _wslc_sync: Entity<WslcSynchronization>,
    terminal_dock: Entity<IntegratedTerminalDock>,
    install_location: Option<Entity<InstallLocationEditor>>,
    settings_page: SettingsPage,
    settings_scroll: ScrollHandle,
    about_scroll: ScrollHandle,
    desktop_preferences: Option<Entity<DesktopPreferences>>,
    wsl_config_editor: Option<Entity<ConfigEditor>>,
    wslc_config_editor: Option<Entity<ConfigEditor>>,
    collapsed: bool,
    drafts: Vec<Weak<DraftState>>,
    subscriptions: Vec<Subscription>,
    startup_warnings: Vec<PersistenceWarning>,
    startup_error: Option<DomainError>,
    wsl_poll: Option<GpuiTask<()>>,
    managed_close: bool,
    close_intent: CloseIntent,
}

impl gpui_kit::EventEmitter<MainWindowEvent> for MainWindowView {}

impl MainWindowView {
    pub fn new(
        coordinator: Entity<AppCoordinator>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let stores = coordinator.read(cx).stores().clone();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let prefs = stores.settings().read(cx).preferences().clone();
        let search = cx.new(|cx| CommandState::new(window, cx));
        let language = cx.new(|cx| {
            SelectState::new(
                language_items(),
                Some(IndexPath::new(0).row(language_ix(prefs.locale_preference))),
                window,
                cx,
            )
        });
        let (font_choices, initial_font_ix) = font_items(prefs.ui_font_family.as_deref(), cx);
        let ui_font = cx.new(|cx| {
            SelectState::new(
                font_choices,
                Some(IndexPath::new(0).row(initial_font_ix)),
                window,
                cx,
            )
            .searchable(true)
        });
        let terminal_profile = cx.new(|cx| {
            SelectState::new(
                terminal_profile_items(),
                Some(IndexPath::new(0).row(terminal_profile_ix(&prefs.terminal_profile))),
                window,
                cx,
            )
        });
        let initial_registry = prefs.default_image_registry.unwrap_or_default();
        let image_registry = cx.new(|cx| {
            let mut state =
                InputState::new(window, cx).placeholder(tr!("settings.image_registry_placeholder"));
            state.set_value(initial_registry, window, cx);
            state
        });
        let wsl_for_terminal = stores.wsl().clone();
        let terminal_dock = cx.new(move |cx| IntegratedTerminalDock::new(wsl_for_terminal, cx));
        let tasks = cx.new(|cx| TasksView::new(stores.clone(), window, cx));
        let overview = cx.new(|cx| OverviewView::new(coordinator.clone(), window, cx));
        let wsl_view = cx.new(|cx| WslView::new(coordinator.clone(), window, cx));
        let wslc_sync = cx.new(|cx| WslcSynchronization::new(coordinator.clone(), window, cx));
        let session = cx.new(|cx| SelectState::new(session_items(&stores, cx), None, window, cx));
        let wslc_view = cx.new(|cx| {
            WslcView::new(
                coordinator.clone(),
                wslc_sync.clone(),
                session.clone(),
                window,
                cx,
            )
        });
        let weak = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            weak.update(cx, |this, cx| {
                if this.managed_close {
                    cx.emit(MainWindowEvent::CloseRequested);
                    false
                } else {
                    this.request_close(window, cx)
                }
            })
            .unwrap_or(true)
        });
        let mut this = Self {
            coordinator,
            stores,
            focus,
            search,
            language,
            ui_font,
            terminal_profile,
            image_registry,
            image_registry_draft: None,
            image_registry_error: None,
            session,
            tasks,
            overview,
            wsl_view,
            distro_details: None,
            distro_details_subscription: None,
            wslc_view,
            _wslc_sync: wslc_sync,
            terminal_dock,
            install_location: None,
            settings_page: SettingsPage::General,
            settings_scroll: ScrollHandle::default(),
            about_scroll: ScrollHandle::default(),
            desktop_preferences: None,
            wsl_config_editor: None,
            wslc_config_editor: None,
            collapsed: false,
            drafts: Vec::new(),
            subscriptions: Vec::new(),
            startup_warnings: Vec::new(),
            startup_error: None,
            environment_error: None,
            wsl_poll: None,
            managed_close: false,
            close_intent: CloseIntent::Quit,
        };
        this.register_subscriptions(window, cx);
        this.image_registry_draft = Some(this.register_draft());
        let draft = this.register_draft();
        this.install_location = Some(cx.new(|cx| {
            InstallLocationEditor::new(
                "settings-install-root",
                this.stores.clone(),
                Some(draft),
                window,
                cx,
            )
        }));
        this.sync_session(window, cx);
        this.sync_desktop_preferences(window, cx);
        this.sync_distro_details(window, cx);
        this.sync_wsl_polling(window, cx);
        window.set_window_title(&this.window_title(cx));
        this
    }

    fn register_subscriptions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let window_id = window.window_handle().window_id();
        self.subscriptions = vec![
            cx.subscribe_in(&self.overview, window, |this, _, event, window, cx| {
                this.on_overview_action(event, window, cx)
            }),
            cx.subscribe_in(
                &self.wslc_view,
                window,
                |this, _, event: &ResourceRequested, window, cx| {
                    this.open_resource_dialog(event.clone(), window, cx)
                },
            ),
            cx.subscribe_in(
                &self.wslc_view,
                window,
                |this, _, event: &RunRequested, window, cx| {
                    let draft = this.register_draft();
                    wslc::open_run_dialog(
                        this.coordinator.clone(),
                        event.clone(),
                        draft,
                        window,
                        cx,
                    );
                },
            ),
            cx.observe_window_activation(window, Self::sync_wsl_polling),
            cx.observe_window_visibility(window, |this, _, window, cx| {
                this.sync_wsl_polling(window, cx)
            }),
            cx.observe_in(self.stores.navigation(), window, |this, _, window, cx| {
                this.sync_desktop_preferences(window, cx);
                this.sync_distro_details(window, cx);
                this.sync_session(window, cx);
                window.set_window_title(&this.window_title(cx));
                cx.notify();
            }),
            cx.observe_in(self.stores.wsl(), window, |this, _, window, cx| {
                this.clear_recovered_environment(cx);
                this.sync_distro_details(window, cx);
                cx.notify();
            }),
            cx.observe_in(self.stores.wslc(), window, |this, _, window, cx| {
                this.clear_recovered_environment(cx);
                this.sync_session(window, cx);
                cx.notify();
            }),
            cx.observe(self.stores.tasks(), |_, _, cx| cx.notify()),
            cx.subscribe_in(&self.coordinator, window, |this, _, event, window, cx| {
                this.on_diagnostic_event(event, window, cx)
            }),
            cx.observe_in(self.stores.settings(), window, |this, _, window, cx| {
                this.on_settings_changed(window, cx)
            }),
            cx.subscribe_in(
                &self.wsl_view,
                window,
                |this, _, event: &InstallRequested, window, cx| {
                    this.open_install_dialog(*event, window, cx)
                },
            ),
            cx.subscribe_in(
                &self.wsl_view,
                window,
                |this, _, event: &DetailsRequested, window, cx| {
                    this.navigate_with(None, window, cx, |s| s.distro = Some(event.0.name.clone()));
                },
            ),
            cx.subscribe_in(
                self.stores.settings(),
                window,
                |this, _, _: &LocaleChanged, window, cx| this.sync_locale(window, cx),
            ),
            cx.subscribe(
                &self.language,
                |this, _, event: &SelectEvent<SearchableVec<SharedString>>, cx| {
                    if let SelectEvent::Confirm(Some(value)) = event {
                        let pref = match value.as_ref() {
                            "English" => LocalePreference::En,
                            "简体中文" => LocalePreference::ZhCn,
                            _ => LocalePreference::FollowSystem,
                        };
                        this.update_preferences(cx, |prefs| prefs.locale_preference = pref);
                    }
                },
            ),
            cx.subscribe(
                &self.ui_font,
                |this, _, event: &SelectEvent<SearchableVec<FontChoice>>, cx| {
                    if let SelectEvent::Confirm(Some(choice)) = event {
                        let font = choice.clone();
                        this.update_preferences(cx, |prefs| prefs.ui_font_family = font);
                    }
                },
            ),
            cx.subscribe(
                &self.terminal_profile,
                |this, _, event: &SelectEvent<SearchableVec<TerminalProfileChoice>>, cx| {
                    if let SelectEvent::Confirm(Some(profile)) = event {
                        this.update_preferences(cx, |p| p.terminal_profile = profile.clone());
                    }
                },
            ),
            cx.subscribe_in(
                &self.image_registry,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        this.image_registry_error = None;
                        this.sync_image_registry_dirty(cx);
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => this.save_image_registry(window, cx),
                    _ => {}
                },
            ),
            cx.observe(&self.terminal_dock, |_, _, cx| cx.notify()),
            cx.subscribe(&self.session, |this, _, event, cx| {
                this.on_session_change(event, cx)
            }),
            cx.on_release(move |this, cx| {
                let (dock, coordinator) = (this.terminal_dock.clone(), this.coordinator.clone());
                cx.defer(move |cx| {
                    dock.update(cx, |dock, _| dock.close_all());
                    coordinator.update(cx, |c, cx| c.close_update_window(window_id, cx));
                });
            }),
        ];
    }

    fn on_overview_action(
        &mut self,
        event: &OverviewAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            OverviewAction::Install(mode) => self.open_install_dialog(*mode, window, cx),
            OverviewAction::Pull => self.open_pull_dialog(window, cx),
            OverviewAction::Shutdown => {
                wsl::open_shutdown_dialog(self.coordinator.clone(), window, cx)
            }
            OverviewAction::Navigate(snapshot) => {
                self.request_navigation(snapshot.clone(), window, cx)
            }
            OverviewAction::OpenTask(id) => {
                self.navigate_tasks(Some(NavigationDetail::Task(*id)), window, cx)
            }
        }
    }

    fn on_settings_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (terminal_ix, ui_font_pref, expected) = {
            let prefs = self.stores.settings().read(cx).preferences();
            (
                terminal_profile_ix(&prefs.terminal_profile),
                prefs.ui_font_family.clone(),
                prefs.default_image_registry.clone().unwrap_or_default(),
            )
        };
        let (font_choices, selected_font) = font_items(ui_font_pref.as_deref(), cx);
        self.ui_font.update(cx, |state, cx| {
            state.set_items(font_choices, window, cx);
            state.set_selected_index(Some(IndexPath::new(0).row(selected_font)), window, cx);
        });
        self.terminal_profile.update(cx, |state, cx| {
            state.set_selected_index(Some(IndexPath::new(0).row(terminal_ix)), window, cx);
        });
        if !self
            .image_registry
            .read(cx)
            .focus_handle(cx)
            .is_focused(window)
            && self.image_registry.read(cx).value().as_ref() != expected
        {
            self.image_registry
                .update(cx, |state, cx| state.set_value(expected, window, cx));
            if let Some(draft) = &self.image_registry_draft {
                draft.set_dirty(false);
            }
        }
        cx.notify();
    }

    pub fn with_startup_warnings(mut self, warnings: Vec<PersistenceWarning>) -> Self {
        self.startup_warnings = warnings;
        self
    }

    pub fn with_managed_close(mut self) -> Self {
        self.managed_close = true;
        self
    }

    pub(crate) fn request_departure(
        &mut self,
        intent: CloseIntent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_intent = intent;
        if self.request_close(window, cx) {
            self.complete_close(window, cx);
        }
    }

    fn complete_close(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.managed_close {
            cx.emit(MainWindowEvent::CloseApproved(self.close_intent));
        } else {
            window.remove_window();
        }
    }

    pub(crate) fn is_departure_allowed(&self, intent: CloseIntent, cx: &App) -> bool {
        !self.has_pending_writes()
            && !self.has_unsaved_changes()
            && (intent == CloseIntent::Hide
                || (!self.stores.tasks().read(cx).is_quit_blocked()
                    && !self.stores.settings().read(cx).is_autostart_writing()))
    }

    pub fn with_startup_error(mut self, error: Option<DomainError>) -> Self {
        self.startup_error = error;
        self
    }

    fn sync_wsl_polling(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let visible = window.visibility() == WindowVisibility::Visible;
        let window_id = window.window_handle().window_id();
        self.coordinator.update(cx, |c, cx| {
            c.set_update_window_visibility(window_id, visible, cx)
        });
        if !window.is_window_active() || !visible {
            self.wsl_poll = None;
            return;
        }
        if self.wsl_poll.is_some() {
            return;
        }
        self.stores.wsl().update(cx, |s, cx| s.poll_refresh(cx));
        self.wsl_poll = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(5))
                    .await;
                if this
                    .update_in(cx, |this, window, cx| {
                        if window.is_window_active()
                            && window.visibility() == WindowVisibility::Visible
                        {
                            this.stores.wsl().update(cx, |s, cx| s.poll_refresh(cx));
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    pub fn register_draft(&mut self) -> DirtyDraft {
        let state = Rc::new(DraftState {
            dirty: Cell::new(false),
            saving: Cell::new(false),
        });
        self.drafts.retain(|draft| draft.strong_count() > 0);
        self.drafts.push(Rc::downgrade(&state));
        DirtyDraft { state }
    }
    pub fn has_unsaved_changes(&self) -> bool {
        self.drafts
            .iter()
            .filter_map(Weak::upgrade)
            .any(|draft| draft.dirty.get())
    }
    fn has_pending_writes(&self) -> bool {
        self.drafts
            .iter()
            .filter_map(Weak::upgrade)
            .any(|draft| draft.saving.get())
    }
    fn discard_drafts_for_close(&self, cx: &App) -> bool {
        if (self.close_intent == CloseIntent::Quit
            && self.stores.tasks().read(cx).is_quit_blocked())
            || self.has_pending_writes()
        {
            return false;
        }
        for draft in self.drafts.iter().filter_map(Weak::upgrade) {
            draft.dirty.set(false);
        }
        true
    }
    pub fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.close_intent == CloseIntent::Quit
            && self.stores.settings().read(cx).is_autostart_writing()
        {
            window.open_alert_dialog(cx, |dialog, _, _| {
                dialog
                    .title(tr!("desktop.window_startup"))
                    .child(tr!("desktop.startup_pending"))
            });
            return false;
        }
        if self.has_pending_writes() {
            open_notice_dialog(
                tr!("wsl_install.root"),
                tr!("wsl_install.saving_config"),
                window,
                cx,
            );
            return false;
        }
        if self.close_intent == CloseIntent::Quit && self.stores.tasks().read(cx).is_quit_blocked()
        {
            let weak = cx.entity().downgrade();
            let managed = self.managed_close;
            window.open_alert_dialog(cx, move |dialog, window, cx| {
                let dialog = dialog
                    .title(tr!("shell.active_tasks"))
                    .width(window.rem_size() * 28.)
                    .centered()
                    .child(dialog_notice(
                        IconName::TriangleAlert,
                        StatusTone::Warning,
                        tr!("shell.quit_blocked"),
                        managed.then(|| tr!("desktop.blocked_hide_hint").into()),
                        cx,
                    ));
                if !managed {
                    return dialog;
                }
                let weak = weak.clone();
                dialog.footer(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("desktop-blocked-cancel")
                                .ghost()
                                .small()
                                .label(tr!("common.cancel"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("desktop-blocked-hide")
                                .primary()
                                .small()
                                .icon(IconName::Minimize2)
                                .label(tr!("desktop.hide"))
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    let _ = weak.update(cx, |this, cx| {
                                        this.request_departure(CloseIntent::Hide, window, cx)
                                    });
                                }),
                        ),
                )
            });
            return false;
        }
        if self.guard_editors_leave(self.dirty_config_editor(cx), window, cx, |this, w, cx| {
            if this.request_close(w, cx) {
                this.complete_close(w, cx);
            }
        }) {
            return false;
        }
        if !self.has_unsaved_changes() {
            return true;
        }
        let weak = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |dialog, window, cx| {
            let weak = weak.clone();
            dialog
                .title(tr!("shell.unsaved_title"))
                .width(window.rem_size() * 27.)
                .centered()
                .child(dialog_notice(
                    IconName::TriangleAlert,
                    StatusTone::Warning,
                    tr!("shell.unsaved_body"),
                    None,
                    cx,
                ))
                .button_props(
                    DialogButtonProps::default()
                        .show_cancel(true)
                        .ok_text(tr!("common.discard"))
                        .ok_variant(ButtonVariant::Danger)
                        .cancel_text(tr!("common.keep_editing")),
                )
                .on_ok(move |_, window, cx| {
                    let allowed = weak
                        .update(cx, |this, cx| this.discard_drafts_for_close(cx))
                        .unwrap_or(false);
                    if !allowed {
                        window.push_notification(
                            Notification::warning(tr!("shell.quit_blocked")),
                            cx,
                        );
                        return false;
                    }
                    let _ = weak.update(cx, |this, cx| this.complete_close(window, cx));
                    true
                })
        });
        false
    }

    fn window_title(&self, cx: &App) -> String {
        tr!("shell.title", page = self.page_title(cx))
    }
    fn sync_distro_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.stores.navigation().read(cx).snapshot().distro.clone();
        if selected.is_none()
            && let Some(details) = &self.distro_details
            && details
                .read(cx)
                .editor()
                .is_some_and(|editor| editor.read(cx).is_dirty())
        {
            details.update(cx, |details, cx| details.synchronize(None, cx));
            return;
        }
        let current = selected.as_deref().and_then(|name| {
            self.stores
                .wsl()
                .read(cx)
                .snapshot()
                .distros
                .iter()
                .find(|distro| distro.name == name)
                .cloned()
        });
        if let Some(details) = &self.distro_details
            && selected.as_deref() == Some(details.read(cx).distro().name.as_str())
        {
            details.update(cx, |details, cx| details.synchronize(current.as_ref(), cx));
            return;
        }
        if let Some(distro) = current {
            let draft = self.register_draft();
            let coordinator = self.coordinator.clone();
            let details =
                cx.new(|_| DistroDetailsView::new(coordinator, distro, self.stores.clone(), draft));
            self.distro_details_subscription = Some(cx.subscribe_in(
                &details,
                window,
                |this, _, _: &DistroListRequested, window, cx| {
                    this.navigate_with(None, window, cx, |snapshot| snapshot.distro = None);
                },
            ));
            self.distro_details = Some(details);
        } else {
            self.distro_details = None;
            self.distro_details_subscription = None;
        }
    }
    fn page_title(&self, cx: &App) -> String {
        let nav = self.stores.navigation().read(cx);
        tr!(destination_key(nav.route(), nav.snapshot().wslc_page))
    }
    fn sync_locale(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.set_window_title(&self.window_title(cx));
        let (lang_ix, ui_font_pref, terminal_ix) = {
            let prefs = self.stores.settings().read(cx).preferences();
            (
                language_ix(prefs.locale_preference),
                prefs.ui_font_family.clone(),
                terminal_profile_ix(&prefs.terminal_profile),
            )
        };
        self.language.update(cx, |state, cx| {
            state.set_items(language_items(), window, cx);
            state.set_selected_index(Some(IndexPath::new(0).row(lang_ix)), window, cx);
        });
        let (font_choices, selected_font) = font_items(ui_font_pref.as_deref(), cx);
        self.ui_font.update(cx, |state, cx| {
            state.set_items(font_choices, window, cx);
            state.set_selected_index(Some(IndexPath::new(0).row(selected_font)), window, cx);
        });
        self.terminal_profile.update(cx, |state, cx| {
            state.set_items(terminal_profile_items(), window, cx);
            state.set_selected_index(Some(IndexPath::new(0).row(terminal_ix)), window, cx);
        });
        self.image_registry.update(cx, |state, cx| {
            state.set_placeholder(tr!("settings.image_registry_placeholder"), window, cx);
        });
        self.sync_session(window, cx);
        cx.notify();
    }
    fn sync_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = session_items(&self.stores, cx);
        let selected = self.stores.navigation().read(cx).snapshot().session.clone();
        self.session.update(cx, |state, cx| {
            state.set_items(items, window, cx);
            match selected {
                Some(value) => state.set_selected_value(&value.into(), window, cx),
                None => state.set_selected_index(None, window, cx),
            }
        });
    }
    fn set_selected_session(&self, session: Option<String>, cx: &mut Context<Self>) {
        self.stores.navigation().update(cx, |store, cx| {
            let mut snapshot = store.snapshot().clone();
            snapshot.session = session;
            store.set_snapshot(snapshot, cx);
        });
    }
    fn on_session_change(
        &mut self,
        event: &SelectEvent<SearchableVec<SessionChoice>>,
        cx: &mut Context<Self>,
    ) {
        let SelectEvent::Confirm(value) = event;
        self.set_selected_session(value.as_ref().map(ToString::to_string), cx);
    }
    fn update_preferences(&self, cx: &mut Context<Self>, mutate: impl FnOnce(&mut AppSettings)) {
        self.stores.settings().update(cx, |store, cx| {
            let mut preferences = store.preferences().clone();
            mutate(&mut preferences);
            store.set_preferences(preferences, cx);
        });
    }
    fn open_install_dialog(
        &mut self,
        mode: InstallRequested,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self.register_draft();
        wsl::open_install_dialog(self.coordinator.clone(), mode, draft, window, cx);
    }
    fn open_resource_dialog(
        &mut self,
        request: ResourceRequested,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self.register_draft();
        wslc::open_resource_dialog(self.coordinator.clone(), request, draft, window, cx);
    }
    fn open_pull_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.stores.settings().read(cx).preferences().hide_wslc_nav {
            return;
        }
        let selected = self
            .stores
            .navigation()
            .read(cx)
            .snapshot()
            .session
            .as_deref();
        if let Some(request) = self.stores.wslc().read(cx).pull_request(selected) {
            self.open_resource_dialog(request, window, cx);
        }
    }
    fn config_editors(&self, cx: &App) -> Vec<Entity<ConfigEditor>> {
        self.wsl_config_editor
            .iter()
            .chain(self.wslc_config_editor.iter())
            .cloned()
            .chain(
                self.distro_details
                    .as_ref()
                    .and_then(|details| details.read(cx).editor()),
            )
            .collect()
    }
    fn dirty_config_editor(&self, cx: &App) -> Option<Entity<ConfigEditor>> {
        self.config_editors(cx)
            .into_iter()
            .find(|editor| editor.read(cx).is_dirty())
    }
    fn guard_editors_leave(
        &self,
        config_editor: Option<Entity<ConfigEditor>>,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_continue: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> bool {
        type LeaveCallback = Rc<dyn Fn(&mut Window, &mut App)>;
        let weak = cx.entity().downgrade();
        let resume: LeaveCallback = Rc::new(move |window, cx| {
            let _ = weak.update(cx, |this, cx| on_continue(this, window, cx));
        });
        if let Some(editor) = config_editor {
            editor.update(cx, |editor, cx| editor.request_leave(resume, window, cx));
            return true;
        }
        if let Some(editor) = self
            .install_location
            .clone()
            .filter(|editor| editor.read(cx).is_dirty(cx))
        {
            editor.update(cx, |editor, cx| editor.request_leave(resume, window, cx));
            return true;
        }
        false
    }
    fn request_navigation(
        &mut self,
        snapshot: NavigationSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request_navigation_detail(snapshot, None, window, cx);
    }
    fn navigate_with(
        &mut self,
        detail: Option<NavigationDetail>,
        window: &mut Window,
        cx: &mut Context<Self>,
        mutate: impl FnOnce(&mut NavigationSnapshot),
    ) {
        let mut snapshot = self.stores.navigation().read(cx).snapshot().clone();
        mutate(&mut snapshot);
        self.request_navigation_detail(snapshot, detail, window, cx);
    }
    fn navigate_tasks(
        &mut self,
        detail: Option<NavigationDetail>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.navigate_with(detail, window, cx, |snapshot| snapshot.route = Route::Tasks);
    }
    fn request_navigation_detail(
        &mut self,
        snapshot: NavigationSnapshot,
        detail: Option<NavigationDetail>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.stores.navigation().read(cx).snapshot() == &snapshot
            && !(snapshot.distro.is_none() && self.distro_details.is_some())
            && detail.is_none()
        {
            return;
        }
        if self.has_pending_writes() {
            open_notice_dialog(
                tr!("config.saving_title"),
                tr!("config.saving_body"),
                window,
                cx,
            );
            return;
        }
        let (next_snapshot, next_detail) = (snapshot.clone(), detail.clone());
        if self.guard_editors_leave(
            self.dirty_config_editor(cx),
            window,
            cx,
            move |this, w, cx| {
                this.request_navigation_detail(next_snapshot.clone(), next_detail.clone(), w, cx);
            },
        ) {
            return;
        }
        if snapshot.distro.is_none() {
            self.distro_details = None;
            self.distro_details_subscription = None;
            cx.notify();
        }
        self.stores
            .navigation()
            .update(cx, |store, cx| store.set_snapshot(snapshot, cx));
        match detail {
            Some(NavigationDetail::Command(id)) => self
                .tasks
                .update(cx, |tasks, cx| tasks.reveal_command(id, window, cx)),
            Some(NavigationDetail::Task(id)) => self
                .tasks
                .update(cx, |tasks, cx| tasks.reveal_task(id, window, cx)),
            Some(NavigationDetail::Settings(page)) => self.apply_settings_page(page, window, cx),
            Some(NavigationDetail::Resource(kind, id)) => self
                .wslc_view
                .update(cx, |view, cx| view.reveal_resource(kind, &id, window, cx)),
            None => {}
        }
    }
    fn on_diagnostic_event(
        &mut self,
        event: &CoordinatorEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.visibility() != WindowVisibility::Visible {
            return;
        }
        match event {
            CoordinatorEvent::OperationFailed { error, task } => {
                task_ui::notify_error(error.clone(), *task, window, cx)
            }
            CoordinatorEvent::ShowErrorDetails { error, task } => {
                task_ui::open_error_details(error.clone(), *task, window, cx)
            }
            CoordinatorEvent::EnvironmentError(error) => {
                self.environment_error = Some(error.clone());
                cx.notify();
            }
            CoordinatorEvent::ShowCommandLog(id) => {
                self.navigate_tasks(Some(NavigationDetail::Command(*id)), window, cx)
            }
            CoordinatorEvent::ShowTask(id) => {
                self.navigate_tasks(Some(NavigationDetail::Task(*id)), window, cx)
            }
            CoordinatorEvent::OpenStorageSettings => self.navigate_with(
                Some(NavigationDetail::Settings(SettingsPage::General)),
                window,
                cx,
                |s| s.route = Route::Settings,
            ),
            CoordinatorEvent::OpenWslcSettings => self.navigate_with(
                Some(NavigationDetail::Settings(SettingsPage::WslcSettings)),
                window,
                cx,
                |s| s.route = Route::Settings,
            ),
            CoordinatorEvent::OpenWslDisks => {
                self.navigate(Route::Wsl, WslcPage::Containers, window, cx)
            }
            CoordinatorEvent::HideWslc => {
                self.update_preferences(cx, |prefs| prefs.hide_wslc_nav = true)
            }
            CoordinatorEvent::UpdateWsl | CoordinatorEvent::EnableWsl => {
                let action = if matches!(event, CoordinatorEvent::EnableWsl) {
                    ElevatedAction::EnableWslFeatures
                } else {
                    ElevatedAction::WslUpdate
                };
                wsl::dialog::open_dialog(
                    self.coordinator.clone(),
                    wsl::dialog::DialogAction::Elevate(action),
                    window,
                    cx,
                );
            }
            CoordinatorEvent::OpenIntegratedTerminal(target) => {
                self.terminal_dock
                    .update(cx, |dock, cx| dock.open(target.clone(), window, cx));
                cx.notify();
            }
            CoordinatorEvent::ShowUpdateDialog(release)
                if self.stores.navigation().read(cx).route() == Route::Settings
                    && self.settings_page == SettingsPage::About =>
            {
                crate::features::settings::open_release_notes((**release).clone(), window, cx);
            }
            _ => {}
        }
    }
    fn clear_recovered_environment(&mut self, cx: &App) {
        let recovered = self
            .environment_error
            .as_ref()
            .is_some_and(|error| match error.kind() {
                ErrorKind::WslNotInstalled | ErrorKind::WslServiceUnavailable => {
                    self.stores.wsl().read(cx).snapshot().environment == WslEnvironment::Ready
                }
                ErrorKind::WslcNotInstalled | ErrorKind::WslcDisabledByPolicy => matches!(
                    self.stores.wslc().read(cx).snapshot().environment,
                    WslcEnvironment::Ready | WslcEnvironment::Standby
                ),
                _ => false,
            });
        if recovered {
            self.environment_error = None;
        }
    }
    fn navigate(
        &mut self,
        route: Route,
        page: WslcPage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.navigate_with(None, window, cx, |snapshot| {
            snapshot.route = route;
            snapshot.wslc_page = page;
            if route == Route::Wsl {
                snapshot.distro = None;
            }
        });
    }
    fn navigate_or_refresh(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) {
        if self.stores.navigation().read(cx).route() == route {
            match route {
                Route::Overview => self.refresh(&Refresh, window, cx),
                Route::Wsl => self.stores.wsl().update(cx, |s, cx| s.request_refresh(cx)),
                Route::Wslc => self.stores.wslc().update(cx, |s, cx| s.request_refresh(cx)),
                _ => {}
            }
        } else {
            self.navigate(route, WslcPage::Containers, window, cx);
        }
    }
    fn toggle_theme(&mut self, _: &ToggleTheme, _: &mut Window, cx: &mut Context<Self>) {
        let pref = if cx.theme().is_dark() {
            ThemePreference::Light
        } else {
            ThemePreference::Dark
        };
        self.set_theme_preference(pref, cx);
    }
    fn set_theme_preference(&mut self, preference: ThemePreference, cx: &mut Context<Self>) {
        if self
            .stores
            .settings()
            .read(cx)
            .preferences()
            .theme_preference
            != preference
        {
            self.update_preferences(cx, |prefs| prefs.theme_preference = preference);
        }
    }
    fn toggle_sidebar(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
        self.collapsed = !self.collapsed;
        cx.notify();
    }
    fn default_wsl_distro(&self, cx: &App) -> Option<WslDistro> {
        let snapshot = self.stores.wsl().read(cx).snapshot();
        if snapshot.environment != WslEnvironment::Ready {
            return None;
        }
        snapshot
            .distros
            .iter()
            .find(|d| d.is_default && command_available(d, DistroCommand::Terminal))
            .or_else(|| {
                snapshot
                    .distros
                    .iter()
                    .find(|d| command_available(d, DistroCommand::Terminal))
            })
            .cloned()
    }
    fn open_default_terminal(&mut self, cx: &mut Context<Self>) {
        let Some(distro) = self.default_wsl_distro(cx) else {
            return;
        };
        let _ = self.coordinator.update(cx, |c, cx| {
            c.instant_wsl(
                distro,
                DistroCommand::Terminal,
                WslConfirmation::default(),
                cx,
            )
        });
    }
    fn toggle_terminal(&mut self, _: &ToggleTerminal, window: &mut Window, cx: &mut Context<Self>) {
        if self.terminal_dock.read(cx).has_tabs() {
            self.terminal_dock
                .update(cx, |dock, cx| dock.toggle_visible(window, cx));
            cx.notify();
        } else {
            self.open_default_terminal(cx);
        }
    }
    fn refresh(&mut self, _: &Refresh, window: &mut Window, cx: &mut Context<Self>) {
        match self.stores.navigation().read(cx).route() {
            Route::Overview => self
                .overview
                .update(cx, |view, cx| view.refresh(window, cx)),
            Route::Wsl => self.stores.wsl().update(cx, |s, cx| s.request_refresh(cx)),
            Route::Wslc => self.stores.wslc().update(cx, |s, cx| s.request_refresh(cx)),
            _ => {
                self.stores.wsl().update(cx, |s, cx| s.request_refresh(cx));
                self.stores.wslc().update(cx, |s, cx| s.request_refresh(cx));
            }
        }
    }

    fn execute_search_destination(
        &mut self,
        destination: SearchDestination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match destination {
            SearchDestination::Route(route, page) => self.navigate(route, page, window, cx),
            SearchDestination::Distro(name) => self.navigate_with(None, window, cx, |s| {
                s.route = Route::Wsl;
                s.distro = Some(name);
            }),
            SearchDestination::Session(name) => self.navigate_with(None, window, cx, |s| {
                s.route = Route::Wslc;
                s.session = Some(name);
            }),
            SearchDestination::Theme => self.toggle_theme(&ToggleTheme, window, cx),
            SearchDestination::Resource { session, kind, id } => {
                let container = (kind == WslcResourceKind::Container).then(|| id.clone());
                self.navigate_with(
                    Some(NavigationDetail::Resource(kind, id)),
                    window,
                    cx,
                    move |s| {
                        s.route = Route::Wslc;
                        s.session = Some(session);
                        s.wslc_page = resource_page(kind);
                        s.container = container;
                    },
                );
            }
            SearchDestination::Refresh => self.refresh(&Refresh, window, cx),
            SearchDestination::ToggleSidebar => self.toggle_sidebar(&ToggleSidebar, window, cx),
            SearchDestination::ToggleTerminal => self.toggle_terminal(&ToggleTerminal, window, cx),
            SearchDestination::OpenDefaultTerminal => self.open_default_terminal(cx),
            SearchDestination::Install(mode) => self.open_install_dialog(mode, window, cx),
            SearchDestination::PullImage => self.open_pull_dialog(window, cx),
        }
    }

    fn show_search(&mut self, _: &ShowSearch, window: &mut Window, cx: &mut Context<Self>) {
        self.search
            .update(cx, |state, cx| state.set_query("", window, cx));
        let weak = cx.entity().downgrade();
        let state = self.search.clone();
        let width = window.rem_size() * 34.;
        window.open_dialog(cx, move |dialog, _, _| {
            let (state, weak) = (state.clone(), weak.clone());
            dialog.w(width).content(move |content, _, cx| {
                let Some(view) = weak.upgrade() else {
                    return content;
                };
                let groups = view.read(cx).search_groups(cx);
                let destinations: Vec<Vec<SearchDestination>> = groups
                    .iter()
                    .map(|g| g.entries.iter().map(|e| e.destination.clone()).collect())
                    .collect();
                let mut command = Command::new(&state)
                    .placeholder(tr!("shell.search_placeholder"))
                    .empty(|_, _, _| div().p_4().child(tr!("shell.search_empty")))
                    .footer(|_, _, cx| {
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .px_3()
                            .py_1p5()
                            .border_t_1()
                            .border_color(cx.theme().border)
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(tr!("shell.search_footer_hint"))
                    });
                for group in groups {
                    let mut cmd_group = CommandGroup::new().label(group.label);
                    for entry in group.entries {
                        let mut item = CommandItem::new().label(entry.label).icon(entry.icon);
                        if !entry.keywords.is_empty() {
                            item = item.keywords(entry.keywords);
                        }
                        cmd_group = cmd_group.item(item);
                    }
                    command = command.group(cmd_group);
                }
                let weak = weak.clone();
                content.child(
                    div()
                        .id("global-search")
                        .test_support()
                        .child(command.on_confirm(move |path, window, cx| {
                            window.close_dialog(cx);
                            if let Some(dest) = destinations
                                .get(path.section)
                                .and_then(|section| section.get(path.row))
                                .cloned()
                            {
                                let _ = weak.update(cx, |this, cx| {
                                    this.execute_search_destination(dest, window, cx)
                                });
                            }
                        })),
                )
            })
        });
        self.search.update(cx, |state, cx| state.focus(window, cx));
    }
    fn search_groups(&self, cx: &App) -> Vec<SearchGroup> {
        let hidden = self.stores.settings().read(cx).preferences().hide_wslc_nav;
        let mut groups = Vec::new();
        let nav = DESTINATIONS
            .iter()
            .copied()
            .filter(|(_, route, _, _)| !hidden || *route != Route::Wslc)
            .map(|(_, route, page, icon)| {
                search_entry(
                    tr!(destination_key(route, page)),
                    icon,
                    &[],
                    SearchDestination::Route(route, page),
                )
            })
            .collect();
        push_search_group(&mut groups, tr!("shell.search_group_navigation"), nav);
        let distros = self
            .stores
            .wsl()
            .read(cx)
            .snapshot()
            .distros
            .iter()
            .map(|d| SearchEntry {
                label: d.name.clone(),
                icon: IconName::Terminal,
                keywords: d
                    .base_path
                    .as_ref()
                    .map(|p| vec![p.display().to_string()])
                    .unwrap_or_default(),
                destination: SearchDestination::Distro(d.name.clone()),
            })
            .collect();
        push_search_group(&mut groups, tr!("shell.search_group_distros"), distros);
        if !hidden {
            let store = self.stores.wslc().read(cx);
            let sessions = store
                .snapshot()
                .sessions
                .iter()
                .map(|s| {
                    search_entry(
                        s.id.clone(),
                        IconName::Boxes,
                        &[],
                        SearchDestination::Session(s.id.clone()),
                    )
                })
                .collect();
            push_search_group(&mut groups, tr!("shell.search_group_sessions"), sessions);
            let mut resources = Vec::new();
            for session in store.snapshot().sessions.iter().filter(|s| s.is_accessible) {
                for resource in store.resources(&session.id).unwrap_or_default() {
                    let page = resource_page(resource.kind);
                    let icon = match page {
                        WslcPage::Containers => IconName::Boxes,
                        WslcPage::Images => IconName::HardDrive,
                        WslcPage::Volumes => IconName::Folder,
                        WslcPage::Networks => IconName::Globe,
                        WslcPage::Registries => IconName::KeyRound,
                    };
                    resources.push(SearchEntry {
                        label: tr!(
                            "shell.search_resource",
                            name = resource.name,
                            kind = tr!(destination_key(Route::Wslc, page)),
                            session = session.id
                        ),
                        icon,
                        keywords: vec![resource.name.clone(), session.id.clone()],
                        destination: SearchDestination::Resource {
                            session: session.id.clone(),
                            kind: resource.kind,
                            id: wslc::resource_selection_id(resource).to_owned(),
                        },
                    });
                }
            }
            push_search_group(&mut groups, tr!("shell.search_group_resources"), resources);
        }
        let has_default = self.default_wsl_distro(cx).is_some();
        let wsl_ready = self.stores.wsl().read(cx).snapshot().environment == WslEnvironment::Ready;
        let wslc_avail = !hidden
            && matches!(
                self.stores.wslc().read(cx).snapshot().environment,
                WslcEnvironment::Ready | WslcEnvironment::Standby
            );
        let theme_icon = if cx.theme().is_dark() {
            IconName::Sun
        } else {
            IconName::Moon
        };
        let mut actions = Vec::new();
        let mut add = |cond: bool, label: String, icon: IconName, kw: &[&str], dest| {
            if cond {
                actions.push(search_entry(label, icon, kw, dest));
            }
        };
        add(
            has_default,
            tr!("shell.open_terminal_default"),
            IconName::Terminal,
            &["terminal", "shell"],
            SearchDestination::OpenDefaultTerminal,
        );
        add(
            wsl_ready,
            tr!("wsl.install_online"),
            IconName::Download,
            &["install", "distro"],
            SearchDestination::Install(InstallRequested::Online),
        );
        add(
            wsl_ready,
            tr!("wsl.import_local"),
            IconName::Upload,
            &["import", "tar", "vhdx"],
            SearchDestination::Install(InstallRequested::Local),
        );
        add(
            wslc_avail,
            tr!("overview.pull_image"),
            IconName::Download,
            &["pull", "image", "wslc"],
            SearchDestination::PullImage,
        );
        add(
            true,
            tr!("shell.toggle_sidebar"),
            IconName::PanelLeftClose,
            &["sidebar", "ctrl+b"],
            SearchDestination::ToggleSidebar,
        );
        add(
            self.terminal_dock.read(cx).has_tabs() || has_default,
            tr!("shell.terminal_toggle"),
            IconName::Terminal,
            &["terminal", "dock"],
            SearchDestination::ToggleTerminal,
        );
        add(
            true,
            tr!("shell.toggle_theme"),
            theme_icon,
            &["theme", "dark", "light"],
            SearchDestination::Theme,
        );
        add(
            true,
            tr!("common.refresh"),
            IconName::RefreshCw,
            &["refresh", "reload", "f5"],
            SearchDestination::Refresh,
        );
        push_search_group(&mut groups, tr!("shell.search_group_actions"), actions);
        groups
    }

    fn engine_status(&self, cx: &App) -> EngineStatus {
        let wsl = self.stores.wsl().read(cx).snapshot();
        let wslc = self.stores.wslc().read(cx).snapshot();
        let wsl_running = wsl
            .distros
            .iter()
            .filter(|d| d.state == DistroState::Running)
            .count();
        let wslc_running = wslc.sessions.iter().filter(|s| s.is_active).count();
        let (wsl_tone, wsl_label) = match wsl.environment {
            WslEnvironment::Ready => (StatusTone::Success, tr!("shell.engine_ready")),
            WslEnvironment::NotInstalled => (StatusTone::Muted, tr!("common.not_detected")),
            WslEnvironment::ServiceUnavailable => (StatusTone::Danger, tr!("common.not_available")),
        };
        let (wslc_tone, wslc_label) = match wslc.environment {
            WslcEnvironment::Ready => (StatusTone::Success, tr!("shell.engine_ready")),
            WslcEnvironment::NotInstalled => (StatusTone::Muted, tr!("common.not_detected")),
            WslcEnvironment::Standby => (StatusTone::Warning, tr!("shell.engine_standby")),
            WslcEnvironment::DisabledByPolicy
            | WslcEnvironment::UnsupportedVersion
            | WslcEnvironment::ServiceUnavailable
            | WslcEnvironment::PermissionDenied => {
                (StatusTone::Danger, tr!("common.not_available"))
            }
        };
        let wsl_tooltip = tr!(
            "shell.wsl_engine_tooltip",
            status = wsl_label,
            running = wsl_running,
            total = wsl.distros.len()
        );
        let wslc_tooltip = tr!(
            "shell.wslc_engine_tooltip",
            status = wslc_label,
            running = wslc_running,
            total = wslc.sessions.len()
        );
        EngineStatus {
            wsl: EngineBadge {
                tone: wsl_tone,
                label: wsl_label,
                running: wsl_running,
                total: wsl.distros.len(),
                tooltip: wsl_tooltip,
            },
            wslc: EngineBadge {
                tone: wslc_tone,
                label: wslc_label,
                running: wslc_running,
                total: wslc.sessions.len(),
                tooltip: wslc_tooltip,
            },
        }
    }

    fn render_engine_tag(
        &self,
        id: &'static str,
        prefix: &str,
        target: Route,
        badge: &EngineBadge,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected = self.stores.navigation().read(cx).route() == target;
        let tooltip = badge.tooltip.clone();
        status_pill_button(
            id,
            badge.tone,
            format!("{prefix}: {}", badge.label),
            selected,
            cx,
        )
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.navigate_or_refresh(target, window, cx);
        }))
        .test_support()
    }

    fn render_title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let route = self.stores.navigation().read(cx).route();
        let hidden = self.stores.settings().read(cx).preferences().hide_wslc_nav;
        let engines = self.engine_status(cx);
        let (active_record, active) = {
            let records = self.stores.tasks().read(cx);
            let mut active_iter = records
                .records()
                .iter()
                .filter(|record| task::is_active(record.state));
            let first = active_iter.next().map(|record| record.id);
            (first, usize::from(first.is_some()) + active_iter.count())
        };
        let active_tasks_btn = icon_action_button(
            "active-tasks",
            IconName::ListTodo,
            tr!("shell.active_tasks"),
            tr!("shell.active_tasks"),
        )
        .small()
        .selected(route == Route::Tasks)
        .label(active.to_string())
        .when(active > 0, |btn| btn.outline())
        .on_click(cx.listener(move |this, _, window, cx| {
            this.navigate_tasks(active_record.map(NavigationDetail::Task), window, cx);
        }));
        let is_dark = cx.theme().is_dark();
        let brand = interactive_chip(
            "brand",
            route == Route::Overview,
            (0.18, 0.10),
            tr!("shell.overview"),
            cx,
        )
        .gap_2()
        .flex_shrink_0()
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .on_click(cx.listener(|this, _, window, cx| {
            this.navigate_or_refresh(Route::Overview, window, cx);
        }))
        .child(brand_emblem(crate::app_logo()))
        .child(
            div()
                .font_semibold()
                .text_sm()
                .text_color(cx.theme().foreground)
                .child("WSLDesktop"),
        )
        .test_support();
        let sidebar_btn = icon_action_button(
            "toggle-sidebar",
            if self.collapsed {
                IconName::PanelLeftOpen
            } else {
                IconName::PanelLeftClose
            },
            tr!("shell.toggle_sidebar"),
            if self.collapsed {
                tr!("shell.expand_sidebar")
            } else {
                tr!("shell.collapse_sidebar")
            },
        )
        .small()
        .selected(self.collapsed)
        .on_click(
            cx.listener(|this, _, window, cx| this.toggle_sidebar(&ToggleSidebar, window, cx)),
        );
        let theme_btn = icon_action_button(
            "toggle-theme",
            if is_dark {
                IconName::Sun
            } else {
                IconName::Moon
            },
            tr!("shell.toggle_theme"),
            if is_dark {
                tr!("shell.switch_to_light")
            } else {
                tr!("shell.switch_to_dark")
            },
        )
        .small()
        .on_click(cx.listener(|this, _, window, cx| this.toggle_theme(&ToggleTheme, window, cx)));
        TitleBar::new().child(
            h_flex()
                .id("title-controls")
                .test_support()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap_2()
                .pr_1()
                .child(brand)
                .child(title_bar_control(sidebar_btn))
                .child(div().flex_1().min_w_1())
                .child(
                    h_flex()
                        .id("engine-tags")
                        .test_support()
                        .items_center()
                        .gap_1p5()
                        .flex_shrink_0()
                        .child(self.render_engine_tag(
                            "wsl-engine-tag",
                            "WSL",
                            Route::Wsl,
                            &engines.wsl,
                            cx,
                        ))
                        .when(!hidden, |view| {
                            view.child(self.render_engine_tag(
                                "wslc-engine-tag",
                                "WSLC",
                                Route::Wslc,
                                &engines.wslc,
                                cx,
                            ))
                        }),
                )
                .child(title_bar_control(active_tasks_btn))
                .child(title_bar_control(theme_btn)),
        )
    }
    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = self.stores.navigation().read(cx).snapshot();
        let hidden = self.stores.settings().read(cx).preferences().hide_wslc_nav;
        let is_collapsed = self.collapsed;
        let wsl_snap = self.stores.wsl().read(cx).snapshot();
        let wsl_running = wsl_snap
            .distros
            .iter()
            .filter(|distro| distro.state == DistroState::Running)
            .count();
        let wsl_total = wsl_snap.distros.len();
        let wslc_store = self.stores.wslc().read(cx);
        let active_containers = wslc_store
            .snapshot()
            .sessions
            .iter()
            .filter(|session| session.is_active && session.is_accessible)
            .flat_map(|session| wslc_store.resources(&session.id).unwrap_or_default().iter())
            .filter(|resource| resource.is_running())
            .count();
        let active_tasks = self
            .stores
            .tasks()
            .read(cx)
            .records()
            .iter()
            .filter(|record| task::is_active(record.state))
            .count();
        let theme = cx.theme();
        let (search_bg, search_hover_bg) =
            (theme.sidebar_accent, theme.sidebar_accent.opacity(0.85));
        let (search_border, search_hover_border) =
            (theme.sidebar_border, theme.sidebar_primary.opacity(0.65));
        let search_fg = theme.sidebar_foreground;
        let sidebar_search = h_flex()
            .id("sidebar-search")
            .test_support()
            .w_full()
            .items_center()
            .justify_between()
            .gap_2()
            .px_2p5()
            .py_1p5()
            .rounded(theme.radius)
            .bg(search_bg)
            .border_1()
            .border_color(search_border)
            .text_xs()
            .text_color(search_fg.opacity(0.82))
            .hover(move |s| s.bg(search_hover_bg).border_color(search_hover_border))
            .tooltip(|window, cx| {
                Tooltip::new(format!("{} (Ctrl+K)", tr!("shell.search_placeholder")))
                    .build(window, cx)
            })
            .on_click(cx.listener(|this, _, window, cx| {
                this.show_search(&ShowSearch, window, cx);
            }))
            .child(
                h_flex()
                    .items_center()
                    .gap_1p5()
                    .min_w_0()
                    .child(
                        Icon::new(IconName::Search)
                            .xsmall()
                            .text_color(search_fg.opacity(0.75)),
                    )
                    .when(!is_collapsed, |el| {
                        el.child(div().truncate().child(tr!("shell.search_trigger")))
                    }),
            )
            .when(!is_collapsed, |el| {
                el.child(
                    div()
                        .px_1p5()
                        .py_0p5()
                        .rounded(theme.radius)
                        .bg(theme.sidebar)
                        .border_1()
                        .border_color(search_border)
                        .font_family(theme.mono_font_family.clone())
                        .text_xs()
                        .text_color(search_fg.opacity(0.72))
                        .flex_shrink_0()
                        .child("Ctrl+K"),
                )
            });
        let mut sidebar = Sidebar::new("sidebar")
            .w(rems(14.5))
            .collapsible(SidebarCollapsible::Icon)
            .collapsed(is_collapsed)
            .header(sidebar_search);
        for (label, routes) in [
            (tr!("shell.workspace"), &[Route::Overview][..]),
            ("WSL".to_string(), &[Route::Wsl][..]),
            ("WSLC".to_string(), &[Route::Wslc][..]),
            (tr!("shell.system"), &[Route::Tasks, Route::Settings][..]),
        ] {
            if hidden && routes == [Route::Wslc] {
                continue;
            }
            let mut group = SidebarGroup::new(label);
            for &(id, route, page, icon) in DESTINATIONS.iter().filter(|d| routes.contains(&d.1)) {
                let active =
                    snapshot.route == route && (route != Route::Wslc || snapshot.wslc_page == page);
                let mut item = SidebarMenuItem::new(tr!(destination_key(route, page)))
                    .icon(icon)
                    .active(active);
                match (route, page) {
                    (Route::Wsl, _) if wsl_total > 0 => {
                        let count = format!("{wsl_running}/{wsl_total}");
                        item = item.suffix(move |_, cx| sidebar_count_label(&count, cx));
                    }
                    (Route::Wslc, WslcPage::Containers) if active_containers > 0 => {
                        let count = active_containers.to_string();
                        item = item.suffix(move |_, cx| sidebar_count_label(&count, cx));
                    }
                    (Route::Tasks, _) if active_tasks > 0 => {
                        let count = active_tasks.to_string();
                        item = item.suffix(move |_, cx| {
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded_full()
                                .bg(cx.theme().sidebar_primary)
                                .text_color(cx.theme().sidebar_primary_foreground)
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_xs()
                                .font_semibold()
                                .child(count.clone())
                        });
                    }
                    (Route::Settings, _) if self.stores.settings().read(cx).has_update_badge() => {
                        item = item.suffix(|_, cx| {
                            div()
                                .id("settings-update-badge")
                                .test_support()
                                .role(Role::Label)
                                .aria_label(tr!("settings.update_available_label"))
                                .size_2()
                                .rounded_full()
                                .bg(cx.theme().sidebar_primary)
                        });
                    }
                    _ => {}
                }
                group = group.child(NavigationItem {
                    id,
                    item: item.on_click(cx.listener(move |this, _, window, cx| {
                        this.navigate(route, page, window, cx)
                    })),
                });
            }
            sidebar = sidebar.child(group);
        }
        sidebar
    }
    fn render_status_count(
        &self,
        id: &'static str,
        target: Route,
        label: String,
        badge: &EngineBadge,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected = self.stores.navigation().read(cx).route() == target;
        let dot_tone = if badge.running > 0 {
            StatusTone::Success
        } else if target == Route::Wsl {
            StatusTone::Muted
        } else {
            StatusTone::Warning
        };
        status_bar_chip(id, selected, badge.tooltip.clone(), cx)
            .gap_1p5()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.navigate_or_refresh(target, window, cx);
            }))
            .child(status_dot(dot_tone, cx))
            .child(
                div()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_xs()
                    .text_color(if selected {
                        cx.theme().foreground
                    } else {
                        cx.theme().muted_foreground
                    })
                    .child(label),
            )
            .test_support()
    }
    fn render_status_session(
        &self,
        sessions: Vec<WslcSession>,
        selected_session: Option<String>,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let session_label = selected_session
            .as_ref()
            .map(|name| tr!("shell.session", name = name))
            .unwrap_or_else(|| tr!("shell.no_session"));
        let button = Button::new("status-session")
            .ghost()
            .xsmall()
            .selected(selected)
            .max_w(rems(15.))
            .label(session_label);
        if sessions.is_empty() {
            return button
                .tooltip(tr!("shell.open_containers"))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.navigate(Route::Wslc, WslcPage::Containers, window, cx)
                }))
                .into_any_element();
        }
        let weak = cx.entity().downgrade();
        button
            .icon(IconName::ChevronsUpDown)
            .tooltip(tr!("shell.switch_session"))
            .dropdown_menu(move |mut menu, _, _| {
                for entry in &sessions {
                    let id = entry.id.clone();
                    let label = if entry.is_accessible {
                        entry.id.clone()
                    } else {
                        tr!("wslc.session_inaccessible", name = entry.id)
                    };
                    let is_selected = selected_session.as_deref() == Some(entry.id.as_str());
                    let weak = weak.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label)
                            .checked(is_selected)
                            .disabled(!entry.is_accessible)
                            .on_click(move |_, _, cx| {
                                let _ = weak.update(cx, |this, cx| {
                                    this.set_selected_session(Some(id.clone()), cx);
                                });
                            }),
                    );
                }
                let weak = weak.clone();
                menu.separator()
                    .item(PopupMenuItem::new(tr!("shell.open_containers")).on_click(
                        move |_, window, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                this.navigate(Route::Wslc, WslcPage::Containers, window, cx);
                            });
                        },
                    ))
            })
            .into_any_element()
    }
    fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let hidden = self.stores.settings().read(cx).preferences().hide_wslc_nav;
        let navigation = self.stores.navigation().read(cx).snapshot();
        let route = navigation.route;
        let selected_session = navigation.session.clone();
        let wsl_refreshing = self.stores.wsl().read(cx).is_refreshing();
        let (wslc_refreshing, sessions) = {
            let wslc_store = self.stores.wslc().read(cx);
            (
                selected_session
                    .as_deref()
                    .is_some_and(|session| wslc_store.is_refreshing_resources(session)),
                wslc_store.snapshot().sessions.clone(),
            )
        };
        let refreshing = wsl_refreshing || wslc_refreshing;
        let engines = self.engine_status(cx);
        let active = self
            .stores
            .tasks()
            .read(cx)
            .records()
            .iter()
            .find(|record| task::is_active(record.state))
            .cloned();
        let active_task_id = active.as_ref().map(|record| record.id);
        let is_tasks_route = route == Route::Tasks;
        let center = match active {
            Some(record) => h_flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .child(status_dot(StatusTone::Primary, cx))
                .child(
                    div()
                        .min_w_0()
                        .text_xs()
                        .font_medium()
                        .text_color(cx.theme().foreground)
                        .truncate()
                        .child(task::kind(record.kind)),
                )
                .child(
                    Progress::new("status-progress")
                        .value(task::progress_value(&record.progress).unwrap_or(0.))
                        .loading(task::progress_value(&record.progress).is_none())
                        .w_16()
                        .flex_shrink_0(),
                ),
            None => h_flex().items_center().min_w_0().child(
                div()
                    .min_w_0()
                    .text_xs()
                    .text_color(if is_tasks_route {
                        cx.theme().foreground
                    } else {
                        cx.theme().muted_foreground
                    })
                    .truncate()
                    .child(tr!("shell.idle")),
            ),
        };
        let session_control =
            self.render_status_session(sessions, selected_session, route == Route::Wslc, cx);
        StatusBar::new()
            .left(
                h_flex()
                    .id("status-counts")
                    .test_support()
                    .items_center()
                    .gap_1()
                    .child(self.render_status_count(
                        "status-wsl-count",
                        Route::Wsl,
                        tr!(
                            "shell.wsl_count",
                            running = engines.wsl.running,
                            total = engines.wsl.total
                        ),
                        &engines.wsl,
                        cx,
                    ))
                    .when(!hidden, |view| {
                        view.child(Separator::vertical().h_3p5())
                            .child(self.render_status_count(
                                "status-wslc-count",
                                Route::Wslc,
                                tr!(
                                    "shell.wslc_count",
                                    running = engines.wslc.running,
                                    total = engines.wslc.total
                                ),
                                &engines.wslc,
                                cx,
                            ))
                    }),
            )
            .when(!hidden, |bar| bar.child(session_control))
            .child(
                h_flex().flex_1().min_w_0().items_center().child(
                    status_bar_chip("status-task", is_tasks_route, tr!("shell.open_tasks"), cx)
                        .max_w_full()
                        .min_w_0()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.navigate_tasks(
                                active_task_id.map(NavigationDetail::Task),
                                window,
                                cx,
                            );
                        }))
                        .child(center)
                        .test_support(),
                ),
            )
            .right({
                let dock = self.terminal_dock.read(cx);
                let (has_terminal, terminal_visible, terminal_count) =
                    (dock.has_tabs(), dock.is_visible(), dock.tab_count());
                let can_open_terminal = has_terminal || self.default_wsl_distro(cx).is_some();
                let terminal_btn = icon_action_button(
                    "status-terminal",
                    IconName::Terminal,
                    tr!("shell.terminal_panel"),
                    tr!("shell.terminal_toggle"),
                )
                .xsmall()
                .selected(terminal_visible)
                .disabled(!can_open_terminal)
                .when(has_terminal, |btn| {
                    btn.label(format!(
                        "{} ({terminal_count})",
                        tr!("shell.terminal_panel")
                    ))
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    this.toggle_terminal(&ToggleTerminal, window, cx);
                }));
                let refresh_btn = icon_action_button(
                    "refresh",
                    IconName::RefreshCw,
                    tr!("common.refresh"),
                    tr!("shell.refresh_tooltip"),
                )
                .xsmall()
                .loading(refreshing)
                .on_click(cx.listener(|this, _, window, cx| this.refresh(&Refresh, window, cx)));
                h_flex()
                    .items_center()
                    .gap_1()
                    .child(terminal_btn)
                    .child(refresh_btn)
            })
    }
    fn change_settings_page(
        &mut self,
        page: SettingsPage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_page == page {
            return;
        }
        if self.has_pending_writes() {
            open_notice_dialog(
                tr!("config.saving_title"),
                tr!("config.saving_body"),
                window,
                cx,
            );
            return;
        }
        let current = match self.settings_page {
            SettingsPage::General | SettingsPage::About => None,
            SettingsPage::WslConfig => self.wsl_config_editor.clone(),
            SettingsPage::WslcSettings => self.wslc_config_editor.clone(),
        };
        if self.guard_editors_leave(current, window, cx, move |this, window, cx| {
            this.apply_settings_page(page, window, cx)
        }) {
            return;
        }
        self.apply_settings_page(page, window, cx);
    }
    fn apply_settings_page(
        &mut self,
        page: SettingsPage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let missing_kind = match page {
            SettingsPage::WslConfig if self.wsl_config_editor.is_none() => {
                Some(HostConfigKind::WslConfig)
            }
            SettingsPage::WslcSettings if self.wslc_config_editor.is_none() => {
                Some(HostConfigKind::WslcSettings)
            }
            _ => None,
        };
        if let Some(kind) = missing_kind {
            let draft = self.register_draft();
            let editor = cx.new(|cx| {
                ConfigEditor::new(
                    ConfigTarget::Host(kind),
                    self.stores.clone(),
                    draft,
                    window,
                    cx,
                )
            });
            match kind {
                HostConfigKind::WslConfig => self.wsl_config_editor = Some(editor),
                HostConfigKind::WslcSettings => self.wslc_config_editor = Some(editor),
            }
        }
        self.settings_page = page;
        cx.notify();
    }
    fn render_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.settings_page {
            SettingsPage::About => AboutPane::new(self.about_scroll.clone()).into_any_element(),
            SettingsPage::General => self.render_general_settings(cx).into_any_element(),
            SettingsPage::WslConfig => div()
                .size_full()
                .children(self.wsl_config_editor.clone())
                .into_any_element(),
            SettingsPage::WslcSettings => div()
                .size_full()
                .children(self.wslc_config_editor.clone())
                .into_any_element(),
        };
        v_flex()
            .id("settings-view")
            .test_support()
            .size_full()
            .min_h_0()
            .gap_3()
            .child(
                h_flex().child(
                    TabBar::new("settings-tabs")
                        .segmented()
                        .selected_index(match self.settings_page {
                            SettingsPage::General => 0,
                            SettingsPage::WslConfig => 1,
                            SettingsPage::WslcSettings => 2,
                            SettingsPage::About => 3,
                        })
                        .child(labeled_tab("settings-general-tab", tr!("config.general")))
                        .child(labeled_tab("settings-wslconfig-tab", ".wslconfig"))
                        .child(labeled_tab("settings-wslc-tab", "settings.yaml"))
                        .child(labeled_tab("settings-about-tab", tr!("settings.about")))
                        .on_click(cx.listener(|this, ix, window, cx| {
                            this.change_settings_page(
                                match ix {
                                    1 => SettingsPage::WslConfig,
                                    2 => SettingsPage::WslcSettings,
                                    3 => SettingsPage::About,
                                    _ => SettingsPage::General,
                                },
                                window,
                                cx,
                            )
                        })),
                ),
            )
            .child(div().flex_1().min_h_0().w_full().child(content))
    }
    fn render_general_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let fade_bottom = cx.theme().background;
        let fade_top = fade_bottom.opacity(0.);
        let (theme_pref, hide_wslc_nav) = {
            let prefs = self.stores.settings().read(cx).preferences();
            (prefs.theme_preference, prefs.hide_wslc_nav)
        };
        let theme_tabs = TabBar::new("settings-theme")
            .segmented()
            .small()
            .selected_index(match theme_pref {
                ThemePreference::FollowSystem => 0,
                ThemePreference::Light => 1,
                ThemePreference::Dark => 2,
            })
            .on_click(cx.listener(|this, ix, _, cx| {
                let preference = match *ix {
                    1 => ThemePreference::Light,
                    2 => ThemePreference::Dark,
                    _ => ThemePreference::FollowSystem,
                };
                this.set_theme_preference(preference, cx);
            }))
            .child(labeled_tab(
                "settings-theme-system",
                tr!("settings.follow_system"),
            ))
            .child(labeled_tab("settings-theme-light", tr!("settings.light")))
            .child(labeled_tab("settings-theme-dark", tr!("settings.dark")));
        let language_row = h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_4()
            .child(settings_field(
                tr!("settings.language"),
                div().flex_1().min_w(rems(10.)).child(
                    Select::new(&self.language)
                        .id("language-select")
                        .small()
                        .placeholder(tr!("settings.language_placeholder"))
                        .accessibility_label(tr!("settings.language")),
                ),
                true,
            ))
            .child(settings_field(
                tr!("settings.appearance"),
                theme_tabs,
                false,
            ));
        let font_row = settings_divider_row(cx).flex_wrap().child(settings_field(
            tr!("settings.font"),
            div().flex_1().min_w(rems(12.)).child(
                Select::new(&self.ui_font)
                    .id("font-select")
                    .small()
                    .placeholder(tr!("settings.font_placeholder"))
                    .accessibility_label(tr!("settings.font")),
            ),
            true,
        ));
        let terminal_row = settings_divider_row(cx)
            .flex_wrap()
            .child(settings_field(
                tr!("settings.terminal_profile"),
                div().flex_1().min_w(rems(10.)).child(
                    Select::new(&self.terminal_profile)
                        .id("terminal-profile-select")
                        .small()
                        .placeholder(tr!("settings.terminal_profile"))
                        .accessibility_label(tr!("settings.terminal_profile")),
                ),
                true,
            ))
            .child(settings_field(
                tr!("settings.hide_wslc"),
                Switch::new("settings-hide-wslc")
                    .accessibility_label(tr!("settings.hide_wslc"))
                    .checked(hide_wslc_nav)
                    .on_change(cx.listener(|this, checked, _, cx| {
                        this.update_preferences(cx, |prefs| prefs.hide_wslc_nav = *checked);
                    })),
                false,
            ));
        let registry_row = v_flex()
            .w_full()
            .gap_1()
            .pt_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("settings-image-registry-label")
                            .text_sm()
                            .font_semibold()
                            .flex_shrink_0()
                            .tooltip(|window, cx| {
                                Tooltip::new(tr!("settings.image_registry_hint")).build(window, cx)
                            })
                            .child(tr!("settings.image_registry")),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.image_registry)
                                .id("settings-image-registry-input")
                                .small()
                                .aria_label(tr!("settings.image_registry")),
                        ),
                    )
                    .child(
                        Button::new("settings-image-registry-save")
                            .outline()
                            .small()
                            .label(tr!("common.save"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save_image_registry(window, cx)
                            })),
                    )
                    .child(
                        Button::new("settings-image-registry-reset")
                            .ghost()
                            .small()
                            .label(tr!("settings.image_registry_reset"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.apply_image_registry(None, window, cx)
                            })),
                    ),
            )
            .when_some(self.image_registry_error.as_ref(), |view, error| {
                view.child(
                    div()
                        .id("settings-image-registry-error")
                        .test_support()
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child(wsldesktop_ui::error::render(error)),
                )
            });
        div()
            .relative()
            .size_full()
            .min_h_0()
            .child(
                scroll_pane("settings-general-scroll", &self.settings_scroll).child(
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .gap_4()
                        .pb_2()
                        .pr_4()
                        .when_some(self.install_location.clone(), |view, editor| {
                            view.child(
                                surface_panel("settings-install-panel", cx)
                                    .p_4()
                                    .child(editor),
                            )
                        })
                        .child(
                            surface_panel("settings-appearance-panel", cx)
                                .p_4()
                                .gap_3()
                                .child(language_row)
                                .child(font_row)
                                .child(terminal_row)
                                .child(registry_row),
                        )
                        .when_some(self.desktop_preferences.clone(), |view, prefs| {
                            view.child(
                                surface_panel("settings-desktop-panel", cx)
                                    .p_3()
                                    .child(prefs),
                            )
                        })
                        .child(
                            surface_panel("settings-diagnostics-panel", cx)
                                .p_3()
                                .child(DiagnosticsPreferences::new(self.stores.clone())),
                        ),
                ),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h_6()
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(fade_top, 0.),
                        linear_color_stop(fade_bottom, 1.),
                    )),
            )
    }

    fn sync_image_registry_dirty(&self, cx: &App) {
        let Some(draft) = &self.image_registry_draft else {
            return;
        };
        let saved = self
            .stores
            .settings()
            .read(cx)
            .preferences()
            .default_image_registry
            .as_deref()
            .unwrap_or("");
        draft.set_dirty(self.image_registry.read(cx).value().trim() != saved);
    }

    fn apply_image_registry(
        &mut self,
        registry: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.image_registry_error = None;
        let value = registry.clone().unwrap_or_default();
        self.image_registry
            .update(cx, |state, cx| state.set_value(value, window, cx));
        self.update_preferences(cx, |prefs| prefs.default_image_registry = registry);
        if let Some(draft) = &self.image_registry_draft {
            draft.set_dirty(false);
        }
        window.push_notification(Notification::success(tr!("common.saved")), cx);
        cx.notify();
    }

    fn save_image_registry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.image_registry.read(cx).value().to_string();
        match wsldesktop_core::wslc::resources::normalize_default_image_registry(&raw) {
            Ok(registry) => self.apply_image_registry(registry, window, cx),
            Err(error) => {
                self.image_registry_error = Some(error);
                cx.notify();
            }
        }
    }

    fn sync_desktop_preferences(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.stores.navigation().read(cx).route() == Route::Settings
            && self.desktop_preferences.is_none()
        {
            self.desktop_preferences =
                Some(cx.new(|cx| DesktopPreferences::new(self.stores.clone(), window, cx)));
        }
    }

    fn render_environment_error(
        &self,
        error: &DomainError,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let details = error.clone();
        h_flex()
            .id("environment-error-banner")
            .test_support()
            .gap_2()
            .items_start()
            .child(div().flex_1().min_w_0().child(Alert::error(
                "environment-error",
                wsldesktop_ui::error::render(error),
            )))
            .child(
                Button::new("environment-error-details")
                    .small()
                    .outline()
                    .label(tr!("diagnostics.view_details"))
                    .on_click(move |_, window, cx| {
                        task_ui::open_error_details(details.clone(), None, window, cx)
                    }),
            )
            .child(
                Button::new("environment-error-dismiss")
                    .small()
                    .ghost()
                    .icon(IconName::X)
                    .accessibility_label(tr!("common.close"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.environment_error = None;
                        cx.notify();
                    })),
            )
    }

    fn render_page_content(&self, route: Route, cx: &mut Context<Self>) -> AnyElement {
        match route {
            Route::Tasks => self.tasks.clone().into_any_element(),
            Route::Settings => self.render_settings(cx).into_any_element(),
            Route::Overview => v_flex()
                .size_full()
                .min_h_0()
                .gap_4()
                .children(self.startup_error.as_ref().map(|err| error_text(err, cx)))
                .children(
                    self.startup_warnings
                        .iter()
                        .enumerate()
                        .map(|(ix, warning)| {
                            let PersistenceWarning::CorruptDocument {
                                path,
                                quarantined_path,
                            } = warning;
                            Alert::warning(
                                ("startup-warning", ix),
                                tr!(
                                    "shell.recovered_body",
                                    path = path.display(),
                                    backup = quarantined_path.display()
                                ),
                            )
                            .title(tr!("shell.recovered_title"))
                        }),
                )
                .child(self.overview.clone())
                .into_any_element(),
            Route::Wsl => self
                .distro_details
                .as_ref()
                .map(|details| details.clone().into_any_element())
                .unwrap_or_else(|| self.wsl_view.clone().into_any_element()),
            Route::Wslc => self.wslc_view.clone().into_any_element(),
        }
    }
}

impl Render for MainWindowView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _ = (&self.subscriptions, &self.coordinator);
        let route = self.stores.navigation().read(cx).route();
        let title = self.page_title(cx);
        let content = self.render_page_content(route, cx);
        let show_recovery = route == Route::Wsl && {
            let store = self.stores.wsl().read(cx);
            store.migration_scan_error().is_some()
                || store.has_damaged_migration_record()
                || !store.migrations().is_empty()
        };
        v_flex()
            .id("main-window")
            .test_support()
            .track_focus(&self.focus)
            .key_context("WSLDesktop")
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .on_action(cx.listener(Self::show_search))
            .on_action(cx.listener(Self::toggle_theme))
            .on_action(cx.listener(Self::refresh))
            .on_action(cx.listener(Self::toggle_sidebar))
            .on_action(cx.listener(Self::toggle_terminal))
            .on_action(cx.listener(|this, _: &NavigateOverview, window, cx| {
                this.navigate(Route::Overview, WslcPage::Containers, window, cx)
            }))
            .on_action(cx.listener(|this, _: &NavigateWsl, window, cx| {
                this.navigate(Route::Wsl, WslcPage::Containers, window, cx)
            }))
            .on_action(cx.listener(|this, _: &NavigateWslc, window, cx| {
                if !this.stores.settings().read(cx).preferences().hide_wslc_nav {
                    let page = this.stores.navigation().read(cx).snapshot().wslc_page;
                    this.navigate(Route::Wslc, page, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NavigateTasks, window, cx| {
                this.navigate(Route::Tasks, WslcPage::Containers, window, cx)
            }))
            .on_action(cx.listener(|this, _: &NavigateSettings, window, cx| {
                this.navigate(Route::Settings, WslcPage::Containers, window, cx)
            }))
            .on_action(cx.listener(|this, _: &NavigateBack, window, cx| {
                let nav = this.stores.navigation().read(cx).snapshot();
                if nav.route == Route::Wsl && nav.distro.is_some() {
                    this.navigate_with(None, window, cx, |snapshot| snapshot.distro = None);
                }
            }))
            .child(shell_bar("shell-title-bar", self.render_title_bar(cx)))
            .child(
                h_flex()
                    .id("workspace-body")
                    .test_support()
                    .items_stretch()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        div()
                            .id("sidebar-region")
                            .test_support()
                            .h_full()
                            .flex_shrink_0()
                            .child(self.render_sidebar(cx)),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .child(
                                v_flex()
                                    .id("page-content")
                                    .test_support()
                                    .flex_1()
                                    .min_w_0()
                                    .min_h_0()
                                    .p_4()
                                    .gap_4()
                                    .when_some(self.environment_error.as_ref(), |view, error| {
                                        view.child(self.render_environment_error(error, cx))
                                    })
                                    .when(show_recovery, |view| {
                                        view.child(wsl::recovery_banner(
                                            &self.coordinator,
                                            &self.stores,
                                            cx,
                                        ))
                                    })
                                    .child(
                                        div()
                                            .id("page-title")
                                            .test_support()
                                            .aria_label(title.clone())
                                            .text_xl()
                                            .font_semibold()
                                            .text_color(cx.theme().foreground)
                                            .child(title),
                                    )
                                    .child(div().flex_1().min_h_0().w_full().child(content)),
                            )
                            .when(self.terminal_dock.read(cx).is_visible(), |col| {
                                col.child(self.terminal_dock.clone())
                            }),
                    ),
            )
            .child(shell_bar("status-bar", self.render_status_bar(cx)))
    }
}

#[derive(Clone)]
struct NavigationItem {
    id: &'static str,
    item: SidebarMenuItem,
}
impl Collapsible for NavigationItem {
    fn is_collapsed(&self) -> bool {
        self.item.is_collapsed()
    }
    fn collapsed(mut self, collapsed: bool) -> Self {
        self.item = self.item.collapsed(collapsed);
        self
    }
}
impl SidebarItem for NavigationItem {
    fn render(
        self,
        _: impl Into<gpui_kit::ElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> impl IntoElement {
        self.item.render(self.id, window, cx)
    }
}

struct SearchGroup {
    label: String,
    entries: Vec<SearchEntry>,
}

struct SearchEntry {
    label: String,
    icon: IconName,
    keywords: Vec<String>,
    destination: SearchDestination,
}

#[derive(Clone)]
enum SearchDestination {
    Route(Route, WslcPage),
    Distro(String),
    Session(String),
    Resource {
        session: String,
        kind: WslcResourceKind,
        id: String,
    },
    Theme,
    Refresh,
    ToggleSidebar,
    ToggleTerminal,
    OpenDefaultTerminal,
    Install(InstallRequested),
    PullImage,
}

struct EngineBadge {
    tone: StatusTone,
    label: String,
    running: usize,
    total: usize,
    tooltip: String,
}

struct EngineStatus {
    wsl: EngineBadge,
    wslc: EngineBadge,
}

fn shell_bar(id: &'static str, child: impl IntoElement) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .w_full()
        .flex_shrink_0()
        .child(child)
}

fn icon_action_button(id: &'static str, icon: IconName, label: String, tooltip: String) -> Button {
    Button::new(id)
        .ghost()
        .icon(icon)
        .accessibility_label(label)
        .tooltip(tooltip)
}

fn open_notice_dialog(title: String, body: String, window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.title(title.clone()).child(body.clone())
    });
}

fn search_entry(
    label: String,
    icon: IconName,
    keywords: &[&str],
    destination: SearchDestination,
) -> SearchEntry {
    SearchEntry {
        label,
        icon,
        keywords: keywords.iter().map(|kw| (*kw).into()).collect(),
        destination,
    }
}

fn push_search_group(groups: &mut Vec<SearchGroup>, label: String, entries: Vec<SearchEntry>) {
    if !entries.is_empty() {
        groups.push(SearchGroup { label, entries });
    }
}

fn sidebar_count_label(count: &str, cx: &App) -> Div {
    div()
        .font_family(cx.theme().mono_font_family.clone())
        .text_xs()
        .text_color(cx.theme().sidebar_foreground)
        .opacity(0.72)
        .child(count.to_owned())
}

fn interactive_chip(
    id: &'static str,
    selected: bool,
    selected_alpha: (f32, f32),
    tooltip: String,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (hover_bg, active_bg) = (theme.secondary_hover, theme.secondary_active);
    let alpha = if theme.is_dark() {
        selected_alpha.0
    } else {
        selected_alpha.1
    };
    let selected_bg = theme.primary.opacity(alpha);
    h_flex()
        .id(id)
        .items_center()
        .px_1p5()
        .py_0p5()
        .rounded(theme.radius)
        .when(selected, move |el| el.bg(selected_bg))
        .hover(move |s| s.bg(if selected { selected_bg } else { hover_bg }))
        .active(move |s| s.bg(active_bg))
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
}

fn status_bar_chip(id: &'static str, selected: bool, tooltip: String, cx: &App) -> Stateful<Div> {
    interactive_chip(id, selected, (0.22, 0.12), tooltip, cx)
}

fn labeled_tab(id: &'static str, label: impl Into<SharedString>) -> Tab {
    let label = label.into();
    Tab::new()
        .aria_label(label.clone())
        .child(div().id(id).test_support().child(label))
}

fn settings_field(label: impl Into<SharedString>, control: impl IntoElement, expand: bool) -> Div {
    let row = if expand {
        h_flex().flex_1().min_w_0().justify_between()
    } else {
        h_flex().flex_shrink_0()
    };
    row.items_center()
        .gap_2()
        .child(
            div()
                .text_sm()
                .font_semibold()
                .when(expand, Styled::flex_shrink_0)
                .child(label.into()),
        )
        .child(control)
}

fn settings_divider_row(cx: &App) -> Div {
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap_4()
        .pt_2()
        .border_t_1()
        .border_color(cx.theme().border)
}

fn resource_page(kind: WslcResourceKind) -> WslcPage {
    match kind {
        WslcResourceKind::Container => WslcPage::Containers,
        WslcResourceKind::Image => WslcPage::Images,
        WslcResourceKind::Volume => WslcPage::Volumes,
        WslcResourceKind::Network => WslcPage::Networks,
        WslcResourceKind::Registry => WslcPage::Registries,
    }
}
// Stop left-button press propagation inside the draggable Windows title bar so
// `WM_NCLBUTTONDOWN(HTCAPTION)` does not enter a system move loop and swallow `on_click`.
fn title_bar_control(child: impl IntoElement) -> impl IntoElement {
    div()
        .flex_shrink_0()
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .child(child)
}

fn language_items() -> SearchableVec<SharedString> {
    SearchableVec::new(vec![
        tr!("settings.follow_system").into(),
        "简体中文".into(),
        "English".into(),
    ])
}

#[derive(Clone)]
struct FontChoice {
    label: SharedString,
    value: Option<String>,
}

impl SelectItem for FontChoice {
    type Value = Option<String>;
    fn title(&self) -> SharedString {
        self.label.clone()
    }
    fn value(&self) -> &Self::Value {
        &self.value
    }
}

fn font_items(current: Option<&str>, cx: &App) -> (SearchableVec<FontChoice>, usize) {
    let mut fonts = wsldesktop_ui::theme::installed_system_fonts(cx);
    if let Some(selected) = current.map(str::trim).filter(|s| !s.is_empty())
        && !fonts.iter().any(|f| f == selected)
    {
        fonts.push(selected.to_owned());
        fonts.sort_by(|a, b| {
            a.to_ascii_lowercase()
                .cmp(&b.to_ascii_lowercase())
                .then_with(|| a.cmp(b))
        });
    }
    let mut items = Vec::with_capacity(fonts.len() + 1);
    items.push(FontChoice {
        label: tr!("settings.follow_system").into(),
        value: None,
    });
    items.extend(fonts.into_iter().map(|name| FontChoice {
        label: name.clone().into(),
        value: Some(name),
    }));
    let selected_ix = current
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|target| {
            items
                .iter()
                .position(|item| item.value.as_deref() == Some(target))
        })
        .unwrap_or(0);
    (SearchableVec::new(items), selected_ix)
}

#[derive(Clone)]
struct TerminalProfileChoice {
    label: SharedString,
    value: TerminalProfile,
}

impl SelectItem for TerminalProfileChoice {
    type Value = TerminalProfile;
    fn title(&self) -> SharedString {
        self.label.clone()
    }
    fn value(&self) -> &Self::Value {
        &self.value
    }
}

fn terminal_profile_items() -> SearchableVec<TerminalProfileChoice> {
    SearchableVec::new(
        [
            (
                tr!("settings.terminal_integrated"),
                TerminalProfile::Integrated,
            ),
            (tr!("settings.terminal_wt_reuse"), TerminalProfile::WtReuse),
            (
                tr!("settings.terminal_wt_new"),
                TerminalProfile::WtNewWindow,
            ),
            (tr!("settings.terminal_conhost"), TerminalProfile::Conhost),
        ]
        .into_iter()
        .map(|(label, value)| TerminalProfileChoice {
            label: label.into(),
            value,
        })
        .collect::<Vec<_>>(),
    )
}

fn terminal_profile_ix(profile: &TerminalProfile) -> usize {
    match profile {
        TerminalProfile::Integrated | TerminalProfile::Custom { .. } => 0,
        TerminalProfile::WtReuse => 1,
        TerminalProfile::WtNewWindow => 2,
        TerminalProfile::Conhost => 3,
    }
}
fn session_items(stores: &AppStores, cx: &App) -> SearchableVec<SessionChoice> {
    SearchableVec::new(
        stores
            .wslc()
            .read(cx)
            .snapshot()
            .sessions
            .iter()
            .map(SessionChoice::new)
            .collect::<Vec<_>>(),
    )
}
fn language_ix(preference: LocalePreference) -> usize {
    match preference {
        LocalePreference::FollowSystem => 0,
        LocalePreference::ZhCn => 1,
        LocalePreference::En => 2,
    }
}
fn destination_key(route: Route, page: WslcPage) -> &'static str {
    match route {
        Route::Overview => "shell.overview",
        Route::Wsl => "shell.wsl",
        Route::Tasks => "shell.tasks",
        Route::Settings => "shell.settings",
        Route::Wslc => match page {
            WslcPage::Containers => "shell.containers",
            WslcPage::Images => "shell.images",
            WslcPage::Volumes => "shell.volumes",
            WslcPage::Networks => "shell.networks",
            WslcPage::Registries => "shell.registries",
        },
    }
}

const DESTINATIONS: &[(&str, Route, WslcPage, IconName)] = &[
    (
        "nav-overview",
        Route::Overview,
        WslcPage::Containers,
        IconName::LayoutDashboard,
    ),
    (
        "nav-wsl",
        Route::Wsl,
        WslcPage::Containers,
        IconName::Terminal,
    ),
    (
        "nav-containers",
        Route::Wslc,
        WslcPage::Containers,
        IconName::Container,
    ),
    (
        "nav-images",
        Route::Wslc,
        WslcPage::Images,
        IconName::Package,
    ),
    (
        "nav-volumes",
        Route::Wslc,
        WslcPage::Volumes,
        IconName::HardDrive,
    ),
    (
        "nav-networks",
        Route::Wslc,
        WslcPage::Networks,
        IconName::Network,
    ),
    (
        "nav-registries",
        Route::Wslc,
        WslcPage::Registries,
        IconName::Database,
    ),
    (
        "nav-tasks",
        Route::Tasks,
        WslcPage::Containers,
        IconName::ListTodo,
    ),
    (
        "nav-settings",
        Route::Settings,
        WslcPage::Containers,
        IconName::Settings,
    ),
];
