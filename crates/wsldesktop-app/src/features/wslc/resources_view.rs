use super::{
    RunRequested, bordered_group, ellipsis_menu_btn, fill_col, inspect_id_key, is_session_ready,
    is_vhd_volume, json_str, observe_wslc_lifecycle, prop_str, search_bar_input, small_icon_btn,
};
use crate::{
    coordinator::{AppCoordinator, AppStores},
    io::run_in_domain,
    navigation::{Route, WslcPage},
    services::AppServices,
};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, SharedString, Subscription, Task,
    TestSupportExt, Window, WindowVisibility,
    assets::IconName,
    component::{
        ActiveTheme, Disableable, ElementExt, Sizable,
        button::{Button, ButtonVariants},
        h_flex,
        input::{InputEvent, InputState},
        menu::{DropdownMenu, PopupMenu, PopupMenuItem},
        table::{Column, DataTable, TableDelegate, TableEvent, TableSelection, TableState},
        tooltip::Tooltip,
        v_flex,
    },
    div,
    prelude::*,
    px,
};
use std::{collections::BTreeMap, rc::Rc};
use wsldesktop_core::{
    error::DomainError,
    ports::{WslcEnvironment, WslcResource, WslcSession},
    resource_lock::{ResourceLock, WslcResourceKind},
    task::{TaskKind, TaskTarget},
    wslc::{credentials::RegistryCredential, run::RunContainerOptions},
};
use wsldesktop_ui::{
    primitives::{
        StatusTone, danger_text, heading_sm, muted_sm, muted_xs, status_dot, surface_panel,
    },
    table::{ColumnSpec, ResponsiveColumns, sync_table_width},
    task, tr,
};

#[derive(Clone)]
pub(crate) enum ResourceDialogAction {
    Pull,
    PullQuery(String),
    Push(String),
    Save(String),
    Load,
    CreateVolume,
    CreateNetwork,
    Login,
    Inspect(WslcResource),
    Remove(WslcResource),
    Prune(WslcResourceKind),
}

#[derive(Clone)]
#[non_exhaustive]
pub(crate) struct ResourceRequested {
    pub session: Option<WslcSession>,
    pub action: ResourceDialogAction,
}

#[derive(Clone)]
enum RowTarget {
    Resource(WslcResource),
    Registry(RegistryCredential),
}

struct ResourceRow {
    id: String,
    cells: Vec<String>,
    target: RowTarget,
}

struct ResourceTable {
    kind: WslcResourceKind,
    rows: Rc<Vec<ResourceRow>>,
    columns: ResponsiveColumns,
}

impl TableDelegate for ResourceTable {
    fn columns_count(&self, _: &App) -> usize {
        column_keys(self.kind).len()
    }
    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }
    fn column(&self, ix: usize, cx: &App) -> Column {
        let key = column_keys(self.kind)[ix];
        let specs = column_specs(self.kind);
        let font = cx.theme().font_size;
        Column::new(key, tr!(key))
            .width(self.columns.width_for(specs, ix, font))
            .min_width(specs[ix].min_width(font))
            .movable(false)
    }
    fn cell_label(&self, row: usize, col: usize, _: &App) -> Option<SharedString> {
        self.rows
            .get(row)
            .and_then(|r| r.cells.get(col))
            .cloned()
            .map(Into::into)
    }
    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let record = &self.rows[row];
        let text = record.cells[col].clone();
        let tooltip = text.clone();
        h_flex()
            .id(format!("wslc-resource-cell-{}-{col}", record.id))
            .test_support()
            .size_full()
            .min_w_0()
            .items_center()
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .child(div().w_full().min_w_0().truncate().child(text))
    }
}

#[derive(Default)]
struct ResourceViewState {
    session: Option<WslcSession>,
    source: Vec<WslcResource>,
    registry_source: Vec<RegistryCredential>,
    selected: Option<String>,
    details: BTreeMap<String, Vec<String>>,
    generation: u64,
    refreshing: bool,
    metadata_loaded: bool,
    metadata_task: Option<Task<()>>,
    error: Option<DomainError>,
}

pub(crate) struct ResourcesView {
    coordinator: Entity<AppCoordinator>,
    stores: AppStores,
    search: Entity<InputState>,
    table: Entity<TableState<ResourceTable>>,
    kind: WslcResourceKind,
    rows: Rc<Vec<ResourceRow>>,
    state: ResourceViewState,
    subscriptions: Vec<Subscription>,
}
impl EventEmitter<ResourceRequested> for ResourcesView {}
impl EventEmitter<RunRequested> for ResourcesView {}

impl ResourcesView {
    pub(crate) fn new(
        coordinator: Entity<AppCoordinator>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let stores = coordinator.read(cx).stores().clone();
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr!("wslc_resource.search")));
        let rows = Rc::new(Vec::new());
        let table = cx.new(|cx| {
            TableState::new(
                ResourceTable {
                    kind: WslcResourceKind::Image,
                    rows: rows.clone(),
                    columns: ResponsiveColumns::default(),
                },
                window,
                cx,
            )
            .row_selectable(true)
            .col_selectable(false)
        });
        let mut subscriptions =
            observe_wslc_lifecycle(&stores, window, Self::synchronize, Self::on_close, cx);
        subscriptions.extend([
            cx.observe_in(stores.settings(), window, |this, _, window, cx| {
                this.search.update(cx, |s, cx| {
                    s.set_placeholder(tr!("wslc_resource.search"), window, cx)
                });
                this.rebuild_rows(cx);
            }),
            cx.observe(stores.tasks(), |_, _, cx| cx.notify()),
            cx.observe(&search, |this, _, cx| this.rebuild_rows(cx)),
            cx.subscribe(&search, |this, _, event, cx| {
                if matches!(event, InputEvent::PressEnter { .. })
                    && this.kind == WslcResourceKind::Image
                    && this.rows.is_empty()
                {
                    let query = this.search.read(cx).value().trim().to_owned();
                    let locked = this.session_locked(cx).is_some();
                    if !query.is_empty() && this.can_create(cx, locked) {
                        this.request(ResourceDialogAction::PullQuery(query), cx);
                    }
                }
            }),
            cx.subscribe(&table, |this, table, event, cx| {
                if let TableEvent::SelectRow(ix) = event
                    && table.read(cx).selection() == TableSelection::Row(*ix)
                {
                    this.state.selected = this.rows.get(*ix).map(|r| r.id.clone());
                    cx.notify();
                }
            }),
        ]);
        let mut this = Self {
            coordinator,
            stores,
            search,
            table,
            kind: WslcResourceKind::Image,
            rows,
            state: ResourceViewState::default(),
            subscriptions,
        };
        this.synchronize(window, cx);
        this
    }

    fn on_close(&mut self, _: &mut Context<Self>) {
        self.state.metadata_task = None;
        self.state.generation += 1;
    }

    fn synchronize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let navigation = self.stores.navigation().read(cx).snapshot().clone();
        if navigation.route != Route::Wslc
            || navigation.wslc_page == WslcPage::Containers
            || !window.is_window_active()
            || window.visibility() != WindowVisibility::Visible
        {
            if self.state.metadata_task.take().is_some() {
                self.state.generation += 1;
            }
            return;
        }
        let kind = page_kind(navigation.wslc_page);
        let (refreshing, next_session, next_source, next_registries) = {
            let store = self.stores.wslc().read(cx);
            let session = store
                .snapshot()
                .sessions
                .iter()
                .find(|s| is_session_ready(s) && Some(&s.id) == navigation.session.as_ref());
            let resources = session
                .and_then(|s| store.resources(&s.id))
                .unwrap_or_default()
                .iter()
                .filter(|r| r.kind == kind);
            let source = (!self.state.source.iter().eq(resources.clone()))
                .then(|| resources.cloned().collect());
            let registries = (self.state.registry_source.as_slice() != store.registries())
                .then(|| store.registries().to_vec());
            let refreshing = session.is_some_and(|s| store.is_refreshing_resources(&s.id));
            (refreshing, session.cloned(), source, registries)
        };
        let changed = self.kind != kind
            || self.state.session != next_session
            || next_source.is_some()
            || next_registries.is_some()
            || (self.state.refreshing && !refreshing);
        self.state.refreshing = refreshing;
        if changed {
            self.state.generation += 1;
            self.state.metadata_task = None;
            self.state.metadata_loaded = false;
            self.state.details.clear();
            self.state.error = None;
            if self.kind != kind || self.state.session != next_session {
                self.state.selected = None;
            }
            self.kind = kind;
            self.state.session = next_session;
            if let Some(source) = next_source {
                self.state.source = source;
            }
            if let Some(registries) = next_registries {
                self.state.registry_source = registries;
            }
            self.rebuild_rows(cx);
        }
        if !refreshing
            && !self.state.metadata_loaded
            && self.state.metadata_task.is_none()
            && self.state.session.is_some()
            && matches!(
                kind,
                WslcResourceKind::Image | WslcResourceKind::Volume | WslcResourceKind::Network
            )
        {
            self.load_metadata(window, cx);
        }
        cx.notify();
    }

    fn rebuild_rows(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().to_lowercase();
        let hit = |s: &str| query.is_empty() || crate::contains_ignore_case(s, &query);
        let filtered: Vec<_> = if self.kind == WslcResourceKind::Registry {
            self.state
                .registry_source
                .iter()
                .filter(|e| hit(e.server()) || hit(e.display_name()) || hit(e.username()))
                .map(|e| ResourceRow {
                    id: e.server().into(),
                    cells: vec![e.display_name().into(), e.username().into()],
                    target: RowTarget::Registry(e.clone()),
                })
                .collect()
        } else {
            self.state
                .source
                .iter()
                .filter_map(|r| {
                    let selection_id = super::resource_selection_id(r);
                    let mut cells = resource_cells(r);
                    if let Some(details) = self.state.details.get(&r.id) {
                        for (ix, value) in details.iter().enumerate() {
                            cells[ix + 2] = if self.kind == WslcResourceKind::Network
                                && ix == 1
                                && value.is_empty()
                            {
                                tr!("wslc_resource.no_containers")
                            } else {
                                value.clone()
                            };
                        }
                    }
                    (hit(selection_id) || hit(&r.id) || cells.iter().any(|c| hit(c))).then(|| {
                        ResourceRow {
                            id: selection_id.to_owned(),
                            cells,
                            target: RowTarget::Resource(r.clone()),
                        }
                    })
                })
                .collect()
        };
        self.rows = Rc::new(filtered);
        let selected = self
            .state
            .selected
            .as_ref()
            .and_then(|id| self.rows.iter().position(|r| &r.id == id));
        if selected.is_none() {
            self.state.selected = None;
        }
        self.table.update(cx, |table, cx| {
            table.delegate_mut().rows = self.rows.clone();
            table.delegate_mut().kind = self.kind;
            table.refresh(cx);
            if let Some(ix) = selected {
                table.set_selected_row(ix, cx);
            } else {
                table.clear_selection(cx);
            }
            cx.notify();
        });
        cx.notify();
    }

    fn load_metadata(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.state.session else {
            return;
        };
        let ids: Vec<_> = self
            .state
            .source
            .iter()
            .filter(|r| self.kind != WslcResourceKind::Volume || is_vhd_volume(r))
            .map(|r| r.id.clone())
            .collect();
        if ids.is_empty() {
            self.state.metadata_loaded = true;
            return;
        }
        let session = session.id.clone();
        let (kind, generation) = (self.kind, self.state.generation);
        let gateway = cx.global::<AppServices>().wslc().clone();
        self.state.metadata_task = Some(run_in_domain(
            window,
            cx,
            move || {
                let id_key = inspect_id_key(kind);
                gateway
                    .inspect_resources(&session, kind, &ids)
                    .map(|records| {
                        records
                            .into_iter()
                            .filter_map(|record| {
                                let id = super::map_str(&record, id_key)?.to_owned();
                                let r = WslcResource::new(&session, kind, &id, &id)
                                    .with_properties(record);
                                Some((id, metadata_cells(&r)))
                            })
                            .collect::<BTreeMap<_, _>>()
                    })
            },
            move |this, result, _, cx| {
                if this.state.generation != generation {
                    return;
                }
                this.state.metadata_task = None;
                this.state.metadata_loaded = true;
                match result {
                    Ok(details) => this.state.details = details,
                    Err(error) => this.state.error = Some(error),
                }
                this.rebuild_rows(cx);
            },
        ));
    }

    fn selected_row(&self) -> Option<&ResourceRow> {
        self.rows
            .iter()
            .find(|r| Some(&r.id) == self.state.selected.as_ref())
    }

    pub(crate) fn reveal(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.synchronize(window, cx);
        self.search.update(cx, |s, cx| s.set_value("", window, cx));
        self.state.selected = None;
        self.rebuild_rows(cx);
        if let Some(ix) = self.rows.iter().position(|r| r.id == id) {
            self.state.selected = Some(self.rows[ix].id.clone());
            self.table
                .update(cx, |t, cx| t.set_selection(TableSelection::Row(ix), cx));
        }
        cx.notify();
    }

    fn request(&self, action: ResourceDialogAction, cx: &mut Context<Self>) {
        cx.emit(ResourceRequested {
            session: self.state.session.clone(),
            action,
        });
    }

    fn run(&self, cx: &mut Context<Self>) {
        if let (Some(session), Some(RowTarget::Resource(resource))) =
            (&self.state.session, self.selected_row().map(|r| &r.target))
        {
            cx.emit(RunRequested {
                session: session.clone(),
                options: RunContainerOptions::new(image_reference(resource)),
            });
        }
    }

    fn menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let target = self.selected_row().map(|r| r.target.clone());
        let session = self.state.session.clone();
        let kind = self.kind;
        let weak = cx.entity().downgrade();
        let has_actions =
            target.is_some() || matches!(kind, WslcResourceKind::Image | WslcResourceKind::Volume);
        ellipsis_menu_btn(
            "wslc-resource-actions",
            "wslc_resource.actions",
            !has_actions,
        )
        .dropdown_menu(move |menu, _, cx| {
            if let Some(RowTarget::Registry(entry)) = &target {
                build_registry_menu(menu, entry.server().to_owned(), weak.clone(), cx)
            } else {
                build_resource_menu(
                    menu,
                    target.as_ref(),
                    session.as_ref(),
                    kind,
                    weak.clone(),
                    cx,
                )
            }
        })
        .into_any_element()
    }

    fn session_locked(&self, cx: &App) -> Option<String> {
        self.state.session.as_ref().and_then(|s| {
            cx.global::<AppServices>()
                .locks()
                .check([ResourceLock::WslcSessionShared(s.id.clone())])
                .err()
                .map(|e| wsldesktop_ui::error::render(&e))
        })
    }

    fn can_create(&self, cx: &App, locked: bool) -> bool {
        if locked {
            return false;
        }
        if self.kind == WslcResourceKind::Registry {
            matches!(
                self.stores.wslc().read(cx).snapshot().environment,
                WslcEnvironment::Ready | WslcEnvironment::Standby
            )
        } else {
            self.state.session.is_some()
        }
    }

    fn render_empty(&self, can_create: bool, cx: &mut Context<Self>) -> AnyElement {
        let (title_key, help_key) = match self.kind {
            WslcResourceKind::Volume => (
                "wslc_resource.empty_volumes",
                "wslc_resource.empty_volumes_help",
            ),
            WslcResourceKind::Network => (
                "wslc_resource.empty_networks",
                "wslc_resource.empty_networks_help",
            ),
            WslcResourceKind::Registry => (
                "wslc_resource.empty_registries",
                "wslc_resource.empty_registries_help",
            ),
            _ => (
                "wslc_resource.empty_images",
                "wslc_resource.empty_images_help",
            ),
        };
        let title = tr!(title_key);
        let query = self.search.read(cx).value().trim().to_owned();
        let show_pull = self.kind == WslcResourceKind::Image && !query.is_empty() && can_create;
        bordered_group(v_flex(), cx)
            .id("wslc-resource-empty")
            .test_support()
            .aria_label(title.clone())
            .gap_1p5()
            .px_3()
            .py_2()
            .child(heading_sm(title, cx))
            .child(muted_xs(tr!(help_key), cx))
            .when(show_pull, |panel| {
                let q = query.clone();
                panel.child(
                    h_flex().pt_1().child(
                        Button::new("wslc-resource-search-pull")
                            .outline()
                            .small()
                            .icon(IconName::Search)
                            .label(tr!("wslc_resource.search_and_pull", query = query))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.request(ResourceDialogAction::PullQuery(q.clone()), cx)
                            })),
                    ),
                )
            })
            .into_any_element()
    }

    fn render_transfers(&self, transfers: Vec<String>, cx: &mut Context<Self>) -> AnyElement {
        bordered_group(h_flex(), cx)
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .child(status_dot(StatusTone::Primary, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_xs()
                    .truncate()
                    .child(transfers.join(" · ")),
            )
            .child(
                Button::new("wslc-resource-transfers")
                    .ghost()
                    .small()
                    .label(tr!("wslc_resource.transfers"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.stores
                            .navigation()
                            .update(cx, |s, cx| s.set_route(Route::Tasks, cx))
                    })),
            )
            .into_any_element()
    }
}

impl Render for ResourcesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _ = &self.subscriptions;
        let ready = self.state.session.is_some();
        let locked = self.session_locked(cx);
        let (primary_label, primary_action) = match self.kind {
            WslcResourceKind::Image => ("wslc_resource.pull_entry", ResourceDialogAction::Pull),
            WslcResourceKind::Volume => (
                "wslc_resource.create_volume_entry",
                ResourceDialogAction::CreateVolume,
            ),
            WslcResourceKind::Network => (
                "wslc_resource.create_network_entry",
                ResourceDialogAction::CreateNetwork,
            ),
            _ => ("wslc_resource.login_entry", ResourceDialogAction::Login),
        };
        let can_create = self.can_create(cx, locked.is_some());
        let error = self
            .state
            .error
            .as_ref()
            .or_else(|| {
                if self.kind == WslcResourceKind::Registry {
                    self.stores.wslc().read(cx).registry_error()
                } else {
                    None
                }
            })
            .map(wsldesktop_ui::error::render);
        let session_id = self.state.session.as_ref().map(|s| &s.id);
        let transfers: Vec<_> = self
            .stores
            .tasks()
            .read(cx)
            .records()
            .iter()
            .filter(|r| {
                task::is_active(r.state)
                    && matches!(
                        r.kind,
                        TaskKind::WslcPull
                            | TaskKind::WslcPush
                            | TaskKind::WslcSave
                            | TaskKind::WslcLoad
                    )
                    && matches!(&r.target, TaskTarget::WslcSession(s) if Some(s) == session_id)
            })
            .map(|r| format!("{} · {}", task::kind(r.kind), task::progress(&r.progress)))
            .collect();
        let create_icon = if self.kind == WslcResourceKind::Image {
            IconName::Download
        } else {
            IconName::Plus
        };
        fill_col("wslc-resources-view")
            .gap_3()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .child(search_bar_input("wslc-resource-search", &self.search))
                    .child(
                        toolbar_btn(
                            "wslc-resource-create",
                            create_icon,
                            primary_label,
                            !can_create,
                            locked.clone(),
                        )
                        .primary()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.request(primary_action.clone(), cx)
                        })),
                    )
                    .when(self.kind == WslcResourceKind::Image, |v| {
                        v.child(
                            toolbar_btn(
                                "wslc-resource-load",
                                IconName::Upload,
                                "wslc_resource.load_entry",
                                !ready || locked.is_some(),
                                locked.clone(),
                            )
                            .outline()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.request(ResourceDialogAction::Load, cx)
                            })),
                        )
                        .child(
                            toolbar_btn(
                                "wslc-resource-run",
                                IconName::Play,
                                "wslc.run_entry",
                                self.state.selected.is_none() || locked.is_some(),
                                locked.clone(),
                            )
                            .outline()
                            .on_click(cx.listener(|this, _, _, cx| this.run(cx))),
                        )
                    })
                    .child(self.menu(cx)),
            )
            .when(self.kind == WslcResourceKind::Registry && !ready, |v| {
                v.child(muted_sm(tr!("wslc_resource.registry_standby"), cx))
            })
            .when_some(error, |v, e| v.child(danger_text(e, cx)))
            .child(
                surface_panel("wslc-resource-table", cx)
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .on_prepaint(sync_table_width(
                        self.table.clone(),
                        px(2.),
                        |delegate, width| delegate.columns.needs_update(width),
                        |delegate, width| delegate.columns.set_available_width(width),
                    ))
                    .child(
                        DataTable::new(&self.table)
                            .small()
                            .bordered(false)
                            .accessibility_label(tr!("wslc_resource.table")),
                    ),
            )
            .when(self.rows.is_empty(), |v| {
                v.child(self.render_empty(can_create, cx))
            })
            .when(self.state.metadata_task.is_some(), |v| {
                v.child(muted_sm(tr!("wslc_resource.loading_details"), cx))
            })
            .when(!transfers.is_empty(), |v| {
                v.child(self.render_transfers(transfers, cx))
            })
    }
}

fn toolbar_btn(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    disabled: bool,
    locked: Option<String>,
) -> Button {
    small_icon_btn(id, icon, label)
        .disabled(disabled)
        .when_some(locked, |b, reason| b.tooltip(reason))
}

fn build_registry_menu(
    mut menu: PopupMenu,
    server: String,
    weak: gpui_kit::WeakEntity<ResourcesView>,
    cx: &App,
) -> PopupMenu {
    let locked = cx
        .global::<AppServices>()
        .locks()
        .check([super::resource_commands::registry_lock(&server)])
        .err();
    if let Some(error) = &locked {
        menu = menu.label(wsldesktop_ui::error::render(error));
    }
    menu.item(
        PopupMenuItem::new(tr!("wslc_resource.logout"))
            .disabled(locked.is_some())
            .on_click(move |_, _, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.state.error = this
                        .coordinator
                        .update(cx, |c, cx| c.wslc_registry_logout(server.clone(), cx))
                        .err();
                    cx.notify();
                });
            }),
    )
}

fn build_resource_menu(
    mut menu: PopupMenu,
    target: Option<&RowTarget>,
    session: Option<&WslcSession>,
    kind: WslcResourceKind,
    weak: gpui_kit::WeakEntity<ResourcesView>,
    cx: &App,
) -> PopupMenu {
    let locked = session.and_then(|s| {
        let mut locks = vec![ResourceLock::WslcSessionShared(s.id.clone())];
        if let Some(RowTarget::Resource(r)) = target {
            locks.push(ResourceLock::WslcResourceExclusive(
                s.id.clone(),
                kind,
                r.id.clone(),
            ));
        }
        cx.global::<AppServices>().locks().check(locks).err()
    });
    if let Some(error) = &locked {
        menu = menu.label(wsldesktop_ui::error::render(error));
    }
    let mut actions = Vec::new();
    if let Some(RowTarget::Resource(r)) = target {
        actions.push((
            "wslc_resource.inspect_entry",
            ResourceDialogAction::Inspect(r.clone()),
            false,
        ));
        if kind == WslcResourceKind::Image {
            let reference = image_reference(r);
            actions.push((
                "wslc_resource.push_entry",
                ResourceDialogAction::Push(reference.into()),
                reference == r.id,
            ));
            actions.push((
                "wslc_resource.save_entry",
                ResourceDialogAction::Save(reference.into()),
                false,
            ));
        }
        let builtin = kind == WslcResourceKind::Network
            && matches!(r.name.as_str(), "bridge" | "host" | "none");
        let mut removal = r.clone();
        if kind == WslcResourceKind::Image {
            removal.name = image_reference(r).to_owned();
        }
        actions.push((
            "wslc_resource.delete_entry",
            ResourceDialogAction::Remove(removal),
            builtin,
        ));
    }
    if matches!(kind, WslcResourceKind::Image | WslcResourceKind::Volume) {
        actions.push((
            "wslc_resource.prune_entry",
            ResourceDialogAction::Prune(kind),
            false,
        ));
    }
    for (label, action, unavailable) in actions {
        if matches!(action, ResourceDialogAction::Remove(_)) {
            menu = menu.separator();
        }
        let weak = weak.clone();
        let disabled = unavailable || session.is_none() || locked.is_some();
        menu = menu.item(PopupMenuItem::new(tr!(label)).disabled(disabled).on_click(
            move |_, _, cx| {
                let _ = weak.update(cx, |this, cx| this.request(action.clone(), cx));
            },
        ));
    }
    menu
}

fn page_kind(page: WslcPage) -> WslcResourceKind {
    match page {
        WslcPage::Volumes => WslcResourceKind::Volume,
        WslcPage::Networks => WslcResourceKind::Network,
        WslcPage::Registries => WslcResourceKind::Registry,
        _ => WslcResourceKind::Image,
    }
}

const IMAGE_COLUMNS: [ColumnSpec; 4] = [
    ColumnSpec::new(13.5, 2.2),
    ColumnSpec::new(7.5, 1.0),
    ColumnSpec::new(7.0, 0.7),
    ColumnSpec::new(11.5, 1.4),
];
const VOLUME_COLUMNS: [ColumnSpec; 4] = [
    ColumnSpec::new(11.0, 1.5),
    ColumnSpec::new(7.5, 0.8),
    ColumnSpec::new(7.5, 0.8),
    ColumnSpec::new(14.0, 2.4),
];
const NETWORK_COLUMNS: [ColumnSpec; 4] = [
    ColumnSpec::new(11.0, 1.6),
    ColumnSpec::new(7.5, 0.9),
    ColumnSpec::new(10.5, 1.3),
    ColumnSpec::new(11.0, 1.6),
];
const REGISTRY_COLUMNS: [ColumnSpec; 2] = [ColumnSpec::new(18., 2.0), ColumnSpec::new(12., 1.2)];

fn column_specs(kind: WslcResourceKind) -> &'static [ColumnSpec] {
    match kind {
        WslcResourceKind::Image => &IMAGE_COLUMNS,
        WslcResourceKind::Volume => &VOLUME_COLUMNS,
        WslcResourceKind::Network => &NETWORK_COLUMNS,
        _ => &REGISTRY_COLUMNS,
    }
}

fn column_keys(kind: WslcResourceKind) -> &'static [&'static str] {
    match kind {
        WslcResourceKind::Image => &[
            "wslc_resource.image",
            "wslc_resource.tag",
            "wslc_resource.size",
            "wslc_resource.usage",
        ],
        WslcResourceKind::Volume => &[
            "wslc_resource.name",
            "wslc_resource.storage",
            "wslc_resource.capacity",
            "wslc_resource.path",
        ],
        WslcResourceKind::Network => &[
            "wslc_resource.name",
            "wslc_resource.driver",
            "wslc_resource.subnet",
            "wslc_resource.containers",
        ],
        _ => &["wslc_resource.registry", "wslc_resource.username"],
    }
}

fn resource_cells(resource: &WslcResource) -> Vec<String> {
    let prop = |key: &str| prop_str(resource, key).unwrap_or("—").to_owned();
    match resource.kind {
        WslcResourceKind::Image => vec![
            resource.name.clone(),
            prop("Tag"),
            "—".into(),
            match prop("Containers").parse::<u64>().ok() {
                Some(0) => tr!("wslc_resource.unused"),
                Some(count) => tr!("wslc_resource.used_by", count = count),
                None => tr!("wslc_resource.unknown_usage"),
            },
        ],
        WslcResourceKind::Volume => vec![
            resource.name.clone(),
            tr!(if is_vhd_volume(resource) {
                "wslc_resource.vhd"
            } else {
                "wslc_resource.guest"
            }),
            "—".into(),
            prop("Mountpoint"),
        ],
        WslcResourceKind::Network => vec![
            resource.name.clone(),
            prop("Driver"),
            "—".into(),
            "—".into(),
        ],
        _ => vec![],
    }
}

fn metadata_cells(resource: &WslcResource) -> Vec<String> {
    let props = resource.properties();
    match resource.kind {
        WslcResourceKind::Image => vec![
            props
                .get("Size")
                .and_then(|v| v.as_u64())
                .map(task::bytes)
                .unwrap_or_else(|| "—".into()),
        ],
        WslcResourceKind::Volume => {
            let status = props.get("Status");
            let capacity = status
                .and_then(|s| json_str(s, "SizeBytes"))
                .and_then(|v| v.parse().ok())
                .map(task::bytes)
                .unwrap_or_else(|| "—".into());
            let path = status
                .and_then(|s| json_str(s, "HostPath"))
                .unwrap_or("—")
                .to_owned();
            vec![capacity, path]
        }
        _ => {
            let subnets = props
                .get("IPAM")
                .and_then(|v| v.get("Config"))
                .and_then(|v| v.as_array())
                .map(|configs| {
                    configs
                        .iter()
                        .filter_map(|c| json_str(c, "Subnet"))
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| "—".into());
            let containers = props
                .get("Containers")
                .and_then(|v| v.as_object())
                .map(|map| {
                    map.iter()
                        .map(|(id, v)| json_str(v, "Name").unwrap_or(id))
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default();
            vec![subnets, containers]
        }
    }
}

fn image_reference(resource: &WslcResource) -> &str {
    if prop_str(resource, "Tag") == Some("<none>")
        || prop_str(resource, "Repository") == Some("<none>")
    {
        &resource.id
    } else {
        &resource.name
    }
}
