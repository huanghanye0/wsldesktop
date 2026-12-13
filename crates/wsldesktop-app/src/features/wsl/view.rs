use super::dialog::{DialogAction, open_dialog, set_input_value, set_placeholders};
use crate::{
    coordinator::{AppCoordinator, AppStores},
    services::AppServices,
};
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Div, ElementId, Entity, EventEmitter, IntoElement,
    MouseButton, Pixels, Render, Size, Subscription, Window,
    assets::IconName,
    base::TestSupportExt,
    component::{
        ActiveTheme, Disableable, Icon, Sizable, StyledExt, VirtualListScrollHandle, WindowExt,
        button::{Button, ButtonVariants},
        h_flex,
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu, PopupMenuItem},
        notification::Notification,
        scroll::ScrollableElement,
        tab::{Tab, TabBar},
        tooltip::Tooltip,
        v_flex, v_virtual_list,
    },
    div,
    prelude::*,
};
use std::{path::Path, rc::Rc};
use wsldesktop_core::{
    error::DomainError,
    migration::WslVersion,
    ports::{DistroState, ElevatedAction, WslDistro, WslEnvironment},
    resource_lock::ResourceLock,
    task::{CancellationKind, TaskKind, TaskState, TaskTarget},
    wsl_lifecycle::{DistroCommand, WslConfirmation, command_available},
};
use wsldesktop_ui::{
    primitives::{
        StatusTone, capacity_meter, danger_text, empty_state, metadata_chip, ratio_u64,
        status_indicator, surface_panel, usage_tone,
    },
    task::bytes,
    tr,
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum DistroFilter {
    #[default]
    All,
    Running,
    Stopped,
}

#[derive(Clone)]
enum ListItem {
    Group(bool),
    Distro(Box<WslDistro>),
}

pub(super) struct DistroMenuState {
    pub(super) distro: WslDistro,
    pub(super) runtime_ready: bool,
    pub(super) pending: bool,
    pub(super) locked: bool,
    pub(super) migration_available: bool,
    pub(super) disabled: bool,
}

pub struct WslView {
    coordinator: Entity<AppCoordinator>,
    stores: AppStores,
    search: Entity<InputState>,
    filter: DistroFilter,
    items: Vec<ListItem>,
    sizes: Rc<Vec<Size<Pixels>>>,
    scroll: VirtualListScrollHandle,
    _subscriptions: Vec<Subscription>,
    error: Option<DomainError>,
}
impl EventEmitter<super::InstallRequested> for WslView {}
impl EventEmitter<super::DetailsRequested> for WslView {}

impl WslView {
    pub fn new(
        coordinator: Entity<AppCoordinator>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let stores = coordinator.read(cx).stores().clone();
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(tr!("wsl.search_placeholder"))
                .clean_on_escape()
        });
        let _subscriptions = vec![
            cx.observe(stores.wsl(), |this, _, cx| {
                this.sync_items(cx);
                cx.notify();
            }),
            cx.observe(stores.tasks(), |_, _, cx| cx.notify()),
            cx.observe_in(stores.settings(), window, |this, _, w, cx| {
                set_placeholders(&[(&this.search, tr!("wsl.search_placeholder"))], w, cx);
                cx.notify();
            }),
            cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.sync_items(cx);
                    cx.notify();
                }
            }),
        ];
        let mut this = Self {
            coordinator,
            stores,
            search,
            filter: DistroFilter::All,
            items: Vec::new(),
            sizes: Rc::default(),
            scroll: VirtualListScrollHandle::new(),
            _subscriptions,
            error: None,
        };
        this.sync_items(cx);
        this
    }

    fn set_filter(&mut self, filter: DistroFilter, cx: &mut Context<Self>) {
        if self.filter != filter {
            self.filter = filter;
            self.sync_items(cx);
            cx.notify();
        }
    }

    fn clear_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter = DistroFilter::All;
        set_input_value(&self.search, "", window, cx);
        self.sync_items(cx);
        cx.notify();
    }

    fn sync_items(&mut self, cx: &App) {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let mut groups: [Vec<&WslDistro>; 3] = Default::default();
        for distro in &self.stores.wsl().read(cx).snapshot().distros {
            let state_match = match self.filter {
                DistroFilter::All => true,
                DistroFilter::Running => distro.state == DistroState::Running,
                DistroFilter::Stopped => distro.state != DistroState::Running,
            };
            if !state_match {
                continue;
            }
            if !query.is_empty()
                && !crate::contains_ignore_case(&distro.name, &query)
                && !distro
                    .base_path
                    .as_ref()
                    .is_some_and(|p| crate::contains_ignore_case(&p.to_string_lossy(), &query))
            {
                continue;
            }
            let group = if distro.is_orphaned {
                2
            } else {
                usize::from(distro.is_managed)
            };
            groups[group].push(distro);
        }
        self.items.clear();
        for (group, members) in groups.into_iter().enumerate() {
            if group > 0 && !members.is_empty() {
                self.items.push(ListItem::Group(group == 1));
            }
            self.items.extend(
                members
                    .into_iter()
                    .map(|d| ListItem::Distro(Box::new(d.clone()))),
            );
        }
        let font = cx.theme().font_size;
        self.sizes = Rc::new(
            self.items
                .iter()
                .map(|item| {
                    let scale = if matches!(item, ListItem::Group(_)) {
                        2.25
                    } else {
                        5.25
                    };
                    gpui_kit::size(gpui_kit::px(0.), font * scale)
                })
                .collect(),
        );
    }

    fn action(
        &mut self,
        distro: WslDistro,
        command: DistroCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.error = execute_distro_command(&self.coordinator, distro, command, window, cx).err();
        cx.notify();
    }

    fn effective_state(&self, distro: &WslDistro, runtime_ready: bool, cx: &App) -> DistroState {
        let base = if runtime_ready {
            distro.state
        } else {
            DistroState::Unknown
        };
        let Some(record) = self.stores.tasks().read(cx).records().iter().find(|r| {
            r.state == TaskState::Running && r.target == TaskTarget::WslDistro(distro.name.clone())
        }) else {
            return base;
        };
        match record.kind {
            TaskKind::WslExport => DistroState::Exporting,
            TaskKind::WslClone if record.cancellation == CancellationKind::Cancellable => {
                DistroState::Exporting
            }
            TaskKind::WslClone | TaskKind::WslImport => DistroState::Importing,
            TaskKind::DiskCompaction | TaskKind::OptimizeVhdCompact => DistroState::Compacting,
            _ => base,
        }
    }

    fn row(&self, distro: &WslDistro, cx: &mut Context<Self>) -> AnyElement {
        let details = distro.clone();
        let wsl_store = self.stores.wsl().read(cx);
        let runtime_ready = wsl_store.snapshot().environment == WslEnvironment::Ready;
        let pending = wsl_store.is_action_pending(&distro.name);
        let migration_available =
            wsl_store.is_migration_available(&distro.name) && distro.registry_id.is_some();
        let mut display = distro.clone();
        display.state = self.effective_state(distro, runtime_ready, cx);
        let distro = &display;
        let lock = lock_hint(ResourceLock::WslDistroExclusive(distro.name.clone()), cx);
        let muted = distro.is_managed || distro.is_orphaned;
        let name = match &distro.flavor {
            Some(flavor) => format!(
                "{} · {flavor} {}",
                distro.name,
                distro.os_version.as_deref().unwrap_or_default()
            ),
            None => distro.name.clone(),
        };
        let (disk, disk_ratio) = disk_usage(distro);
        let autostart = self
            .stores
            .settings()
            .read(cx)
            .preferences()
            .autostart_wsl_distros
            .contains(&distro.name);
        let (toggle_cmd, toggle_icon) = toggle_command(distro.state);
        let blocked = !runtime_ready || lock.is_some() || pending;
        let weak = cx.entity().downgrade();
        let (menu_distro, terminal, toggle, row_details) = (
            distro.clone(),
            distro.clone(),
            distro.clone(),
            details.clone(),
        );
        let menu_button = distro_menu_button(
            format!("wsl-menu-{}", distro.name),
            self.coordinator.clone(),
            DistroMenuState {
                distro: distro.clone(),
                runtime_ready,
                pending,
                locked: lock.is_some(),
                migration_available,
                disabled: false,
            },
            move |cmd, w, cx| {
                let d = menu_distro.clone();
                let _ = weak.update(cx, |this, cx| this.action(d, cmd, w, cx));
            },
        );
        let disk_tip = disk.clone();
        let disk_col = v_flex()
            .id(format!("wsl-disk-{}", distro.name))
            .test_support()
            .aria_label(disk.clone())
            .w(gpui_kit::rems(13.))
            .flex_shrink_0()
            .gap_1()
            .tooltip(move |w, cx| Tooltip::new(disk_tip.clone()).build(w, cx))
            .child(
                div()
                    .w_full()
                    .text_right()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_xs()
                    .truncate()
                    .child(disk),
            )
            .child(capacity_meter(disk_ratio, usage_tone(disk_ratio), cx));
        let actions =
            h_flex()
                .items_center()
                .gap_1()
                .flex_shrink_0()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    row_action_button(
                        format!("wsl-terminal-{}", distro.name),
                        IconName::Terminal,
                        tr!("wsl.terminal"),
                        blocked || !command_available(distro, DistroCommand::Terminal),
                        lock.clone(),
                    )
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.action(terminal.clone(), DistroCommand::Terminal, w, cx)
                    })),
                )
                .child(
                    row_action_button(
                        format!("wsl-toggle-{}", distro.name),
                        toggle_icon,
                        command_label(toggle_cmd),
                        blocked || !command_available(distro, toggle_cmd),
                        lock.clone(),
                    )
                    .loading(pending)
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.action(toggle.clone(), toggle_cmd, w, cx)
                    })),
                )
                .child(menu_button);
        let primary = h_flex()
            .id(format!("wsl-primary-{}", distro.name))
            .test_support()
            .w_full()
            .items_center()
            .gap_2()
            .h_8()
            .child(distro_status(distro.state, cx))
            .when(distro.is_default, |r| {
                r.child(
                    Icon::new(IconName::Star)
                        .xsmall()
                        .text_color(cx.theme().warning),
                )
            })
            .child(
                h_flex().flex_1().min_w_0().justify_start().child(
                    Button::new(format!("wsl-name-{}", distro.name))
                        .ghost()
                        .small()
                        .label(name.clone())
                        .max_w_full()
                        .tooltip(name)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(super::DetailsRequested(details.clone()));
                        })),
                ),
            )
            .child(metadata_chip(version_label(distro.version), cx))
            .when(autostart, |r| {
                r.child(metadata_chip(tr!("wsl.autostart"), cx))
            })
            .child(disk_col)
            .child(actions);
        let secondary = h_flex()
            .id(format!("wsl-secondary-{}", distro.name))
            .test_support()
            .w_full()
            .items_center()
            .gap_2()
            .text_xs()
            .min_w_0()
            .child(
                Icon::new(IconName::FolderOpen)
                    .xsmall()
                    .text_color(cx.theme().muted_foreground),
            )
            .child(distro_path_label(
                format!("wsl-path-{}", distro.name),
                distro.base_path.as_deref(),
                cx,
            ))
            .when_some(lock, |r, lock| {
                r.child(
                    div()
                        .id(format!("wsl-lock-{}", distro.name))
                        .test_support()
                        .text_color(cx.theme().warning)
                        .max_w(gpui_kit::rems(18.))
                        .truncate()
                        .child(lock),
                )
            });
        let hover_bg = cx.theme().list_hover;
        v_flex()
            .id(format!("wsl-row-{}", distro.name))
            .test_support()
            .w_full()
            .h(cx.theme().font_size * 5.25)
            .px_4()
            .py_2()
            .justify_center()
            .gap_1p5()
            .border_b_1()
            .border_color(cx.theme().border)
            .hover(move |s| s.bg(hover_bg))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(super::DetailsRequested(row_details.clone()));
            }))
            .when(muted, |r| r.opacity(0.68))
            .text_color(if muted {
                cx.theme().muted_foreground
            } else {
                cx.theme().foreground
            })
            .child(primary)
            .child(secondary)
            .into_any_element()
    }
}

impl Render for WslView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.stores.wsl().read(cx);
        let snapshot = store.snapshot();
        let ready = store.has_snapshot() && snapshot.environment == WslEnvironment::Ready;
        let guide = match (
            store.has_snapshot(),
            snapshot.environment,
            snapshot.distros.is_empty(),
        ) {
            (false, _, _) => Some(("wsl-loading", "wsl.loading", "wsl.loading_body")),
            (true, WslEnvironment::NotInstalled, _) => {
                Some(("wsl-missing", "wsl.missing", "wsl.missing_body"))
            }
            (true, WslEnvironment::ServiceUnavailable, _) => {
                Some(("wsl-service", "wsl.service", "wsl.service_body"))
            }
            (true, WslEnvironment::Ready, true) => {
                Some(("wsl-empty", "wsl.empty", "wsl.empty_body"))
            }
            _ => None,
        };
        let error = self
            .error
            .as_ref()
            .or(store.action_error())
            .or(store.error())
            .map(wsldesktop_ui::error::render);
        let warnings: Vec<_> = store.warnings().map(wsldesktop_ui::error::render).collect();
        let global_lock = lock_hint(ResourceLock::WslGlobalExclusive, cx);
        let total_count = snapshot.distros.len();
        let running_count = snapshot
            .distros
            .iter()
            .filter(|d| d.state == DistroState::Running)
            .count();
        let stopped_count = total_count.saturating_sub(running_count);
        let filter_ix = match self.filter {
            DistroFilter::All => 0,
            DistroFilter::Running => 1,
            DistroFilter::Stopped => 2,
        };
        let toolbar = h_flex()
            .id("wsl-toolbar")
            .test_support()
            .w_full()
            .items_center()
            .gap_2()
            .child(div().flex_1().min_w_0().when(ready, |slot| {
                let tone = if running_count > 0 {
                    StatusTone::Success
                } else {
                    StatusTone::Muted
                };
                slot.child(status_indicator(
                    tone,
                    tr!(
                        "shell.wsl_count",
                        running = running_count,
                        total = total_count
                    ),
                    cx,
                ))
            }))
            .child(
                toolbar_button(
                    "wsl-install",
                    IconName::Download,
                    tr!("wsl_install.online_entry"),
                    !ready,
                )
                .primary()
                .on_click(cx.listener(|_, _, _, cx| cx.emit(super::InstallRequested::Online))),
            )
            .child(
                toolbar_button(
                    "wsl-import",
                    IconName::Upload,
                    tr!("wsl_install.local_entry"),
                    !ready,
                )
                .outline()
                .on_click(cx.listener(|_, _, _, cx| cx.emit(super::InstallRequested::Local))),
            )
            .child(
                toolbar_button(
                    "wsl-shutdown",
                    IconName::Power,
                    tr!("wsl.shutdown"),
                    !ready || global_lock.is_some(),
                )
                .outline()
                .when_some(global_lock.clone(), |b, h| b.tooltip(h))
                .on_click(on_open_dialog(&self.coordinator, DialogAction::Shutdown)),
            )
            .child(
                toolbar_button(
                    "wsl-update",
                    IconName::RotateCw,
                    tr!("wsl.update"),
                    global_lock.is_some(),
                )
                .outline()
                .when_some(global_lock, |b, h| b.tooltip(h))
                .on_click(on_open_dialog(
                    &self.coordinator,
                    DialogAction::Elevate(ElevatedAction::WslUpdate),
                )),
            );
        let filter_bar = (total_count > 0).then(|| {
            let search = Input::new(&self.search)
                .id("wsl-search-input")
                .small()
                .cleanable(true)
                .prefix(
                    Icon::new(IconName::Search)
                        .xsmall()
                        .text_color(cx.theme().muted_foreground),
                );
            let tabs = TabBar::new("wsl-status-filter")
                .segmented()
                .small()
                .selected_index(filter_ix)
                .on_click(cx.listener(|this, ix: &usize, _, cx| {
                    this.set_filter(
                        match *ix {
                            1 => DistroFilter::Running,
                            2 => DistroFilter::Stopped,
                            _ => DistroFilter::All,
                        },
                        cx,
                    );
                }))
                .child(Tab::new().label(format!("{} ({total_count})", tr!("common.all"))))
                .child(Tab::new().label(format!("{} ({running_count})", tr!("wsl.running"))))
                .child(Tab::new().label(format!("{} ({stopped_count})", tr!("wsl.stopped"))));
            h_flex()
                .id("wsl-filter-bar")
                .test_support()
                .w_full()
                .items_center()
                .gap_2()
                .child(div().flex_1().min_w_0().child(search))
                .child(tabs)
        });
        let list_panel = (store.has_snapshot() && !self.items.is_empty()).then(|| {
            let total_height = self
                .sizes
                .iter()
                .fold(gpui_kit::px(2.), |sum, item| sum + item.height);
            let list = v_virtual_list(
                cx.entity(),
                "wsl-list",
                self.sizes.clone(),
                |this, range, _, cx| {
                    range
                        .map(|ix| match this.items[ix].clone() {
                            ListItem::Distro(d) => this.row(&d, cx),
                            ListItem::Group(m) => group_header(m, cx),
                        })
                        .collect()
                },
            )
            .track_scroll(&self.scroll)
            .size_full();
            surface_panel("wsl-list-panel", cx)
                .flex_1()
                .min_h_0()
                .max_h(total_height)
                .w_full()
                .overflow_hidden()
                .child(
                    div()
                        .relative()
                        .size_full()
                        .min_h_0()
                        .child(list)
                        .vertical_scrollbar(&self.scroll),
                )
        });
        v_flex()
            .id("wsl-view")
            .test_support()
            .size_full()
            .min_h_0()
            .gap_3()
            .child(toolbar)
            .children(filter_bar)
            .when_some(error, |v, err| {
                v.child(danger_text(err, cx).id("wsl-error").test_support())
            })
            .children(warnings.into_iter().enumerate().map(|(ix, warning)| {
                danger_text(warning, cx)
                    .id(("wsl-sparse-warning", ix))
                    .test_support()
            }))
            .when_some(guide, |v, (id, title, body)| {
                let enable_btn = Button::new("wsl-enable")
                    .primary()
                    .label(tr!("wsl.enable"))
                    .on_click(on_open_dialog(
                        &self.coordinator,
                        DialogAction::Elevate(ElevatedAction::EnableWslFeatures),
                    ));
                v.child(
                    empty_state(id, IconName::Terminal, tr!(title), tr!(body), cx)
                        .when(id == "wsl-missing", |g| g.child(h_flex().child(enable_btn))),
                )
            })
            .when(total_count > 0 && self.items.is_empty(), |v| {
                v.child(
                    empty_state(
                        "wsl-filter-empty",
                        IconName::Search,
                        tr!("wsl.filter_empty"),
                        "",
                        cx,
                    )
                    .child(
                        h_flex().child(
                            Button::new("wsl-clear-filters")
                                .outline()
                                .small()
                                .label(tr!("wsl.clear_filters"))
                                .on_click(cx.listener(|this, _, w, cx| this.clear_filters(w, cx))),
                        ),
                    ),
                )
            })
            .children(list_panel)
    }
}

fn on_open_dialog(
    coordinator: &Entity<AppCoordinator>,
    action: DialogAction,
) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static {
    let coordinator = coordinator.clone();
    move |_, w, cx| open_dialog(coordinator.clone(), action.clone(), w, cx)
}

fn toolbar_button(id: &'static str, icon: IconName, label: String, disabled: bool) -> Button {
    Button::new(id)
        .small()
        .icon(icon)
        .label(label)
        .disabled(disabled)
}

fn row_action_button(
    id: String,
    icon: IconName,
    label: String,
    disabled: bool,
    lock: Option<String>,
) -> Button {
    Button::new(id)
        .small()
        .ghost()
        .icon(icon)
        .accessibility_label(label.clone())
        .disabled(disabled)
        .tooltip(lock.unwrap_or(label))
}

fn group_header(managed: bool, cx: &App) -> AnyElement {
    h_flex()
        .id(if managed {
            "wsl-managed"
        } else {
            "wsl-orphaned"
        })
        .test_support()
        .w_full()
        .h(cx.theme().font_size * 2.25)
        .px_4()
        .items_center()
        .bg(cx.theme().muted)
        .border_b_1()
        .border_color(cx.theme().border)
        .text_xs()
        .font_semibold()
        .text_color(cx.theme().muted_foreground)
        .child(tr!(if managed {
            "wsl.managed"
        } else {
            "wsl.orphaned"
        }))
        .into_any_element()
}

pub(super) fn distro_path_label(
    id: impl Into<ElementId>,
    base_path: Option<&Path>,
    cx: &App,
) -> impl IntoElement + ParentElement + Styled {
    let raw = base_path.map(|p| p.display().to_string());
    let path = raw.clone().unwrap_or_else(|| tr!("common.not_available"));
    div()
        .id(id)
        .test_support()
        .aria_label(path.clone())
        .flex_1()
        .min_w_0()
        .font_family(cx.theme().mono_font_family.clone())
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .truncate()
        .when_some(raw, |el, raw| {
            el.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, w, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(raw.clone()));
                    w.push_notification(Notification::success(tr!("common.copied")), cx);
                })
        })
        .child(path.clone())
        .tooltip(move |w, cx| {
            Tooltip::new(format!("{path} — {}", tr!("wsl.copy_path_tooltip"))).build(w, cx)
        })
}

pub(super) fn distro_menu_button(
    id: impl Into<ElementId>,
    coordinator: Entity<AppCoordinator>,
    state: DistroMenuState,
    on_command: impl Fn(DistroCommand, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    Button::new(id)
        .small()
        .ghost()
        .icon(IconName::Ellipsis)
        .accessibility_label(tr!("wsl.actions"))
        .disabled(state.disabled)
        .dropdown_menu(move |mut menu, _, _| {
            if !state.distro.is_managed && !state.distro.is_orphaned {
                let (coordinator, distro) = (coordinator.clone(), state.distro.clone());
                let disabled = !state.migration_available
                    || state.locked
                    || state.pending
                    || !state.runtime_ready;
                menu = menu.item(
                    PopupMenuItem::new(tr!("migration.action"))
                        .disabled(disabled)
                        .on_click(move |_, w, cx| {
                            super::migration_dialog::open_migration_dialog(
                                coordinator.clone(),
                                distro.clone(),
                                w,
                                cx,
                            )
                        }),
                );
            }
            for cmd in [
                DistroCommand::Restart,
                DistroCommand::SetDefault,
                DistroCommand::OpenInstallFolder,
                DistroCommand::OpenGuestFiles,
                DistroCommand::Export,
                DistroCommand::Clone,
                DistroCommand::Compact,
                DistroCommand::Unregister,
            ] {
                if !command_available(&state.distro, cmd) {
                    continue;
                }
                if cmd == DistroCommand::Unregister {
                    menu = menu.separator();
                }
                let on_command = on_command.clone();
                let disabled = state.locked
                    || state.pending
                    || !state.runtime_ready && cmd != DistroCommand::OpenInstallFolder;
                menu = menu.item(
                    PopupMenuItem::new(command_label(cmd))
                        .disabled(disabled)
                        .on_click(move |_, w, cx| on_command(cmd, w, cx)),
                );
            }
            menu
        })
}

pub(super) fn lock_hint(lock: ResourceLock, cx: &App) -> Option<String> {
    cx.global::<AppServices>()
        .locks()
        .check([lock])
        .err()
        .map(|err| wsldesktop_ui::error::render(&err))
}

pub(super) fn version_label(version: WslVersion) -> &'static str {
    match version {
        WslVersion::Wsl1 => "WSL 1",
        WslVersion::Wsl2 => "WSL 2",
    }
}

pub(super) fn disk_usage(distro: &WslDistro) -> (String, Option<f32>) {
    let fmt = |v: Option<u64>| v.map(bytes).unwrap_or_else(|| tr!("common.not_available"));
    let summary = format!(
        "{} / {}{}",
        fmt(distro.allocated_bytes),
        fmt(distro.capacity_bytes),
        if distro.is_sparse { " · Sparse" } else { "" }
    );
    let ratio = distro
        .allocated_bytes
        .zip(distro.capacity_bytes)
        .and_then(|(used, total)| ratio_u64(used, total));
    (summary, ratio)
}

pub(super) fn toggle_command(state: DistroState) -> (DistroCommand, IconName) {
    if state == DistroState::Running {
        (DistroCommand::Stop, IconName::Square)
    } else {
        (DistroCommand::Start, IconName::Play)
    }
}

pub(super) fn execute_distro_command(
    coordinator: &Entity<AppCoordinator>,
    distro: WslDistro,
    command: DistroCommand,
    window: &mut Window,
    cx: &mut App,
) -> Result<(), DomainError> {
    let needs_dialog = matches!(
        command,
        DistroCommand::Export
            | DistroCommand::Clone
            | DistroCommand::Compact
            | DistroCommand::Unregister
    ) || distro.state == DistroState::Running
        && matches!(command, DistroCommand::Stop | DistroCommand::Restart)
        || distro.state == DistroState::Stopped && command == DistroCommand::OpenGuestFiles;
    if needs_dialog {
        open_dialog(
            coordinator.clone(),
            DialogAction::Distro(Box::new(distro), command),
            window,
            cx,
        );
        Ok(())
    } else {
        coordinator.update(cx, |c, cx| {
            c.instant_wsl(distro, command, WslConfirmation::default(), cx)
        })
    }
}

pub(super) fn command_label(command: DistroCommand) -> String {
    tr!(match command {
        DistroCommand::Terminal => "wsl.terminal",
        DistroCommand::Start => "wsl.start",
        DistroCommand::Stop => "wsl.stop",
        DistroCommand::Restart => "wsl.restart",
        DistroCommand::SetDefault => "wsl.default",
        DistroCommand::OpenInstallFolder => "wsl.host_folder",
        DistroCommand::OpenGuestFiles => "wsl.guest_folder",
        DistroCommand::Export => "wsl.export",
        DistroCommand::Clone => "wsl.clone",
        DistroCommand::Compact => "wsl.compact",
        DistroCommand::Unregister => "wsl.unregister",
    })
}

pub(super) fn distro_status(state: DistroState, cx: &App) -> Div {
    let (tone, label) = match state {
        DistroState::Running => (StatusTone::Success, "wsl.running"),
        DistroState::Stopped => (StatusTone::Muted, "wsl.stopped"),
        DistroState::Installing | DistroState::Importing => (StatusTone::Primary, "wsl.installing"),
        DistroState::Uninstalling => (StatusTone::Primary, "wsl.uninstalling"),
        DistroState::Converting => (StatusTone::Primary, "wsl.converting"),
        DistroState::Exporting => (StatusTone::Primary, "wsl.exporting"),
        DistroState::Compacting => (StatusTone::Primary, "wsl.compacting"),
        DistroState::Unknown => (StatusTone::Warning, "common.not_available"),
    };
    status_indicator(tone, tr!(label), cx)
}
