use super::{
    bordered_bg, check_box,
    commands::{ContainerCommand, WslcCommand},
    ellipsis_menu_btn, fill_col, flex_fill,
    inspector::ContainerInspector,
    is_session_ready, mono_xs, prop_str,
    session::SessionChoice,
    small_icon_btn,
    sync::WslcSynchronization,
};
use crate::{
    coordinator::{AppCoordinator, AppStores},
    navigation::{Route, WslcPage},
    services::AppServices,
};
use gpui_kit::{
    Animation, AnimationExt, AnyElement, App, AppContext, Context, Div, ElementId, Entity,
    EventEmitter, FocusHandle, KeyBinding, MouseButton, ScrollStrategy, Subscription,
    TestSupportExt, Window,
    assets::IconName,
    component::{
        ActiveTheme, Disableable, Icon, Sizable, VirtualListScrollHandle, WindowExt,
        button::{Button, ButtonVariant, ButtonVariants},
        checkbox::Checkbox,
        dialog::DialogButtonProps,
        h_flex,
        input::{Input, InputState},
        menu::{DropdownMenu, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement,
        select::{SearchableVec, Select, SelectState},
        tab::{Tab, TabBar},
        tooltip::Tooltip,
        v_flex,
    },
    div,
    prelude::*,
};
use std::{collections::BTreeSet, rc::Rc, time::Duration};
use wsldesktop_core::{
    error::DomainError,
    ports::{WslcEnvironment, WslcResource, WslcSession},
    resource_lock::WslcResourceKind,
    settings::WslcContainerRef,
    wslc::run::RunContainerOptions,
};
use wsldesktop_ui::{
    primitives::{
        StatusTone, danger_text, empty_state, heading_sm, muted_sm, muted_xs, semantic_tag,
        status_dot, status_indicator, surface_panel,
    },
    tr,
};

gpui_kit::actions!(
    wslc_containers,
    [
        NextContainer,
        PreviousContainer,
        FirstContainer,
        LastContainer,
        ToggleSelection,
        OpenInspector,
        CloseInspector
    ]
);

pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("down", NextContainer, Some("WslcContainers")),
        KeyBinding::new("up", PreviousContainer, Some("WslcContainers")),
        KeyBinding::new("home", FirstContainer, Some("WslcContainers")),
        KeyBinding::new("end", LastContainer, Some("WslcContainers")),
        KeyBinding::new("space", ToggleSelection, Some("WslcContainers")),
        KeyBinding::new("enter", OpenInspector, Some("WslcContainers")),
        KeyBinding::new("escape", CloseInspector, Some("WslcContainersDrawer")),
        KeyBinding::new("alt-up", PreviousContainer, Some("WslcContainersDrawer")),
        KeyBinding::new("alt-down", NextContainer, Some("WslcContainersDrawer")),
    ]);
}

#[derive(Clone)]
#[non_exhaustive]
pub(crate) struct RunRequested {
    pub session: WslcSession,
    pub options: RunContainerOptions,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ContainerFilter {
    #[default]
    All,
    Running,
    Stopped,
}

#[derive(Default)]
struct ContainerViewState {
    session: Option<WslcSession>,
    items: Vec<WslcResource>,
    visible: Vec<usize>,
    sizes: Rc<Vec<gpui_kit::Size<gpui_kit::Pixels>>>,
    filter: ContainerFilter,
    selected: BTreeSet<String>,
    primary: Option<String>,
    requested_container: Option<WslcContainerRef>,
    inspector_open: bool,
    drawer_epoch: u64,
    error: Option<DomainError>,
}

pub struct WslcView {
    coordinator: Entity<AppCoordinator>,
    stores: AppStores,
    picker: Entity<SelectState<SearchableVec<SessionChoice>>>,
    inspector: Entity<ContainerInspector>,
    resources_view: Entity<super::resources_view::ResourcesView>,
    search: Entity<InputState>,
    scroll: VirtualListScrollHandle,
    list_focus: FocusHandle,
    drawer_focus: FocusHandle,
    run_focus: FocusHandle,
    state: ContainerViewState,
    subscriptions: Vec<Subscription>,
}
impl EventEmitter<RunRequested> for WslcView {}
impl EventEmitter<super::ResourceRequested> for WslcView {}

impl WslcView {
    pub(crate) fn reveal_resource(
        &mut self,
        kind: WslcResourceKind,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if kind == WslcResourceKind::Container {
            self.state.requested_container = None;
            self.sync_items(window, cx);
        } else {
            self.resources_view
                .update(cx, |v, cx| v.reveal(id, window, cx));
        }
    }

    pub(crate) fn new(
        coordinator: Entity<AppCoordinator>,
        synchronization: Entity<WslcSynchronization>,
        picker: Entity<SelectState<SearchableVec<SessionChoice>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let stores = coordinator.read(cx).stores().clone();
        let inspector =
            cx.new(|cx| ContainerInspector::new(stores.clone(), synchronization, window, cx));
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr!("wslc.containers_search")));
        let resources_view =
            cx.new(|cx| super::resources_view::ResourcesView::new(coordinator.clone(), window, cx));
        let subscriptions = vec![
            cx.subscribe(&resources_view, |_, _, e: &RunRequested, cx| {
                cx.emit(e.clone())
            }),
            cx.subscribe(&resources_view, |_, _, e: &super::ResourceRequested, cx| {
                cx.emit(e.clone())
            }),
            cx.observe_in(stores.wslc(), window, |this, _, win, cx| {
                this.sync_items(win, cx);
                cx.notify();
            }),
            cx.observe_in(stores.navigation(), window, |this, _, win, cx| {
                this.sync_items(win, cx);
                cx.notify();
            }),
            cx.observe(stores.tasks(), |_, _, cx| cx.notify()),
            cx.observe_in(stores.settings(), window, |this, _, win, cx| {
                this.search.update(cx, |s, cx| {
                    s.set_placeholder(tr!("wslc.containers_search"), win, cx)
                });
                cx.notify();
            }),
            cx.observe(&search, |this, _, cx| {
                this.filter_items(cx);
                cx.notify();
            }),
        ];
        let mut this = Self {
            coordinator,
            stores,
            picker,
            inspector,
            resources_view,
            search,
            scroll: VirtualListScrollHandle::new(),
            list_focus: cx.focus_handle().tab_stop(true),
            drawer_focus: cx.focus_handle(),
            run_focus: cx.focus_handle().tab_stop(true),
            state: ContainerViewState::default(),
            subscriptions,
        };
        this.sync_items(window, cx);
        this
    }

    fn primary_visible_index(&self) -> Option<usize> {
        self.state
            .visible
            .iter()
            .position(|ix| self.state.primary.as_ref() == Some(&self.state.items[*ix].id))
    }

    fn sync_inspector(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self
            .state
            .inspector_open
            .then(|| {
                self.state
                    .session
                    .as_ref()
                    .zip(self.state.primary.as_ref())
                    .map(|(s, id)| (s.id.clone(), id.clone()))
            })
            .flatten();
        self.inspector
            .update(cx, |i, cx| i.select(target, window, cx));
    }

    fn close_inspector_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.inspector_open {
            self.state.inspector_open = false;
            self.sync_inspector(window, cx);
            if self.drawer_focus.contains_focused(window, cx) {
                self.list_focus.focus(window, cx);
            }
            cx.notify();
        }
    }

    fn open_inspector_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.session.is_none() || self.state.primary.is_none() {
            return;
        }
        if !self.state.inspector_open {
            self.state.inspector_open = true;
            self.state.drawer_epoch = self.state.drawer_epoch.wrapping_add(1);
        }
        self.sync_inspector(window, cx);
        self.drawer_focus.focus(window, cx);
        cx.notify();
    }

    fn step_drawer_container(&mut self, next: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(current) = self.primary_visible_index() else {
            return;
        };
        let target = if next {
            (current + 1).min(self.state.visible.len().saturating_sub(1))
        } else {
            current.saturating_sub(1)
        };
        if target == current {
            return;
        }
        self.state.primary = Some(self.state.items[self.state.visible[target]].id.clone());
        self.scroll.scroll_to_item(target, ScrollStrategy::Top);
        self.sync_inspector(window, cx);
        cx.notify();
    }

    fn bind_command(
        &self,
        btn: Button,
        cmd: WslcCommand,
        disabled: bool,
        fallback_tip: Option<&'static str>,
        cx: &mut Context<Self>,
    ) -> Button {
        let hint = self.lock_hint(&cmd, cx);
        let locked = hint.is_some();
        let expected = self.state.session.clone();
        let tip = hint.or_else(|| fallback_tip.map(|k| tr!(k)));
        btn.disabled(disabled || locked)
            .when_some(tip, |b, t| b.tooltip(t))
            .on_click(cx.listener(move |this, _, win, cx| {
                this.invoke(expected.clone(), cmd.clone(), win, cx)
            }))
    }

    fn toggle_button(
        &self,
        id: impl Into<ElementId>,
        container_id: String,
        running: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        let cmd = container_cmd(
            container_id,
            if running {
                ContainerCommand::Stop
            } else {
                ContainerCommand::Start
            },
        );
        let btn = Button::new(id)
            .outline()
            .xsmall()
            .label(self.entry_label(&cmd));
        self.bind_command(btn, cmd, false, None, cx)
    }

    fn exec_button(
        &self,
        id: impl Into<ElementId>,
        container_id: String,
        cx: &mut Context<Self>,
    ) -> Button {
        let cmd = container_cmd(container_id, ContainerCommand::Exec);
        let btn = Button::new(id)
            .ghost()
            .xsmall()
            .icon(IconName::Terminal)
            .accessibility_label(tr!("wslc.exec"));
        self.bind_command(btn, cmd, false, Some("wslc.exec"), cx)
    }

    fn session_action_button(
        &self,
        id: &'static str,
        icon: IconName,
        label: &'static str,
        command: WslcCommand,
        cx: &mut Context<Self>,
    ) -> Button {
        let ready = self.state.session.is_some() && self.stores.wslc().read(cx).error().is_none();
        self.bind_command(
            small_icon_btn(id, icon, label).outline(),
            command,
            !ready,
            None,
            cx,
        )
    }

    fn drawer_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(item) = self
            .state
            .primary
            .as_ref()
            .and_then(|id| self.state.items.iter().find(|i| &i.id == id))
        else {
            return div().child(tr!("wslc.select_container")).into_any_element();
        };
        let id = item.id.clone();
        let running = item.is_running();
        let tone = container_tone(running);
        let image = prop_str(item, "Image").unwrap_or_default().to_owned();
        let pos = self
            .state
            .visible
            .iter()
            .position(|ix| self.state.items[*ix].id == id);
        let (has_prev, has_next) = (
            pos.is_some_and(|ix| ix > 0),
            pos.is_some_and(|ix| ix + 1 < self.state.visible.len()),
        );
        h_flex()
            .id("wslc-drawer-header")
            .test_support()
            .flex_1()
            .min_w_0()
            .items_center()
            .justify_between()
            .gap_3()
            .pr_2()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(container_title_row(
                        item,
                        status_indicator(tone, state_label(running), cx),
                        cx,
                    ))
                    .when(!image.is_empty(), |col| col.child(mono_xs(image, cx))),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .flex_shrink_0()
                    .when(self.state.visible.len() > 1, |a| {
                        a.children(
                            [
                                (
                                    "wslc-drawer-prev",
                                    IconName::ChevronUp,
                                    "wslc.previous_container",
                                    false,
                                    has_prev,
                                ),
                                (
                                    "wslc-drawer-next",
                                    IconName::ChevronDown,
                                    "wslc.next_container",
                                    true,
                                    has_next,
                                ),
                            ]
                            .map(
                                |(btn_id, icon, lbl, next, enabled)| {
                                    icon_ghost_btn(btn_id, icon, lbl)
                                        .disabled(!enabled)
                                        .on_click(cx.listener(move |t, _, w, cx| {
                                            t.step_drawer_container(next, w, cx)
                                        }))
                                },
                            ),
                        )
                    })
                    .child(self.toggle_button("wslc-drawer-toggle", id.clone(), running, cx))
                    .when(running, |a| {
                        a.child(self.exec_button("wslc-drawer-exec", id.clone(), cx))
                    })
                    .child(self.menu("wslc-drawer-menu", vec![id], cx))
                    .child(
                        icon_ghost_btn("wslc-drawer-close", IconName::Close, "wslc.close_drawer")
                            .on_click(
                                cx.listener(|this, _, win, cx| {
                                    this.close_inspector_drawer(win, cx)
                                }),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn drawer(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let min_width = window.rem_size() * 28.;
        let max_width = (window.viewport_size().width * 0.72).max(min_width);
        let width = (window.viewport_size().width * 0.62).clamp(min_width, max_width);
        let backdrop_color =
            cx.theme()
                .overlay
                .opacity(if cx.theme().is_dark() { 0.42 } else { 0.22 });
        let slide = gpui_kit::px(96.);
        let panel = v_flex()
            .id("wslc-detail")
            .test_support()
            .track_focus(&self.drawer_focus)
            .key_context("WslcContainersDrawer")
            .on_action(cx.listener(|t, _: &CloseInspector, w, cx| t.close_inspector_drawer(w, cx)))
            .on_action(
                cx.listener(|t, _: &PreviousContainer, w, cx| {
                    t.step_drawer_container(false, w, cx)
                }),
            )
            .on_action(
                cx.listener(|t, _: &NextContainer, w, cx| t.step_drawer_container(true, w, cx)),
            )
            .absolute()
            .top_0()
            .right_0()
            .bottom_0()
            .w(width)
            .max_w_full()
            .occlude()
            .bg(cx.theme().background)
            .border_l_1()
            .border_color(cx.theme().border)
            .rounded_l(cx.theme().radius_lg)
            .shadow_xl()
            .child(
                h_flex()
                    .w_full()
                    .px_4()
                    .py_3()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().group_box)
                    .rounded_tl(cx.theme().radius_lg)
                    .child(self.drawer_header(cx)),
            )
            .child(flex_fill().p_3().child(self.inspector.clone()));
        let animated = if cx.reduce_motion() {
            panel.into_any_element()
        } else {
            panel
                .with_animation(
                    ("wslc-drawer-slide", self.state.drawer_epoch),
                    Animation::new(Duration::from_millis(160)),
                    move |this, delta| this.right(-slide + slide * delta),
                )
                .into_any_element()
        };
        div()
            .id("wslc-drawer-layer")
            .absolute()
            .inset_0()
            .child(
                div()
                    .id("wslc-drawer-backdrop")
                    .test_support()
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(backdrop_color)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, win, cx| this.close_inspector_drawer(win, cx)),
                    ),
            )
            .child(animated)
            .into_any_element()
    }

    fn sync_items(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let nav = self.stores.navigation().read(cx).snapshot();
        let on_containers = nav.route == Route::Wslc && nav.wslc_page == WslcPage::Containers;
        let requested = on_containers
            .then(|| {
                nav.session
                    .clone()
                    .zip(nav.container.clone())
                    .map(|(s, id)| WslcContainerRef::new(s, id))
            })
            .flatten();
        let mut items_changed = false;
        {
            let store = self.stores.wslc().read(cx);
            let session = store
                .snapshot()
                .sessions
                .iter()
                .find(|e| Some(&e.id) == nav.session.as_ref() && is_session_ready(e))
                .cloned();
            if self.state.session != session {
                self.state.primary = None;
                self.state.selected.clear();
                self.state.session = session;
                items_changed = true;
            }
            let current = self
                .state
                .session
                .as_ref()
                .and_then(|s| store.resources(&s.id))
                .unwrap_or_default()
                .iter()
                .filter(|r| r.kind == WslcResourceKind::Container);
            if items_changed || !self.state.items.iter().eq(current.clone()) {
                self.state.items = current.cloned().collect();
                items_changed = true;
            }
        }
        if items_changed && (!self.state.selected.is_empty() || self.state.primary.is_some()) {
            let valid: std::collections::HashSet<&str> =
                self.state.items.iter().map(|i| i.id.as_str()).collect();
            self.state.selected.retain(|id| valid.contains(id.as_str()));
            if self
                .state
                .primary
                .as_deref()
                .is_some_and(|id| !valid.contains(id))
            {
                self.state.primary = None;
            }
        }
        let mut reveal = false;
        if requested != self.state.requested_container {
            if let Some(target) = &requested
                && self
                    .state
                    .session
                    .as_ref()
                    .is_some_and(|e| e.id == target.session)
                && self.state.items.iter().any(|i| i.id == target.id)
            {
                self.state.primary = Some(target.id.clone());
                self.state.selected = BTreeSet::from([target.id.clone()]);
                self.state.filter = ContainerFilter::All;
                self.search.update(cx, |s, cx| s.set_value("", window, cx));
                self.state.requested_container = requested;
                reveal = true;
            } else if requested.is_none() {
                self.state.requested_container = None;
            }
        }
        if !on_containers || self.state.session.is_none() || self.state.primary.is_none() {
            self.close_inspector_drawer(window, cx);
        } else {
            self.sync_inspector(window, cx);
        }
        self.filter_items(cx);
        if reveal && let Some(ix) = self.primary_visible_index() {
            self.scroll.scroll_to_item(ix, ScrollStrategy::Top);
            self.open_inspector_drawer(window, cx);
        }
    }

    fn filter_items(&mut self, cx: &App) {
        let query = self.search.read(cx).value().to_lowercase();
        let filter = self.state.filter;
        self.state.visible.clear();
        self.state.visible.extend(
            self.state
                .items
                .iter()
                .enumerate()
                .filter(|(_, item)| {
                    (match filter {
                        ContainerFilter::All => true,
                        ContainerFilter::Running => item.is_running(),
                        ContainerFilter::Stopped => !item.is_running(),
                    }) && (query.is_empty()
                        || crate::contains_ignore_case(&item.name, &query)
                        || crate::contains_ignore_case(&item.id, &query)
                        || prop_str(item, "Image")
                            .is_some_and(|img| crate::contains_ignore_case(img, &query)))
                })
                .map(|(ix, _)| ix),
        );
        self.state.sizes = Rc::new(vec![
            gpui_kit::size(
                gpui_kit::px(0.),
                cx.theme().font_size * 4.25
            );
            self.state.visible.len()
        ]);
    }

    fn select_visible(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.state.visible.get(ix).map(|ix| &self.state.items[*ix]) else {
            return;
        };
        self.state.primary = Some(item.id.clone());
        self.scroll.scroll_to_item(ix, ScrollStrategy::Top);
        self.list_focus.focus(window, cx);
        self.sync_inspector(window, cx);
        cx.notify();
    }

    fn move_selection(&mut self, next: bool, window: &mut Window, cx: &mut Context<Self>) {
        let last = self.state.visible.len().saturating_sub(1);
        let ix = match (self.primary_visible_index(), next) {
            (Some(ix), true) => (ix + 1).min(last),
            (Some(ix), false) => ix.saturating_sub(1),
            (None, true) => 0,
            (None, false) => last,
        };
        self.select_visible(ix, window, cx);
    }

    fn requires_confirmation(&self, command: &WslcCommand) -> bool {
        match command {
            WslcCommand::TerminateSession
            | WslcCommand::Containers {
                command: ContainerCommand::Remove,
                ..
            } => true,
            WslcCommand::Containers {
                ids,
                command: ContainerCommand::Stop | ContainerCommand::Restart,
            } => self
                .state
                .items
                .iter()
                .any(|i| ids.contains(&i.id) && i.is_running()),
            _ => false,
        }
    }

    fn invoke(
        &mut self,
        expected: Option<WslcSession>,
        command: WslcCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.requires_confirmation(&command) {
            self.execute(expected, command, false, cx);
            return;
        }
        let (names, body_key, ok_variant): (Vec<_>, _, _) = match &command {
            WslcCommand::TerminateSession => (
                self.state
                    .items
                    .iter()
                    .filter(|i| i.is_running())
                    .map(|i| i.name.clone())
                    .collect(),
                "wslc.confirm_session",
                ButtonVariant::Primary,
            ),
            WslcCommand::Containers { ids, command: c } => (
                self.state
                    .items
                    .iter()
                    .filter(|i| ids.contains(&i.id))
                    .map(|i| i.name.clone())
                    .collect(),
                match c {
                    ContainerCommand::Remove => "wslc.confirm_delete",
                    ContainerCommand::Restart => "wslc.confirm_restart",
                    _ => "wslc.confirm_stop",
                },
                if *c == ContainerCommand::Remove {
                    ButtonVariant::Danger
                } else {
                    ButtonVariant::Primary
                },
            ),
            _ => (Vec::new(), "wslc.confirm_stop", ButtonVariant::Primary),
        };
        let title = tr!(
            "wslc.confirm_title",
            action = command_label(&command),
            session = expected.as_ref().map_or("", |s| s.id.as_str())
        );
        let body = tr!(
            body_key,
            names = if names.is_empty() {
                tr!("wslc.no_running")
            } else {
                names.join(", ")
            }
        );
        let weak = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (weak, expected, command) = (weak.clone(), expected.clone(), command.clone());
            dialog
                .title(title.clone())
                .child(body.clone())
                .button_props(
                    DialogButtonProps::default()
                        .show_cancel(true)
                        .ok_text(command_label(&command))
                        .ok_variant(ok_variant)
                        .cancel_text(tr!("common.cancel")),
                )
                .on_ok(move |_, _, cx| {
                    weak.update(cx, |this, cx| {
                        this.execute(expected.clone(), command.clone(), true, cx)
                    })
                    .unwrap_or(false)
                })
        });
    }

    fn execute(
        &mut self,
        expected: Option<WslcSession>,
        command: WslcCommand,
        confirmed: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        self.state.error = self
            .coordinator
            .update(cx, |c, cx| c.wslc_command(expected, command, confirmed, cx))
            .err();
        cx.notify();
        self.state.error.is_none()
    }

    fn lock_hint(&self, command: &WslcCommand, cx: &App) -> Option<String> {
        cx.global::<AppServices>()
            .locks()
            .check(command.locks(self.state.session.as_ref()))
            .err()
            .map(|e| wsldesktop_ui::error::render(&e))
    }

    fn run(&self, cx: &mut Context<Self>) {
        if let Some(session) = self.state.session.clone() {
            let image = self
                .state
                .primary
                .as_ref()
                .and_then(|id| self.state.items.iter().find(|i| &i.id == id))
                .and_then(|i| prop_str(i, "Image"))
                .unwrap_or_default();
            cx.emit(RunRequested {
                session,
                options: RunContainerOptions::new(image),
            });
        }
    }

    fn refresh_clicked(&mut self, cx: &mut Context<Self>) {
        let page = self.stores.navigation().read(cx).snapshot().wslc_page;
        self.stores.wslc().update(cx, |store, cx| {
            if page == WslcPage::Registries {
                store.request_registries(cx);
            } else {
                store.request_refresh(cx);
                if let Some(session) = &self.state.session {
                    store.request_resources(&session.id, None, cx);
                }
            }
        });
    }

    fn row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let item = &self.state.items[ix];
        let id = item.id.clone();
        let (pick, toggle) = (id.clone(), id.clone());
        let running = item.is_running();
        let tone = container_tone(running);
        let image = prop_str(item, "Image").unwrap_or_default();
        let ports = prop_str(item, "Ports").filter(|v| !v.trim().is_empty());
        let short_id = if id.len() > 12 { &id[..12] } else { &id };
        let mut parts = Vec::new();
        if !image.is_empty() {
            parts.push(image);
        }
        if let Some(ports) = ports {
            parts.push(ports);
        } else if !short_id.is_empty() && short_id != item.name {
            parts.push(short_id);
        }
        let subtitle = parts.join(" · ");
        let is_primary = self.state.primary.as_ref() == Some(&id);
        let (hover_bg, active_bg) = (cx.theme().list_hover, cx.theme().list_active);
        let open_tip = if image.is_empty() {
            item.name.clone()
        } else {
            format!("{} — {image}", item.name)
        };
        let acting = self.stores.wslc().read(cx).is_acting();
        h_flex()
            .id(format!("wslc-row-{id}"))
            .test_support()
            .w_full()
            .h(cx.theme().font_size * 4.25)
            .px_3()
            .items_center()
            .gap_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .when(is_primary, move |r| r.bg(active_bg))
            .when(!is_primary, move |r| r.hover(move |s| s.bg(hover_bg)))
            .child(
                Checkbox::new(format!("wslc-row-check-{id}"))
                    .accessibility_label(tr!("wslc.select_named", name = item.name))
                    .checked(self.state.selected.contains(&id))
                    .on_change(cx.listener(move |this, checked, _, cx| {
                        if *checked {
                            this.state.selected.insert(toggle.clone());
                        } else {
                            this.state.selected.remove(&toggle);
                        }
                        cx.notify();
                    })),
            )
            .child(
                v_flex()
                    .id(format!("wslc-row-open-{id}"))
                    .role(gpui_kit::Role::Button)
                    .aria_label(item.name.clone())
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .justify_center()
                    .gap_0p5()
                    .tooltip(move |win, cx| Tooltip::new(open_tip.clone()).build(win, cx))
                    .on_click(cx.listener(move |this, _, win, cx| {
                        this.state.primary = Some(pick.clone());
                        this.list_focus.focus(win, cx);
                        this.open_inspector_drawer(win, cx);
                    }))
                    .child(container_title_row(
                        item,
                        semantic_tag(tone, state_label(running), cx),
                        cx,
                    ))
                    .when(!subtitle.is_empty(), |col| {
                        col.child(mono_xs(subtitle, cx).pl_4())
                    })
                    .test_support(),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .flex_shrink_0()
                    .when(running, |a| {
                        a.child(self.exec_button(format!("wslc-row-exec-{id}"), id.clone(), cx))
                    })
                    .child(
                        self.toggle_button(
                            format!("wslc-row-toggle-{id}"),
                            id.clone(),
                            running,
                            cx,
                        )
                        .loading(acting),
                    )
                    .child(self.menu(format!("wslc-row-menu-{id}"), vec![id], cx))
                    .child(
                        Icon::new(IconName::ChevronRight)
                            .xsmall()
                            .text_color(cx.theme().muted_foreground),
                    ),
            )
            .into_any_element()
    }

    fn menu(
        &self,
        id: impl Into<ElementId>,
        ids: Vec<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let weak = cx.entity().downgrade();
        let expected = self.state.session.clone();
        let lock_cmd = WslcCommand::Containers {
            ids: ids.clone(),
            command: ContainerCommand::Remove,
        };
        let hint = self.lock_hint(&lock_cmd, cx);
        let selected: Vec<_> = self
            .state
            .items
            .iter()
            .filter(|i| ids.contains(&i.id))
            .collect();
        let labels: Vec<_> = [
            ContainerCommand::Start,
            ContainerCommand::Stop,
            ContainerCommand::Restart,
            ContainerCommand::Exec,
            ContainerCommand::Remove,
        ]
        .into_iter()
        .map(|action| {
            let cmd = WslcCommand::Containers {
                ids: ids.clone(),
                command: action,
            };
            let unavailable = selected.is_empty()
                || match action {
                    ContainerCommand::Start => selected.iter().all(|i| i.is_running()),
                    ContainerCommand::Stop => selected.iter().all(|i| !i.is_running()),
                    ContainerCommand::Exec => selected.iter().any(|i| !i.is_running()),
                    _ => false,
                };
            (action, self.entry_label(&cmd), unavailable)
        })
        .collect();
        ellipsis_menu_btn(id, "wslc.container_actions", ids.is_empty())
            .when_some(hint, |b, h| b.tooltip(h))
            .dropdown_menu(move |menu, _, cx| {
                build_container_menu(menu, &ids, &labels, expected.clone(), weak.clone(), cx)
            })
            .into_any_element()
    }

    fn entry_label(&self, command: &WslcCommand) -> String {
        if self.requires_confirmation(command) {
            tr!(match command {
                WslcCommand::Containers {
                    command: ContainerCommand::Remove,
                    ..
                } => "wslc.remove_entry",
                WslcCommand::Containers {
                    command: ContainerCommand::Restart,
                    ..
                } => "wslc.restart_entry",
                WslcCommand::Containers {
                    command: ContainerCommand::Stop,
                    ..
                } => "wslc.stop_entry",
                _ => "wslc.stop_session",
            })
        } else {
            command_label(command)
        }
    }

    fn master(&self, cx: &mut Context<Self>) -> AnyElement {
        let focus_ring = cx.theme().ring;
        let filter = match self.state.filter {
            ContainerFilter::All => 0,
            ContainerFilter::Running => 1,
            ContainerFilter::Stopped => 2,
        };
        let total = self.state.items.len();
        let running = self.state.items.iter().filter(|i| i.is_running()).count();
        let filter_bar = [
            (tr!("wslc.all"), total),
            (tr!("wslc.running"), running),
            (tr!("wslc.stopped"), total.saturating_sub(running)),
        ]
        .into_iter()
        .fold(
            TabBar::new("wslc-container-filter")
                .segmented()
                .selected_index(filter),
            |bar, (label, count)| bar.child(Tab::new().label(format!("{label} ({count})"))),
        )
        .on_click(cx.listener(|this, ix, _, cx| {
            this.state.filter = match ix {
                1 => ContainerFilter::Running,
                2 => ContainerFilter::Stopped,
                _ => ContainerFilter::All,
            };
            this.filter_items(cx);
            cx.notify();
        }));
        let all_selected = !self.state.visible.is_empty()
            && self
                .state
                .visible
                .iter()
                .all(|ix| self.state.selected.contains(&self.state.items[*ix].id));
        let viewport = bordered_bg(flex_fill(), cx)
            .id("wslc-container-viewport")
            .track_focus(&self.list_focus)
            .key_context("WslcContainers")
            .overflow_hidden()
            .focus_visible(move |s| s.border_color(focus_ring))
            .on_action(cx.listener(|t, _: &NextContainer, w, cx| t.move_selection(true, w, cx)))
            .on_action(
                cx.listener(|t, _: &PreviousContainer, w, cx| t.move_selection(false, w, cx)),
            )
            .on_action(cx.listener(|t, _: &FirstContainer, w, cx| t.select_visible(0, w, cx)))
            .on_action(cx.listener(|t, _: &LastContainer, w, cx| {
                t.select_visible(t.state.visible.len().saturating_sub(1), w, cx)
            }))
            .on_action(cx.listener(|t, _: &OpenInspector, w, cx| {
                if !t.list_focus.is_focused(w) {
                    cx.propagate();
                    return;
                }
                if t.state.primary.is_none()
                    && let Some(&first) = t.state.visible.first()
                {
                    t.state.primary = Some(t.state.items[first].id.clone());
                }
                t.open_inspector_drawer(w, cx);
            }))
            .on_action(cx.listener(|t, _: &ToggleSelection, w, cx| {
                if !t.list_focus.is_focused(w) {
                    cx.propagate();
                    return;
                }
                if let Some(id) = &t.state.primary {
                    if !t.state.selected.remove(id) {
                        t.state.selected.insert(id.clone());
                    }
                    cx.notify();
                }
            }))
            .child(
                gpui_kit::component::v_virtual_list(
                    cx.entity(),
                    "wslc-container-list",
                    self.state.sizes.clone(),
                    |this, range, _, cx| {
                        range
                            .map(|ix| this.row(this.state.visible[ix], cx))
                            .collect()
                    },
                )
                .track_scroll(&self.scroll)
                .size_full(),
            )
            .vertical_scrollbar(&self.scroll);
        surface_panel("wslc-master", cx)
            .size_full()
            .min_h_0()
            .p_3()
            .gap_2p5()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w(gpui_kit::rems(10.))
                            .child(Input::new(&self.search).id("wslc-container-search").small()),
                    )
                    .child(filter_bar),
            )
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .pb_1()
                    .child(check_box(
                        "wslc-select-all",
                        "wslc.select_all",
                        all_selected,
                        |this, checked, _, cx| {
                            for ix in &this.state.visible {
                                let id = this.state.items[*ix].id.clone();
                                if checked {
                                    this.state.selected.insert(id);
                                } else {
                                    this.state.selected.remove(&id);
                                }
                            }
                            cx.notify();
                        },
                        cx,
                    ))
                    .child(muted_xs(
                        tr!("wslc.selected_count", count = self.state.selected.len()),
                        cx,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .truncate()
                            .when(
                                !self.state.visible.is_empty() && self.state.selected.is_empty(),
                                |el| el.child(tr!("wslc.container_details_hint")),
                            ),
                    )
                    .child(self.menu(
                        "wslc-bulk-menu",
                        self.state.selected.iter().cloned().collect(),
                        cx,
                    )),
            )
            .child(viewport)
            .when(self.state.visible.is_empty(), |v| {
                v.child(muted_sm(tr!("wslc.empty"), cx))
            })
            .into_any_element()
    }

    fn render_guide(
        &self,
        environment: WslcEnvironment,
        acting: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (id, title, body) = match environment {
            WslcEnvironment::NotInstalled => ("wslc-missing", "wslc.missing", "wslc.missing_body"),
            WslcEnvironment::UnsupportedVersion => (
                "wslc-unsupported",
                "wslc.unsupported",
                "wslc.unsupported_body",
            ),
            WslcEnvironment::DisabledByPolicy => ("wslc-policy", "wslc.policy", "wslc.policy_body"),
            WslcEnvironment::ServiceUnavailable => {
                ("wslc-service", "wslc.service", "wslc.service_body")
            }
            WslcEnvironment::PermissionDenied => {
                ("wslc-permission", "wslc.permission", "wslc.permission_body")
            }
            _ => ("wslc-standby", "wslc.standby", "wslc.standby_body"),
        };
        let can_start = matches!(
            environment,
            WslcEnvironment::Standby | WslcEnvironment::Ready
        );
        let icon = if can_start {
            IconName::Container
        } else {
            IconName::Shield
        };
        empty_state(id, icon, tr!(title), tr!(body), cx)
            .child(
                h_flex()
                    .gap_2()
                    .when(can_start, |a| {
                        a.child(
                            small_icon_btn(
                                "wslc-start-default",
                                IconName::Play,
                                "wslc.start_default",
                            )
                            .primary()
                            .disabled(acting)
                            .on_click(cx.listener(
                                |this, _, win, cx| {
                                    this.invoke(None, WslcCommand::StartDefaultSession, win, cx)
                                },
                            )),
                        )
                    })
                    .child(
                        small_icon_btn(
                            "wslc-guide-settings",
                            IconName::Settings,
                            "wslc.open_settings",
                        )
                        .outline()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.stores
                                .navigation()
                                .update(cx, |s, cx| s.set_route(Route::Settings, cx))
                        })),
                    ),
            )
            .into_any_element()
    }
}

impl Render for WslcView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _ = &self.subscriptions;
        let store = self.stores.wslc().read(cx);
        let environment = store.snapshot().environment;
        let ready = self.state.session.is_some() && store.error().is_none();
        let acting = store.is_acting();
        let error = self
            .state
            .error
            .as_ref()
            .or(store.action_error())
            .or(store.error())
            .or_else(|| {
                self.state
                    .session
                    .as_ref()
                    .and_then(|s| store.resource_error(&s.id))
            })
            .map(wsldesktop_ui::error::render);
        let nav = self.stores.navigation().read(cx).snapshot();
        let page = nav.wslc_page;
        let tooltip = nav
            .session
            .clone()
            .unwrap_or_else(|| tr!("wslc.session_placeholder"));
        fill_col("wslc-view")
            .gap_3()
            .child(
                h_flex()
                    .id("wslc-toolbar")
                    .test_support()
                    .w_full()
                    .gap_2()
                    .child(
                        div()
                            .id("wslc-session-tooltip")
                            .min_w(gpui_kit::rems(10.))
                            .flex_1()
                            .tooltip(move |win, cx| Tooltip::new(tooltip.clone()).build(win, cx))
                            .child(
                                Select::new(&self.picker)
                                    .id("session-select")
                                    .small()
                                    .placeholder(tr!("wslc.session_placeholder")),
                            ),
                    )
                    .child(self.session_action_button(
                        "wslc-session-shell",
                        IconName::Terminal,
                        "wslc.shell",
                        WslcCommand::SessionShell,
                        cx,
                    ))
                    .child(self.session_action_button(
                        "wslc-session-stop",
                        IconName::Square,
                        "wslc.stop_session",
                        WslcCommand::TerminateSession,
                        cx,
                    ))
                    .child(
                        small_icon_btn("wslc-refresh", IconName::RefreshCw, "common.refresh")
                            .outline()
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_clicked(cx))),
                    )
                    .when(page == WslcPage::Containers, |bar| {
                        bar.child(
                            small_icon_btn("wslc-run", IconName::Play, "wslc.run_entry")
                                .track_focus(&self.run_focus)
                                .primary()
                                .disabled(!ready)
                                .on_click(cx.listener(|this, _, win, cx| {
                                    this.run_focus.focus(win, cx);
                                    this.run(cx);
                                })),
                        )
                    }),
            )
            .when_some(error, |v, e| {
                v.child(danger_text(e, cx).id("wslc-error").test_support())
            })
            .when(!ready && page != WslcPage::Registries, |v| {
                v.child(self.render_guide(environment, acting, cx))
            })
            .when(ready && page == WslcPage::Containers, |v| {
                let drawer = (self.state.inspector_open && self.state.primary.is_some())
                    .then(|| self.drawer(window, cx));
                v.child(
                    flex_fill()
                        .id("wslc-containers-stage")
                        .relative()
                        .overflow_hidden()
                        .child(self.master(cx))
                        .children(drawer),
                )
            })
            .when(
                page == WslcPage::Registries || (ready && page != WslcPage::Containers),
                |v| v.child(flex_fill().child(self.resources_view.clone())),
            )
    }
}

fn build_container_menu(
    mut menu: PopupMenu,
    ids: &[String],
    labels: &[(ContainerCommand, String, bool)],
    expected: Option<WslcSession>,
    weak: gpui_kit::WeakEntity<WslcView>,
    cx: &App,
) -> PopupMenu {
    let lock_cmd = WslcCommand::Containers {
        ids: ids.to_vec(),
        command: ContainerCommand::Remove,
    };
    let lock_error = cx
        .global::<AppServices>()
        .locks()
        .check(lock_cmd.locks(expected.as_ref()))
        .err();
    let locked = lock_error.is_some();
    if let Some(error) = lock_error {
        menu = menu.label(wsldesktop_ui::error::render(&error));
    }
    for (action, label, unavailable) in labels {
        if *action == ContainerCommand::Remove {
            menu = menu.separator();
        }
        let cmd = WslcCommand::Containers {
            ids: ids.to_vec(),
            command: *action,
        };
        let (weak, expected) = (weak.clone(), expected.clone());
        menu = menu.item(
            PopupMenuItem::new(label.clone())
                .disabled(*unavailable || locked)
                .on_click(move |_, win, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.invoke(expected.clone(), cmd.clone(), win, cx)
                    });
                }),
        );
    }
    menu
}

fn container_title_row(item: &WslcResource, badge: Div, cx: &App) -> Div {
    h_flex()
        .items_center()
        .gap_2()
        .min_w_0()
        .child(status_dot(container_tone(item.is_running()), cx))
        .child(heading_sm(item.name.clone(), cx).truncate())
        .child(badge)
}

fn container_cmd(id: String, command: ContainerCommand) -> WslcCommand {
    WslcCommand::Containers {
        ids: vec![id],
        command,
    }
}

fn container_tone(running: bool) -> StatusTone {
    if running {
        StatusTone::Success
    } else {
        StatusTone::Muted
    }
}

fn state_label(running: bool) -> String {
    tr!(if running {
        "wslc.running"
    } else {
        "wslc.stopped"
    })
}

fn icon_ghost_btn(id: &'static str, icon: IconName, label: &'static str) -> Button {
    Button::new(id)
        .ghost()
        .xsmall()
        .icon(icon)
        .accessibility_label(tr!(label))
        .tooltip(tr!(label))
}

fn command_label(command: &WslcCommand) -> String {
    tr!(match command {
        WslcCommand::StartDefaultSession => "wslc.start_default",
        WslcCommand::TerminateSession => "wslc.stop_session_action",
        WslcCommand::SessionShell => "wslc.shell",
        WslcCommand::RunInteractive(_) => "wslc.run_action",
        WslcCommand::Containers { command, .. } => match command {
            ContainerCommand::Start => "wslc.start",
            ContainerCommand::Stop => "wslc.stop",
            ContainerCommand::Restart => "wslc.restart",
            ContainerCommand::Remove => "wslc.remove",
            ContainerCommand::Exec => "wslc.exec",
        },
    })
}
