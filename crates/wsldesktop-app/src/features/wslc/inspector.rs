use super::{
    bordered_bg, check_box, fill_col, flex_fill, is_session_ready, observe_wslc_lifecycle,
    search_bar_input, small_icon_btn, sync::WslcSynchronization,
};
use crate::{
    coordinator::AppStores,
    io::{run_in_domain, spawn_domain},
    navigation::{Route, WslcPage},
    services::AppServices,
};
use gpui_kit::{
    AnyElement, App, AppContext, ClipboardItem, Context, Entity, ScrollDelta, ScrollEvent,
    Subscription, Task, TestSupportExt, Window, WindowVisibility,
    assets::IconName,
    component::{
        ActiveTheme, Icon, Sizable, StyledExt, VirtualListScrollHandle, WindowExt,
        button::{Button, ButtonVariants},
        h_flex,
        input::{Editor, EditorState, InputState},
        notification::Notification,
        scroll::ScrollableElement,
        tab::{Tab, TabBar},
        v_flex,
    },
    div,
    prelude::*,
};
use std::{rc::Rc, time::Duration};
use wsldesktop_core::{
    error::{DomainError, ErrorKind},
    log_ring::ContainerLogRing,
    ports::CancellationToken,
    resource_lock::WslcResourceKind,
    wslc::{WslcStats, WslcStreamMessage},
};
use wsldesktop_ui::{
    primitives::{capacity_meter, error_text, muted_xs, usage_tone},
    tr,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InspectorTab {
    #[default]
    Logs,
    Inspect,
    Stats,
}

#[derive(Default)]
struct InspectorState {
    target: Option<(String, String)>,
    identity: Option<(Option<u64>, Option<u32>)>,
    tab: InspectorTab,
    active: bool,
    generation: u64,
    logs: ContainerLogRing,
    log_lines: Vec<String>,
    log_sizes: Rc<Vec<gpui_kit::Size<gpui_kit::Pixels>>>,
    log_task: Option<Task<()>>,
    logs_ended: bool,
    inspect_loaded: bool,
    inspect_task: Option<Task<()>>,
    stats: Vec<WslcStats>,
    stats_task: Option<Task<()>>,
    stats_cancellation: Option<CancellationToken>,
    error: Option<DomainError>,
}

pub struct ContainerInspector {
    stores: AppStores,
    synchronization: Entity<WslcSynchronization>,
    log_scroll: VirtualListScrollHandle,
    log_search: Entity<InputState>,
    auto_scroll: bool,
    inspect: Entity<EditorState>,
    state: InspectorState,
    subscriptions: Vec<Subscription>,
}

impl ContainerInspector {
    pub fn new(
        stores: AppStores,
        synchronization: Entity<WslcSynchronization>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let log_search =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr!("wslc.logs_search")));
        let inspect = cx.new(|cx| EditorState::new(window, cx));
        let mut subscriptions =
            observe_wslc_lifecycle(&stores, window, Self::synchronize, Self::on_close, cx);
        subscriptions.extend([
            cx.observe_in(stores.settings(), window, |this, _, window, cx| {
                this.log_search.update(cx, |s, cx| {
                    s.set_placeholder(tr!("wslc.logs_search"), window, cx)
                });
                cx.notify();
            }),
            cx.observe(&log_search, |this, _, cx| {
                this.filter_logs(cx);
                cx.notify();
            }),
        ]);
        Self {
            stores,
            synchronization,
            log_scroll: VirtualListScrollHandle::new(),
            log_search,
            auto_scroll: true,
            inspect,
            state: InspectorState::default(),
            subscriptions,
        }
    }

    pub fn tab(&self) -> InspectorTab {
        self.state.tab
    }
    pub fn stats(&self) -> &[WslcStats] {
        &self.state.stats
    }
    pub fn logs(&self) -> &ContainerLogRing {
        &self.state.logs
    }

    fn on_close(&mut self, cx: &mut Context<Self>) {
        self.stop_all(cx);
        self.state.active = false;
    }

    fn stop_all(&mut self, cx: &mut Context<Self>) {
        self.stop_logs(cx);
        self.stop_stats();
        self.state.inspect_task = None;
        self.state.generation += 1;
    }

    pub fn select(
        &mut self,
        target: Option<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let identity = target.as_ref().and_then(|(name, _)| {
            self.stores
                .wslc()
                .read(cx)
                .snapshot()
                .sessions
                .iter()
                .find(|s| &s.id == name)
                .map(|s| (s.runtime_id, s.creator_pid))
        });
        if self.state.target == target && self.state.identity == identity {
            return;
        }
        self.stop_all(cx);
        self.state.logs.clear();
        self.state.stats.clear();
        self.state.error = None;
        self.state.inspect_loaded = false;
        self.inspect.update(cx, |s, cx| s.set_value("", window, cx));
        self.state.identity = identity;
        self.state.target = target;
        self.state.logs_ended = false;
        self.filter_logs(cx);
        self.synchronize(window, cx);
        cx.notify();
    }

    pub fn set_tab(&mut self, tab: InspectorTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.tab == tab {
            return;
        }
        self.state.tab = tab;
        self.state.generation += 1;
        self.state.error = None;
        self.synchronize(window, cx);
        cx.notify();
    }

    fn synchronize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let navigation = self.stores.navigation().read(cx).snapshot();
        let valid = self.state.target.as_ref().is_some_and(|(name, _)| {
            self.stores
                .wslc()
                .read(cx)
                .snapshot()
                .sessions
                .iter()
                .any(|s| {
                    &s.id == name
                        && is_session_ready(s)
                        && Some((s.runtime_id, s.creator_pid)) == self.state.identity
                })
        });
        let active = valid
            && window.is_window_active()
            && window.visibility() == WindowVisibility::Visible
            && navigation.route == Route::Wslc
            && navigation.wslc_page == WslcPage::Containers
            && self
                .state
                .target
                .as_ref()
                .is_some_and(|(name, _)| navigation.session.as_ref() == Some(name));
        if active && !self.state.active {
            self.state.logs_ended = false;
        } else if !active && self.state.active {
            self.state.generation += 1;
        }
        self.state.active = active;
        if !active || self.state.tab != InspectorTab::Logs {
            self.stop_logs(cx);
        }
        if !active || self.state.tab != InspectorTab::Stats {
            self.stop_stats();
        }
        if !active || self.state.tab != InspectorTab::Inspect {
            self.state.inspect_task = None;
        }
        if !active {
            return;
        }
        match self.state.tab {
            InspectorTab::Logs if self.state.log_task.is_none() && !self.state.logs_ended => {
                self.start_logs(window, cx)
            }
            InspectorTab::Stats if self.state.stats_task.is_none() => self.start_stats(window, cx),
            InspectorTab::Inspect
                if !self.state.inspect_loaded && self.state.inspect_task.is_none() =>
            {
                self.start_inspect(window, cx)
            }
            _ => {}
        }
    }

    fn stop_logs(&mut self, cx: &mut Context<Self>) {
        self.state.log_task = None;
        if let Some((_, id)) = &self.state.target {
            self.synchronization
                .update(cx, |sync, _| sync.stop_logs(id));
        }
    }

    fn start_logs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, id)) = &self.state.target else {
            return;
        };
        let receiver = match self
            .synchronization
            .update(cx, |sync, cx| sync.follow_logs(id, 5_000, window, cx))
        {
            Ok(receiver) => receiver,
            Err(error) => {
                self.state.error = Some(error);
                self.state.logs_ended = true;
                cx.notify();
                return;
            }
        };
        self.state.logs.clear();
        self.filter_logs(cx);
        cx.notify();
        let generation = self.state.generation;
        self.state.log_task = Some(cx.spawn_in(window, async move |this, cx| {
            while let Ok(first) = receiver.recv().await {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let mut messages = vec![first];
                while messages.len() <= 128
                    && let Ok(message) = receiver.try_recv()
                {
                    messages.push(message);
                }
                let finished = messages
                    .iter()
                    .any(|m| matches!(m, WslcStreamMessage::Finished { .. }));
                if this
                    .update_in(cx, |this, _, cx| {
                        if this.state.generation != generation {
                            return;
                        }
                        for message in messages {
                            match message {
                                WslcStreamMessage::Line { text, .. } => {
                                    this.state.logs.append(&text)
                                }
                                WslcStreamMessage::Finished { result, .. } => {
                                    this.state.error =
                                        result.err().filter(|e| e.kind() != &ErrorKind::Cancelled);
                                    this.state.logs_ended = true;
                                    this.stop_logs(cx);
                                }
                                _ => {}
                            }
                        }
                        this.filter_logs(cx);
                        cx.notify();
                    })
                    .is_err()
                    || finished
                {
                    break;
                }
            }
        }));
    }

    fn start_stats(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((session, id)) = self.state.target.clone() else {
            return;
        };
        let gateway = cx.global::<AppServices>().wslc().clone();
        let generation = self.state.generation;
        let cancellation = CancellationToken::default();
        self.state.stats_cancellation = Some(cancellation.clone());
        self.state.stats_task = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                let (gw, s, id, cancel) = (
                    gateway.clone(),
                    session.clone(),
                    id.clone(),
                    cancellation.clone(),
                );
                let result =
                    spawn_domain(move || gw.container_stats_with_cancellation(&s, &id, &cancel))
                        .recv()
                        .await
                        .unwrap_or_else(|_| Err(DomainError::new(ErrorKind::CommandFailed)));
                if this
                    .update_in(cx, |this, _, cx| {
                        if this.state.generation != generation
                            || !this.state.active
                            || this.state.tab != InspectorTab::Stats
                        {
                            return;
                        }
                        match result {
                            Ok(stats) => {
                                this.state.stats = stats;
                                this.state.error = None;
                            }
                            Err(error) => this.state.error = Some(error),
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
        }));
    }

    fn stop_stats(&mut self) {
        if let Some(cancellation) = self.state.stats_cancellation.take() {
            cancellation.cancel();
        }
        self.state.stats_task = None;
    }

    fn start_inspect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((session, id)) = self.state.target.clone() else {
            return;
        };
        let gateway = cx.global::<AppServices>().wslc().clone();
        let generation = self.state.generation;
        self.state.inspect_task = Some(run_in_domain(
            window,
            cx,
            move || {
                let records =
                    gateway.inspect_resource(&session, WslcResourceKind::Container, &id)?;
                wsldesktop_core::wslc::format_inspect(&records)
            },
            move |this, result, window, cx| {
                if this.state.generation != generation {
                    return;
                }
                this.state.inspect_task = None;
                this.state.inspect_loaded = true;
                match result {
                    Ok(text) => this
                        .inspect
                        .update(cx, |s, cx| s.set_value(text, window, cx)),
                    Err(error) => this.state.error = Some(error),
                }
                cx.notify();
            },
        ));
    }

    fn set_auto_scroll(&mut self, value: bool, cx: &mut Context<Self>) {
        self.auto_scroll = value;
        self.filter_logs(cx);
        cx.notify();
    }

    fn filter_logs(&mut self, cx: &App) {
        let query = self.log_search.read(cx).value().to_lowercase();
        self.state.log_lines = self
            .state
            .logs
            .lines()
            .iter()
            .filter(|line| query.is_empty() || line.to_lowercase().contains(&query))
            .cloned()
            .collect();
        let max_chars = self
            .state
            .log_lines
            .iter()
            .map(|l| l.chars().count())
            .max()
            .unwrap_or(0);
        let row_width = cx.theme().font_size * (max_chars.max(40) as f32 * 0.62);
        let row_height = cx.theme().font_size * 1.5;
        self.state.log_sizes = Rc::new(vec![
            gpui_kit::size(row_width, row_height);
            self.state.log_lines.len()
        ]);
        if self.auto_scroll {
            let handle = self.log_scroll.base_handle();
            let mut offset = handle.offset();
            offset.y = -row_height * self.state.log_lines.len() as f32;
            handle.set_offset(offset);
        }
    }

    fn copy(&self, window: &mut Window, cx: &mut Context<Self>) {
        let text = if self.state.tab == InspectorTab::Inspect {
            self.inspect.read(cx).value().to_string()
        } else {
            self.state.log_lines.join("\n")
        };
        cx.write_to_clipboard(ClipboardItem::new_string(
            wsldesktop_core::diagnostic::redact_text(&text),
        ));
        window.push_notification(Notification::success(tr!("common.copied")), cx);
    }

    fn copy_button(&self, id: &'static str, cx: &mut Context<Self>) -> Button {
        small_icon_btn(id, IconName::Copy, "common.copy")
            .ghost()
            .on_click(cx.listener(|this, _, window, cx| this.copy(window, cx)))
    }

    fn render_logs(&self, cx: &mut Context<Self>) -> AnyElement {
        let toolbar = h_flex()
            .items_center()
            .gap_2()
            .child(search_bar_input("wslc-log-search", &self.log_search))
            .child(check_box(
                "wslc-log-follow",
                "wslc.auto_scroll",
                self.auto_scroll,
                |this, value, _, cx| this.set_auto_scroll(value, cx),
                cx,
            ))
            .child(self.copy_button("wslc-log-copy", cx))
            .child(
                small_icon_btn("wslc-log-clear", IconName::Trash, "common.clear")
                    .ghost()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.logs.clear();
                        this.filter_logs(cx);
                        cx.notify();
                    })),
            );
        let list = gpui_kit::component::v_virtual_list(
            cx.entity(),
            "wslc-log-lines",
            self.state.log_sizes.clone(),
            |this, range, _, cx| {
                range
                    .map(|ix| {
                        div()
                            .h(cx.theme().font_size * 1.5)
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_xs()
                            .whitespace_nowrap()
                            .child(this.state.log_lines[ix].clone())
                            .into_any_element()
                    })
                    .collect()
            },
        )
        .track_scroll(&self.log_scroll)
        .size_full();
        let log_box = bordered_bg(flex_fill(), cx)
            .relative()
            .overflow_hidden()
            .px_2p5()
            .py_1p5()
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                let scrolled_up = match event.delta {
                    ScrollDelta::Lines(point) | ScrollDelta::Pages(point) => point.y > 0.,
                    ScrollDelta::Pixels(point) => f32::from(point.y) > 0.,
                };
                if scrolled_up && this.auto_scroll {
                    this.auto_scroll = false;
                    cx.notify();
                }
            }))
            .child(list)
            .when(
                !self.auto_scroll && !self.state.log_lines.is_empty(),
                |box_el| {
                    box_el.child(
                        div().absolute().bottom_2().right_4().child(
                            Button::new("wslc-log-jump-bottom")
                                .primary()
                                .xsmall()
                                .icon(IconName::ArrowDown)
                                .label(tr!("wslc.log_jump_bottom"))
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.set_auto_scroll(true, cx)),
                                ),
                        ),
                    )
                },
            )
            .vertical_scrollbar(&self.log_scroll)
            .horizontal_scrollbar(&self.log_scroll);
        v_flex()
            .flex_1()
            .min_h_0()
            .gap_2()
            .child(toolbar)
            .child(log_box)
            .into_any_element()
    }

    fn render_inspect(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .flex_1()
            .min_h_0()
            .gap_2()
            .child(
                h_flex()
                    .justify_end()
                    .child(self.copy_button("wslc-inspect-copy", cx)),
            )
            .child(
                flex_fill()
                    .id("wslc-inspect-json")
                    .test_support()
                    .child(Editor::new(&self.inspect).readonly(true).h_full()),
            )
            .into_any_element()
    }

    fn render_stats(&self, cx: &App) -> AnyElement {
        let rows = self.state.stats.iter().flat_map(|s| {
            let cpu = s
                .cpu_percent
                .trim()
                .trim_end_matches('%')
                .parse::<f32>()
                .ok()
                .map(|v| (v / 100.0).clamp(0.0, 1.0));
            [
                ("CPU".to_owned(), s.cpu_percent.clone(), cpu),
                (tr!("wslc.memory"), s.memory_usage.clone(), None),
                (tr!("wslc.network_io"), s.network_io.clone(), None),
                (tr!("wslc.disk_io"), s.block_io.clone(), None),
                ("PIDs".into(), s.pids.to_string(), None),
            ]
        });
        v_flex()
            .gap_2()
            .when(self.state.stats.is_empty(), |view| {
                view.child(
                    bordered_bg(div(), cx)
                        .id("wslc-stats-empty")
                        .px_3()
                        .py_4()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(tr!("wslc.stats_waiting")),
                )
            })
            .children(rows.map(|(name, value, ratio)| {
                bordered_bg(v_flex(), cx)
                    .w_full()
                    .px_3()
                    .py_2()
                    .gap_1p5()
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(muted_xs(name, cx))
                            .child(
                                div()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .child(value),
                            ),
                    )
                    .when(ratio.is_some(), |row| {
                        row.child(capacity_meter(ratio, usage_tone(ratio), cx))
                    })
            }))
            .into_any_element()
    }
}

impl Render for ContainerInspector {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _ = &self.subscriptions;
        let tab = match self.state.tab {
            InspectorTab::Logs => 0,
            InspectorTab::Inspect => 1,
            InspectorTab::Stats => 2,
        };
        let content = self.state.target.is_some().then(|| match self.state.tab {
            InspectorTab::Logs => self.render_logs(cx),
            InspectorTab::Inspect => self.render_inspect(cx),
            InspectorTab::Stats => self.render_stats(cx),
        });
        fill_col("wslc-inspector")
            .gap_2()
            .child(
                h_flex().child(
                    TabBar::new("wslc-inspector-tabs")
                        .segmented()
                        .selected_index(tab)
                        .child(Tab::new().label(tr!("wslc.logs")))
                        .child(Tab::new().label(tr!("wslc.inspect")))
                        .child(Tab::new().label(tr!("wslc.stats")))
                        .on_click(cx.listener(|this, ix, window, cx| {
                            let next = match ix {
                                1 => InspectorTab::Inspect,
                                2 => InspectorTab::Stats,
                                _ => InspectorTab::Logs,
                            };
                            this.set_tab(next, window, cx);
                        })),
                ),
            )
            .when_some(self.state.error.as_ref(), |view, e| {
                view.child(error_text(e, cx))
            })
            .when(self.state.target.is_none(), |view| {
                view.child(
                    h_flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(
                            Icon::new(IconName::Container)
                                .small()
                                .text_color(cx.theme().muted_foreground),
                        )
                        .child(tr!("wslc.select_container")),
                )
            })
            .children(content)
    }
}
