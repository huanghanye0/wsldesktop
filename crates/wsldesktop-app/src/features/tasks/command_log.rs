use crate::{
    coordinator::AppStores, features::settings::LocaleChanged, navigation::Route,
    services::AppServices,
};
use gpui_kit::{
    component::{
        ActiveTheme, Disableable, ElementExt, Sizable, StyledExt,
        button::Button,
        checkbox::Checkbox,
        h_flex,
        input::{Input, InputEvent, InputState, Textarea, TextareaState},
        resizable::{ResizableState, resizable_panel, v_resizable},
        switch::Switch,
        table::{Column, DataTable, TableDelegate, TableEvent, TableSelection, TableState},
        v_flex,
    },
    prelude::*,
    *,
};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use wsldesktop_core::{
    diagnostic::{CommandId, DiagnosticContext},
    error::DomainError,
    log_ring::CommandLogRing,
};
use wsldesktop_ui::{
    command,
    primitives::{error_text, surface_panel},
    table::{ColumnSpec, ResponsiveColumns, sync_table_width},
    tr,
};

pub(crate) struct CommandLogView {
    stores: AppStores,
    commands: Arc<Mutex<CommandLogRing>>,
    entries: Vec<Arc<DiagnosticContext>>,
    table: Entity<TableState<CommandTable>>,
    search: Entity<InputState>,
    details: Entity<TextareaState>,
    panels: Entity<ResizableState>,
    selected: Option<CommandId>,
    missing: Option<CommandId>,
    failed_only: bool,
    is_open: bool,
    revision: u64,
    tick: Option<Task<()>>,
    copy_task: Option<Task<()>>,
    copy_error: Option<DomainError>,
    subscriptions: Vec<Subscription>,
}
impl CommandLogView {
    pub(crate) fn new(stores: AppStores, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let table = cx.new(|cx| {
            TableState::new(
                CommandTable {
                    rows: Vec::new(),
                    columns: ResponsiveColumns::default(),
                },
                window,
                cx,
            )
            .row_selectable(true)
            .cell_selectable(false)
            .col_selectable(false)
        });
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr!("diagnostics.search")));
        let details = cx.new(|cx| TextareaState::new(window, cx).soft_wrap(false));
        let panels = cx.new(|_| ResizableState::default());
        let subscriptions = vec![
            cx.subscribe_in(&table, window, |this, _, event: &TableEvent, window, cx| {
                if let TableEvent::SelectRow(row) = event {
                    if this.table.read(cx).selected_row() != Some(*row) {
                        return;
                    }
                    this.missing = None;
                    this.selected = this
                        .table
                        .read(cx)
                        .delegate()
                        .rows
                        .get(*row)
                        .map(|record| record.command_id());
                    this.refresh_detail(window, cx);
                }
            }),
            cx.subscribe_in(
                &search,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.refilter(window, cx);
                    }
                },
            ),
            cx.observe_in(stores.navigation(), window, |this, _, window, cx| {
                this.synchronize(window, cx)
            }),
            cx.observe(stores.settings(), |_, _, cx| cx.notify()),
            cx.observe_window_visibility(window, |this, _, window, cx| {
                this.synchronize(window, cx)
            }),
            cx.subscribe_in(
                stores.settings(),
                window,
                |this, _, _: &LocaleChanged, window, cx| {
                    this.search.update(cx, |state, cx| {
                        state.set_placeholder(tr!("diagnostics.search"), window, cx)
                    });
                    this.table.update(cx, |table, cx| table.refresh(cx));
                    this.refresh_detail(window, cx);
                },
            ),
        ];
        let commands = cx.global::<AppServices>().command_log().clone();
        let mut this = Self {
            stores,
            commands,
            entries: Vec::new(),
            table,
            search,
            details,
            panels,
            selected: None,
            missing: None,
            failed_only: false,
            is_open: false,
            revision: u64::MAX,
            tick: None,
            copy_task: None,
            copy_error: None,
            subscriptions,
        };
        let closed_window = window.window_handle().window_id();
        let weak = cx.entity().downgrade();
        this.subscriptions.push(cx.on_window_closed(move |cx, id| {
            if id == closed_window {
                let _ = weak.update(cx, |this, _| {
                    this.is_open = false;
                    this.tick = None;
                    this.copy_task = None;
                });
            }
        }));
        this
    }
    pub(crate) fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.is_open = open;
        self.synchronize(window, cx);
        cx.notify();
    }
    fn synchronize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let visible = self.is_open
            && window.visibility() == WindowVisibility::Visible
            && self.stores.navigation().read(cx).route() == Route::Tasks;
        if !visible {
            self.tick = None;
            return;
        }
        if self.tick.is_none() {
            self.refresh_records(window, cx);
            self.tick = Some(cx.spawn_in(window, async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(150))
                        .await;
                    if this
                        .update_in(cx, |this, window, cx| this.refresh_records(window, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }
    }
    fn refresh_records(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        {
            let commands = self
                .commands
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if commands.revision() == self.revision {
                return;
            }
            self.revision = commands.revision();
            self.entries = commands.entries().iter().cloned().map(Arc::new).collect();
        }
        self.refilter(window, cx);
    }
    fn refilter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let rows = self
            .entries
            .iter()
            .rev()
            .filter(|record| {
                (!self.failed_only || record.is_failed())
                    && (query.is_empty()
                        || record.command_id().value().to_string().contains(&query)
                        || command::title(record).to_lowercase().contains(&query)
                        || record.stdout().to_lowercase().contains(&query)
                        || record.stderr().to_lowercase().contains(&query))
            })
            .cloned()
            .collect::<Vec<_>>();
        let selected = if self.missing.is_some() {
            None
        } else {
            self.selected
                .and_then(|id| rows.iter().position(|row| row.command_id() == id))
                .or_else(|| (!rows.is_empty()).then_some(0))
        };
        self.selected = selected.map(|row| rows[row].command_id());
        self.table.update(cx, |table, cx| {
            table.delegate_mut().rows = rows;
            table.refresh(cx);
            table.set_selection(
                selected
                    .map(TableSelection::Row)
                    .unwrap_or(TableSelection::None),
                cx,
            );
        });
        self.refresh_detail(window, cx);
    }
    fn selected_record(&self, cx: &App) -> Option<Arc<DiagnosticContext>> {
        self.selected.and_then(|id| {
            self.table
                .read(cx)
                .delegate()
                .rows
                .iter()
                .find(|row| row.command_id() == id)
                .cloned()
        })
    }
    fn refresh_detail(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self
            .selected_record(cx)
            .map(|record| command::details(&record))
            .unwrap_or_else(|| tr!("diagnostics.select_command"));
        self.details.update(cx, |state, cx| {
            if state.value().as_ref() != text {
                state.set_value(text, window, cx);
            }
        });
        cx.notify();
    }
    pub(crate) fn reveal(&mut self, id: CommandId, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_records(window, cx);
        self.search
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.failed_only = false;
        self.missing = (!self.entries.iter().any(|entry| entry.command_id() == id)).then_some(id);
        self.selected = Some(id);
        self.refilter(window, cx);
    }
    fn copy_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.copy_task.is_some() {
            return;
        }
        let Some(record) = self.selected_record(cx) else {
            return;
        };
        self.copy_error = None;
        match super::copy_diagnostic_in(
            command::details(&record),
            window,
            cx,
            |this, error, _, _| {
                this.copy_task = None;
                this.copy_error = error;
            },
        ) {
            Ok(task) => self.copy_task = Some(task),
            Err(error) => self.copy_error = Some(error),
        }
        cx.notify();
    }
}

impl Render for CommandLogView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = self.stores.settings().clone();
        let recording_probes = settings.read(cx).is_background_probe_logging_enabled();
        let count = self.table.read(cx).delegate().rows.len();
        v_flex()
            .id("command-log-view")
            .test_support()
            .flex_1()
            .w_full()
            .min_h_0()
            .gap_3()
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(
                        div()
                            .id("command-log-search")
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.search).small()),
                    )
                    .child(
                        Checkbox::new("command-log-failed-only")
                            .checked(self.failed_only)
                            .label(tr!("diagnostics.failed_only"))
                            .on_click(cx.listener(|this, checked, window, cx| {
                                this.failed_only = *checked;
                                this.refilter(window, cx);
                            })),
                    )
                    .child(
                        Switch::new("command-log-background-probes")
                            .checked(recording_probes)
                            .label(tr!("diagnostics.background_probes"))
                            .on_click(move |value, _, cx| {
                                settings.update(cx, |settings, cx| {
                                    settings.set_include_background_probes(*value, cx)
                                })
                            }),
                    ),
            )
            .when_some(self.missing, |view, id| {
                view.child(
                    div()
                        .text_sm()
                        .child(tr!("diagnostics.command_missing", id = id.value())),
                )
            })
            .child(
                div().flex_1().min_h_0().w_full().child(
                    v_resizable("command-log-panels")
                        .with_state(&self.panels)
                        .child(
                            resizable_panel()
                                .size(window.rem_size() * 14.)
                                .size_range(window.rem_size() * 8. ..window.rem_size() * 40.)
                                .child(
                                    surface_panel("command-log-list", cx)
                                        .size_full()
                                        .min_h_0()
                                        .overflow_hidden()
                                        .on_prepaint(sync_table_width(
                                            self.table.clone(),
                                            px(2.),
                                            |delegate, width| delegate.columns.needs_update(width),
                                            |delegate, width| {
                                                delegate.columns.set_available_width(width)
                                            },
                                        ))
                                        .child(
                                            DataTable::new(&self.table)
                                                .small()
                                                .bordered(false)
                                                .accessibility_label(tr!("tasks.command_log")),
                                        ),
                                ),
                        )
                        .child(
                            resizable_panel()
                                .size(window.rem_size() * 12.)
                                .size_range(window.rem_size() * 8. ..window.rem_size() * 40.)
                                .child(
                                    surface_panel("command-log-details", cx)
                                        .size_full()
                                        .min_h_0()
                                        .p_3()
                                        .gap_2()
                                        .child(
                                            h_flex()
                                                .justify_between()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .font_medium()
                                                        .text_color(cx.theme().muted_foreground)
                                                        .child(tr!(
                                                            "diagnostics.count",
                                                            count = count
                                                        )),
                                                )
                                                .child(
                                                    Button::new("command-log-copy")
                                                        .small()
                                                        .outline()
                                                        .icon(gpui_kit::assets::IconName::Copy)
                                                        .label(tr!("diagnostics.copy_record"))
                                                        .loading(self.copy_task.is_some())
                                                        .disabled(
                                                            self.selected.is_none()
                                                                || self.copy_task.is_some(),
                                                        )
                                                        .on_click(cx.listener(
                                                            |this, _, window, cx| {
                                                                this.copy_selected(window, cx)
                                                            },
                                                        )),
                                                ),
                                        )
                                        .when_some(self.copy_error.as_ref(), |view, error| {
                                            view.child(error_text(error, cx))
                                        })
                                        .child(
                                            div().flex_1().min_h_0().w_full().child(
                                                Textarea::new(&self.details)
                                                    .readonly(true)
                                                    .aria_label(tr!("diagnostics.command"))
                                                    .font_family(
                                                        cx.theme().mono_font_family.clone(),
                                                    )
                                                    .size_full(),
                                            ),
                                        ),
                                ),
                        ),
                ),
            )
    }
}

const COMMAND_COLUMNS: [ColumnSpec; 4] = [
    ColumnSpec::new(5.5, 0.3),
    ColumnSpec::new(20., 3.),
    ColumnSpec::new(7.5, 0.5),
    ColumnSpec::new(7., 0.4),
];

struct CommandTable {
    rows: Vec<Arc<DiagnosticContext>>,
    columns: ResponsiveColumns,
}
impl TableDelegate for CommandTable {
    fn columns_count(&self, _: &App) -> usize {
        COMMAND_COLUMNS.len()
    }
    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }
    fn column(&self, col: usize, cx: &App) -> Column {
        let key = [
            "diagnostics.command_id",
            "diagnostics.command",
            "tasks.state",
            "diagnostics.duration",
        ][col];
        let font = cx.theme().font_size;
        Column::new(key, tr!(key))
            .width(self.columns.width_for(&COMMAND_COLUMNS, col, font))
            .min_width(COMMAND_COLUMNS[col].min_width(font))
            .resizable(true)
            .movable(false)
    }
    fn render_tr(
        &mut self,
        row: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> gpui_kit::Stateful<Div> {
        div().id(("command-table-row", self.rows[row].command_id().value()))
    }
    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        if col == 0 {
            return h_flex()
                .id(("command-row", self.rows[row].command_id().value()))
                .test_support()
                .size_full()
                .min_w_0()
                .items_center()
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .truncate()
                        .child(self.text(row, col)),
                )
                .into_any_element();
        }
        h_flex()
            .size_full()
            .min_w_0()
            .items_center()
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .truncate()
                    .child(self.text(row, col)),
            )
            .into_any_element()
    }
    fn cell_label(&self, row: usize, col: usize, _: &App) -> Option<SharedString> {
        Some(self.text(row, col).into())
    }
    fn render_empty(
        &mut self,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div().p_4().child(tr!("diagnostics.empty"))
    }
}
impl CommandTable {
    fn text(&self, row: usize, col: usize) -> String {
        let record = &self.rows[row];
        match col {
            0 => record.command_id().value().to_string(),
            1 => command::title(record),
            2 => command::status(record),
            _ => command::duration(record),
        }
    }
}
