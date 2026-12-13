use super::{CommandLogView, TaskCenterStore};
use crate::{coordinator::AppStores, features::settings::LocaleChanged};
use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::{
    ActiveTheme, Disableable, ElementExt, Sizable, StyledExt, WindowExt,
    button::{Button, ButtonVariants},
    h_flex,
    input::{Textarea, TextareaState},
    notification::Notification,
    progress::Progress,
    scroll::ScrollableElement,
    tab::{Tab, TabBar},
    table::{Column, DataTable, TableDelegate, TableState},
    v_flex,
};
use gpui_kit::{
    App, AppContext, ClipboardItem, Context, Entity, IntoElement, ParentElement, Render,
    SharedString, Styled, Window, div, prelude::*, px, uniform_list,
};
use std::collections::{BTreeMap, BTreeSet};
use wsldesktop_core::task::{CancellationKind, TaskId, TaskKind, TaskRecord, TaskState};
use wsldesktop_ui::{
    primitives::{StatusTone, metadata_chip, status_dot, tactile_panel_shadows},
    table::{ColumnSpec, ResponsiveColumns, sync_table_width},
    task, tr,
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum HistoryFilter {
    #[default]
    All,
    Failed,
    Succeeded,
}

pub struct TasksView {
    selected_task: Option<TaskId>,
    history_filter: HistoryFilter,
    command_log: Option<Entity<CommandLogView>>,
    command_log_open: bool,
    stores: AppStores,
    history: Entity<TableState<TaskHistoryTable>>,
    disclosure: Entity<BatchDisclosure>,
    active_rows: Vec<TaskRow>,
    queue_scroll: gpui_kit::UniformListScrollHandle,
    subscriptions: Vec<gpui_kit::Subscription>,
}

impl TasksView {
    pub fn new(stores: AppStores, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let disclosure = cx.new(|_| BatchDisclosure::default());
        let history = cx.new(|cx| {
            TableState::new(
                TaskHistoryTable {
                    store: stores.tasks().clone(),
                    disclosure: disclosure.clone(),
                    rows: Vec::new(),
                    columns: ResponsiveColumns::default(),
                },
                window,
                cx,
            )
        });
        let subscriptions = vec![
            cx.observe(stores.tasks(), |this, _, cx| {
                this.sync_rows(cx);
            }),
            cx.observe(&disclosure, |this, _, cx| this.sync_rows(cx)),
            cx.subscribe(stores.settings(), |this, _, _: &LocaleChanged, cx| {
                this.history.update(cx, |table, cx| table.refresh(cx));
                cx.notify();
            }),
        ];
        let mut view = Self {
            selected_task: None,
            history_filter: HistoryFilter::All,
            command_log: None,
            command_log_open: false,
            stores,
            history,
            disclosure,
            active_rows: Vec::new(),
            queue_scroll: gpui_kit::UniformListScrollHandle::new(),
            subscriptions,
        };
        view.sync_rows(cx);
        view
    }

    fn set_history_filter(&mut self, filter: HistoryFilter, cx: &mut Context<Self>) {
        if self.history_filter != filter {
            self.history_filter = filter;
            self.sync_rows(cx);
        }
    }

    fn sync_rows(&mut self, cx: &mut Context<Self>) {
        let records = self.stores.tasks().read(cx).records();
        let batches: BTreeSet<_> = records
            .iter()
            .filter(|record| record.kind == TaskKind::WorkloadAutoStart)
            .map(|record| record.id)
            .collect();
        self.disclosure.update(cx, |state, cx| {
            state.expanded.retain(|id| batches.contains(id));
            state.focus.retain(|id, _| batches.contains(id));
            for id in batches {
                state
                    .focus
                    .entry(id)
                    .or_insert_with(|| cx.focus_handle().tab_stop(true));
            }
        });
        let records = self.stores.tasks().read(cx).records();
        let expanded = &self.disclosure.read(cx).expanded;
        self.active_rows = task_rows(records, expanded, true);
        let filter = self.history_filter;
        let states: std::collections::HashMap<_, _> = records
            .iter()
            .map(|record| (record.id, record.state))
            .collect();
        let rows: Vec<_> = task_rows(records, expanded, false)
            .into_iter()
            .filter(|row| {
                let Some(&state) = states.get(&row.id) else {
                    return false;
                };
                match filter {
                    HistoryFilter::All => true,
                    HistoryFilter::Failed => matches!(
                        state,
                        TaskState::Failed | TaskState::Interrupted | TaskState::RecoveryRequired
                    ),
                    HistoryFilter::Succeeded => state == TaskState::Succeeded,
                }
            })
            .collect();
        self.history.update(cx, |table, cx| {
            table.delegate_mut().rows = rows;
            table.refresh(cx);
        });
        cx.notify();
    }

    fn set_command_log_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.command_log_open = open;
        if open && self.command_log.is_none() {
            self.command_log =
                Some(cx.new(|cx| CommandLogView::new(self.stores.clone(), window, cx)));
        }
        if let Some(log) = &self.command_log {
            log.update(cx, |log, cx| log.set_open(open, window, cx));
        }
        cx.notify();
    }
    pub(crate) fn reveal_command(
        &mut self,
        id: wsldesktop_core::diagnostic::CommandId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_command_log_open(true, window, cx);
        if let Some(log) = &self.command_log {
            log.update(cx, |log, cx| log.reveal(id, window, cx));
        }
    }
    pub(crate) fn reveal_task(&mut self, id: TaskId, window: &mut Window, cx: &mut Context<Self>) {
        self.set_command_log_open(false, window, cx);
        self.selected_task = Some(id);
        if self.history_filter != HistoryFilter::All {
            self.history_filter = HistoryFilter::All;
            self.sync_rows(cx);
        }
        let parent = self
            .stores
            .tasks()
            .read(cx)
            .records()
            .iter()
            .find(|record| record.id == id)
            .and_then(|record| record.parent_id);
        if let Some(parent) = parent {
            self.disclosure.update(cx, |disclosure, cx| {
                disclosure.expanded.insert(parent);
                cx.notify();
            });
            self.sync_rows(cx);
        }
        if let Some(row) = self
            .history
            .read(cx)
            .delegate()
            .rows
            .iter()
            .position(|row| row.id == id)
        {
            self.history.update(cx, |history, cx| {
                history.set_selection(gpui_kit::component::table::TableSelection::Row(row), cx)
            });
        }
        if let Some(row) = self.active_rows.iter().position(|row| row.id == id) {
            self.queue_scroll
                .scroll_to_item(row, gpui_kit::ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    fn render_active(
        &self,
        record: &TaskRecord,
        child: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let id = record.id;
        let active = task::is_active(record.state);
        let cancellable = active && record.cancellation == CancellationKind::Cancellable;
        let expanded = self.disclosure.read(cx).expanded.contains(&id);
        let tone = match record.state {
            TaskState::Running | TaskState::Queued => StatusTone::Primary,
            TaskState::Succeeded => StatusTone::Success,
            TaskState::Failed => StatusTone::Danger,
            TaskState::Interrupted | TaskState::Cancelled | TaskState::RecoveryRequired => {
                StatusTone::Warning
            }
        };
        v_flex()
            .id(("task", id.value()))
            .test_support()
            .w_full()
            .h(gpui_kit::rems(5.))
            .flex_shrink_0()
            .px_4()
            .when(child, |view| view.pl_8())
            .gap_2()
            .py_2p5()
            .border_b_1()
            .border_color(cx.theme().border)
            .when(self.selected_task == Some(id), |row| {
                row.bg(cx.theme().list_active)
            })
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .when(record.kind == TaskKind::WorkloadAutoStart, |row| {
                        row.child(
                            batch_disclosure_button(
                                id,
                                expanded,
                                &self.disclosure.read(cx).focus[&id],
                            )
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.disclosure
                                        .update(cx, |state, cx| state.toggle(id, window, cx));
                                },
                            )),
                        )
                    })
                    .child(status_dot(tone, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .font_medium()
                            .truncate()
                            .child(format!(
                                "{} — {}",
                                task::kind(record.kind),
                                task::target(&record.target)
                            )),
                    )
                    .child(metadata_chip(task::state(record.state), cx))
                    .child(
                        Button::new(("cancel-task", id.value()))
                            .small()
                            .outline()
                            .label(tr!("common.cancel"))
                            .disabled(!cancellable)
                            .when(active && !cancellable, |button| {
                                button.tooltip(tr!("tasks.no_cancel"))
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.stores
                                    .tasks()
                                    .update(cx, |store, cx| store.request_cancel(id, cx))
                            })),
                    )
                    .child(
                        Button::new(("task-log", id.value()))
                            .small()
                            .ghost()
                            .label(tr!("tasks.log"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                open_log(this.stores.tasks().clone(), id, window, cx)
                            })),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_3()
                    .child(
                        Progress::new(("task-progress", id.value()))
                            .value(if active {
                                task::progress_value(&record.progress).unwrap_or(0.)
                            } else if record.state == TaskState::Succeeded {
                                100.
                            } else {
                                0.
                            })
                            .loading(active && task::progress_value(&record.progress).is_none())
                            .flex_1(),
                    )
                    .child(
                        div()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .flex_shrink_0()
                            .child(if active || record.outcome.is_some() {
                                task::summary(record)
                            } else {
                                task::state(record.state)
                            }),
                    ),
            )
    }
}

impl TasksView {
    fn render_background(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let _ = &self.subscriptions;
        let store = self.stores.tasks().read(cx);
        let count = self.active_rows.len();
        let error = store
            .action_error()
            .or(store.persistence_error())
            .map(wsldesktop_ui::error::render);
        let history_empty = self.history.read(cx).delegate().rows.is_empty();
        v_flex()
            .id("tasks-background")
            .test_support()
            .w_full()
            .flex_1()
            .min_h_0()
            .gap_4()
            .when_some(error, |view, error| {
                view.child(div().text_color(cx.theme().danger).child(error))
            })
            .child(
                v_flex()
                    .id("active-queue")
                    .test_support()
                    .max_h(gpui_kit::rems(15.))
                    .min_h_0()
                    .bg(cx.theme().group_box)
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(cx.theme().radius_lg)
                    .shadow(tactile_panel_shadows(cx))
                    .overflow_hidden()
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .px_4()
                            .py_2()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(div().text_sm().font_semibold().child(tr!("tasks.queue")))
                            .child(metadata_chip(count.to_string(), cx)),
                    )
                    .when(count == 0, |view| {
                        view.child(
                            div()
                                .px_4()
                                .py_4()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(tr!("tasks.empty")),
                        )
                    })
                    .when(count > 0, |view| {
                        view.child(
                            div()
                                .relative()
                                .w_full()
                                .h(gpui_kit::rems(12.))
                                .child(
                                    uniform_list(
                                        "active-task-list",
                                        count,
                                        cx.processor(
                                            |this, range: std::ops::Range<usize>, _, cx| {
                                                let source = this.stores.tasks().read(cx).records();
                                                let records: Vec<_> = this.active_rows[range]
                                                    .iter()
                                                    .filter_map(|row| {
                                                        source
                                                            .iter()
                                                            .find(|record| record.id == row.id)
                                                            .map(|record| {
                                                                (record.clone(), row.child)
                                                            })
                                                    })
                                                    .collect();
                                                records
                                                    .iter()
                                                    .map(|(record, child)| {
                                                        this.render_active(record, *child, cx)
                                                            .into_any_element()
                                                    })
                                                    .collect::<Vec<_>>()
                                            },
                                        ),
                                    )
                                    .h(gpui_kit::rems(12.))
                                    .track_scroll(&self.queue_scroll),
                                )
                                .vertical_scrollbar(&self.queue_scroll),
                        )
                    }),
            )
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().text_sm().font_semibold().child(tr!("tasks.history")))
                    .child({
                        let filter_ix = match self.history_filter {
                            HistoryFilter::All => 0,
                            HistoryFilter::Failed => 1,
                            HistoryFilter::Succeeded => 2,
                        };
                        TabBar::new("tasks-history-filter")
                            .segmented()
                            .small()
                            .selected_index(filter_ix)
                            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                                let next = match *ix {
                                    1 => HistoryFilter::Failed,
                                    2 => HistoryFilter::Succeeded,
                                    _ => HistoryFilter::All,
                                };
                                this.set_history_filter(next, cx);
                            }))
                            .child(Tab::new().label(tr!("common.all")))
                            .child(Tab::new().label(tr!("tasks.state.failed")))
                            .child(Tab::new().label(tr!("tasks.state.succeeded")))
                    }),
            )
            .child(
                div()
                    .id("tasks-history")
                    .test_support()
                    .when(!history_empty, |view| view.flex_1().min_h_0())
                    .when(history_empty, |view| view.h(gpui_kit::rems(7.5)))
                    .w_full()
                    .bg(cx.theme().group_box)
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(cx.theme().radius_lg)
                    .shadow(tactile_panel_shadows(cx))
                    .overflow_hidden()
                    .on_prepaint(sync_table_width(
                        self.history.clone(),
                        px(2.),
                        |delegate, width| delegate.columns.needs_update(width),
                        |delegate, width| delegate.columns.set_available_width(width),
                    ))
                    .child(
                        DataTable::new(&self.history)
                            .small()
                            .bordered(false)
                            .accessibility_label(tr!("tasks.history")),
                    ),
            )
            .into_any_element()
    }
}

impl Render for TasksView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("tasks-view")
            .test_support()
            .size_full()
            .min_h_0()
            .gap_4()
            .child(
                h_flex().child(
                    TabBar::new("tasks-tabs")
                        .segmented()
                        .selected_index(usize::from(self.command_log_open))
                        .child(Tab::new().label(tr!("tasks.background")))
                        .child(Tab::new().label(tr!("tasks.command_log")))
                        .on_click(cx.listener(|this, index, window, cx| {
                            this.set_command_log_open(*index == 1, window, cx)
                        })),
                ),
            )
            .when(self.command_log_open, |view| {
                view.when_some(self.command_log.clone(), |view, log| view.child(log))
            })
            .when(!self.command_log_open, |view| {
                view.child(self.render_background(cx))
            })
    }
}

#[derive(Default)]
struct BatchDisclosure {
    expanded: BTreeSet<TaskId>,
    focus: BTreeMap<TaskId, gpui_kit::FocusHandle>,
}
impl BatchDisclosure {
    fn toggle(&mut self, id: TaskId, window: &mut Window, cx: &mut Context<Self>) {
        if !self.expanded.remove(&id) {
            self.expanded.insert(id);
        }
        self.focus[&id].focus(window, cx);
        cx.notify();
    }
}

#[derive(Clone, Copy)]
struct TaskRow {
    id: TaskId,
    child: bool,
}

fn task_rows(records: &[TaskRecord], expanded: &BTreeSet<TaskId>, active: bool) -> Vec<TaskRow> {
    let batches: BTreeSet<_> = records
        .iter()
        .filter(|record| record.kind == TaskKind::WorkloadAutoStart)
        .map(|record| record.id)
        .collect();
    let mut rows = Vec::new();
    for record in records {
        if record.parent_id.is_some_and(|id| batches.contains(&id))
            || task::is_active(record.state) != active
        {
            continue;
        }
        rows.push(TaskRow {
            id: record.id,
            child: false,
        });
        if batches.contains(&record.id) && expanded.contains(&record.id) {
            rows.extend(
                records
                    .iter()
                    .filter(|child| child.parent_id == Some(record.id))
                    .map(|child| TaskRow {
                        id: child.id,
                        child: true,
                    }),
            );
        }
    }
    rows
}

fn batch_disclosure_button(id: TaskId, expanded: bool, focus: &gpui_kit::FocusHandle) -> Button {
    let label = if expanded {
        tr!("tasks.collapse_batch")
    } else {
        tr!("tasks.expand_batch")
    };
    Button::new(("batch-disclosure", id.value()))
        .small()
        .ghost()
        .icon(if expanded {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        })
        .accessibility_label(label.clone())
        .tooltip(label)
        .aria_expanded(expanded)
        .track_focus(focus)
}

const TASK_HISTORY_COLUMNS: [ColumnSpec; 5] = [
    ColumnSpec::new(8.5, 1.4),
    ColumnSpec::new(6.5, 1.2),
    ColumnSpec::new(6.5, 1.7),
    ColumnSpec::new(11.2, 0.7),
    ColumnSpec::new(7.5, 0.4),
];

struct TaskHistoryTable {
    store: Entity<TaskCenterStore>,
    disclosure: Entity<BatchDisclosure>,
    rows: Vec<TaskRow>,
    columns: ResponsiveColumns,
}
impl TaskHistoryTable {
    fn record<'a>(&self, ix: usize, cx: &'a App) -> &'a TaskRecord {
        self.store
            .read(cx)
            .records()
            .iter()
            .find(|record| record.id == self.rows[ix].id)
            .expect("visible task row")
    }
    fn text(&self, row: usize, col: usize, cx: &App) -> String {
        let record = self.record(row, cx);
        match col {
            0 => task::kind(record.kind),
            1 => task::target(&record.target),
            2 => {
                if record.outcome.is_some() {
                    format!("{} · {}", task::state(record.state), task::summary(record))
                } else {
                    task::state(record.state)
                }
            }
            3 => record
                .finished_at
                .map(task::timestamp)
                .unwrap_or_else(|| tr!("common.not_available")),
            _ => tr!("tasks.log"),
        }
    }
}

impl TableDelegate for TaskHistoryTable {
    fn columns_count(&self, _: &App) -> usize {
        TASK_HISTORY_COLUMNS.len()
    }
    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }
    fn column(&self, col: usize, cx: &App) -> Column {
        let (key, resizable) = [
            ("tasks.name", true),
            ("tasks.target", true),
            ("tasks.state", true),
            ("tasks.finished", true),
            ("tasks.log", false),
        ][col];
        let font = cx.theme().font_size;
        let width = self.columns.width_for(&TASK_HISTORY_COLUMNS, col, font);
        Column::new(key, tr!(key))
            .width(width)
            .min_width(TASK_HISTORY_COLUMNS[col].min_width(font))
            .resizable(resizable)
            .movable(false)
    }
    fn render_th(
        &mut self,
        col: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let text = self.column(col, cx).name;
        div()
            .id(("task-column", col))
            .test_support()
            .w_full()
            .min_w_0()
            .aria_label(text.clone())
            .truncate()
            .child(text)
    }
    fn render_tr(
        &mut self,
        row: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        div().id(("history-row", self.rows[row].id.value()))
    }
    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let record = self.record(row, cx);
        if col == 0 {
            let id = record.id;
            let expanded = self.disclosure.read(cx).expanded.contains(&id);
            let disclosure = self.disclosure.clone();
            return h_flex()
                .id(("history-task", id.value()))
                .test_support()
                .size_full()
                .min_w_0()
                .items_center()
                .gap_1()
                .when(self.rows[row].child, |cell| cell.pl_6())
                .when(record.kind == TaskKind::WorkloadAutoStart, |cell| {
                    cell.child(
                        batch_disclosure_button(id, expanded, &self.disclosure.read(cx).focus[&id])
                            .on_click(move |_, window, cx| {
                                disclosure.update(cx, |state, cx| state.toggle(id, window, cx));
                            }),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(self.text(row, col, cx)),
                )
                .into_any_element();
        }
        if col == 4 {
            let id = record.id;
            let store = self.store.clone();
            let row_actions = h_flex()
                .size_full()
                .min_w_0()
                .items_center()
                .justify_start()
                .gap_1()
                .ml(px(-4.));
            if let Some(error) = record.error.clone() {
                let has_log = store
                    .read(cx)
                    .log(id)
                    .is_some_and(|log| !log.lines().is_empty());
                return row_actions
                    .child(
                        Button::new(("history-error", id.value()))
                            .small()
                            .ghost()
                            .px_1()
                            .label(tr!("diagnostics.view_details"))
                            .on_click(move |_, window, cx| {
                                super::open_error_details(error.clone(), Some(id), window, cx)
                            }),
                    )
                    .when(has_log, |row| {
                        row.child(
                            Button::new(("history-log", id.value()))
                                .xsmall()
                                .ghost()
                                .icon(IconName::File)
                                .accessibility_label(tr!("tasks.log"))
                                .tooltip(tr!("tasks.log"))
                                .on_click(move |_, window, cx| {
                                    open_log(store.clone(), id, window, cx)
                                }),
                        )
                    })
                    .into_any_element();
            }
            return row_actions
                .child(
                    Button::new(("history-log", id.value()))
                        .small()
                        .ghost()
                        .px_1()
                        .label(tr!("tasks.log"))
                        .on_click(move |_, window, cx| open_log(store.clone(), id, window, cx)),
                )
                .into_any_element();
        }
        let text = self.text(row, col, cx);
        let detail = record
            .error
            .as_ref()
            .map(wsldesktop_ui::error::render)
            .unwrap_or_else(|| {
                format!(
                    "{}: {} · {}",
                    tr!("tasks.created"),
                    task::timestamp(record.created_at),
                    task::summary(record)
                )
            });
        h_flex()
            .id(("history-cell", (record.id.value() << 3) | col as u64))
            .size_full()
            .min_w_0()
            .items_center()
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(detail.clone()).build(window, cx)
            })
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .when(col == 3, |cell| {
                        cell.font_family(cx.theme().mono_font_family.clone())
                    })
                    .truncate()
                    .child(text),
            )
            .into_any_element()
    }
    fn cell_label(&self, row: usize, col: usize, cx: &App) -> Option<SharedString> {
        Some(self.text(row, col, cx).into())
    }
    fn render_empty(
        &mut self,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div().p_4().child(tr!("tasks.history_empty"))
    }
}

pub(crate) fn open_log(
    store: Entity<TaskCenterStore>,
    id: TaskId,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx: &mut Context<TaskLogView>| {
        let output = cx.new(|cx| TextareaState::new(window, cx).soft_wrap(false));
        let subscription = cx.observe_in(&store, window, |this, _, window, cx| {
            this.sync_log(window, cx)
        });
        let mut view = TaskLogView {
            store,
            id,
            output,
            subscription,
        };
        view.sync_log(window, cx);
        view
    });
    let width = window.rem_size() * 36.;
    window.open_dialog(cx, move |dialog, _, _| dialog.w(width).child(view.clone()));
}

struct TaskLogView {
    store: Entity<TaskCenterStore>,
    id: TaskId,
    output: Entity<TextareaState>,
    subscription: gpui_kit::Subscription,
}
impl TaskLogView {
    fn sync_log(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self
            .store
            .read(cx)
            .log(self.id)
            .map(|log| {
                log.lines()
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        self.output.update(cx, |state, cx| {
            if state.value().as_ref() != text.as_str() {
                state.set_value(text, window, cx);
            }
        });
        cx.notify();
    }
}
impl Render for TaskLogView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _ = &self.subscription;
        let store = self.store.read(cx);
        let record = store.records().iter().find(|record| record.id == self.id);
        let title = tr!(
            "tasks.log_title",
            name = record
                .map(|record| task::kind(record.kind))
                .unwrap_or_default()
        );
        let count = store.log(self.id).map_or(0, |log| log.lines().len());
        v_flex()
            .id("task-log-view")
            .test_support()
            .w_full()
            .gap_3()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().text_lg().font_semibold().truncate().child(title))
                    .when(count > 0, |row| {
                        row.child(
                            Button::new("task-log-copy")
                                .ghost()
                                .small()
                                .icon(IconName::Copy)
                                .label(tr!("common.copy"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let text = this.output.read(cx).value().to_string();
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        wsldesktop_core::diagnostic::redact_text(&text),
                                    ));
                                    window.push_notification(
                                        Notification::success(tr!("common.copied")),
                                        cx,
                                    );
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .id("task-outcome")
                    .test_support()
                    .text_sm()
                    .child(record.map(task::summary).unwrap_or_default()),
            )
            .when_some(
                record
                    .and_then(|record| record.error.as_ref())
                    .map(wsldesktop_ui::error::render),
                |view, error| {
                    view.child(
                        div()
                            .text_color(
                                if record.is_some_and(|record| {
                                    record.state == wsldesktop_core::task::TaskState::Cancelled
                                }) {
                                    cx.theme().muted_foreground
                                } else {
                                    cx.theme().danger
                                },
                            )
                            .child(error),
                    )
                },
            )
            .when(count == 0, |view| view.child(tr!("tasks.log_empty")))
            .when(count > 0, |view| {
                view.child(
                    div().id("task-log-output").test_support().w_full().child(
                        Textarea::new(&self.output)
                            .readonly(true)
                            .aria_label(tr!("tasks.log_label"))
                            .font_family(cx.theme().mono_font_family.clone())
                            .h(gpui_kit::rems(20.)),
                    ),
                )
            })
    }
}
