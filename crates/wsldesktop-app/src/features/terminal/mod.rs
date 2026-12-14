use crate::{features::wsl::WslStore, services::AppServices};
use gpui_kit::{
    ClipboardItem, Context, Entity, FocusHandle, Hsla, KeyDownEvent, MouseButton, ScrollDelta,
    ScrollEvent, Task, TestSupportExt, Window,
    assets::IconName,
    component::{
        ActiveTheme, Disableable, Icon, Sizable, StyledExt, WindowExt,
        button::{Button, ButtonVariants},
        h_flex,
        menu::{DropdownMenu, PopupMenuItem},
        notification::Notification,
        v_flex,
    },
    div,
    prelude::*,
    rgba,
};
use std::sync::Arc;
use wsldesktop_core::{
    error::DomainError,
    ports::{
        IntegratedTerminalEvent, IntegratedTerminalSession, IntegratedTerminalSink, TerminalTarget,
        WslEnvironment,
    },
    terminal_screen::{TerminalColor, TerminalScreen},
    wsl_lifecycle::{DistroCommand, command_available},
};
use wsldesktop_ui::{
    primitives::{StatusTone, status_dot},
    tr,
};

const DEFAULT_COLS: u16 = 110;

struct ChannelTerminalSink {
    sender: async_channel::Sender<IntegratedTerminalEvent>,
}

impl IntegratedTerminalSink for ChannelTerminalSink {
    fn emit(&self, event: IntegratedTerminalEvent) {
        let _ = self.sender.send_blocking(event);
    }
}

struct TerminalTab {
    id: u64,
    target: TerminalTarget,
    base_title: String,
    screen: TerminalScreen,
    session: Option<Arc<dyn IntegratedTerminalSession>>,
    exited: Option<Option<i32>>,
    error: Option<DomainError>,
    scroll_offset: usize,
    _reader: Option<Task<()>>,
}

impl TerminalTab {
    fn title(&self) -> &str {
        self.screen.title().unwrap_or(&self.base_title)
    }

    fn close_session(&mut self) {
        self._reader = None;
        if let Some(session) = self.session.take() {
            session.close();
        }
    }
}

impl Drop for TerminalTab {
    fn drop(&mut self) {
        self.close_session();
    }
}

pub struct IntegratedTerminalDock {
    wsl_store: Entity<WslStore>,
    tabs: Vec<TerminalTab>,
    active_tab: Option<u64>,
    visible: bool,
    expanded: bool,
    next_id: u64,
    focus: FocusHandle,
}

impl IntegratedTerminalDock {
    pub fn new(wsl_store: Entity<WslStore>, cx: &mut Context<Self>) -> Self {
        Self {
            wsl_store,
            tabs: Vec::new(),
            active_tab: None,
            visible: false,
            expanded: false,
            next_id: 1,
            focus: cx.focus_handle().tab_stop(true),
        }
    }

    pub fn has_tabs(&self) -> bool {
        !self.tabs.is_empty()
    }

    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_visible(&self) -> bool {
        self.visible && !self.tabs.is_empty()
    }

    pub fn toggle_visible(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.is_empty() {
            return;
        }
        self.visible = !self.visible;
        if self.visible {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    pub fn close_all(&mut self) {
        for tab in &mut self.tabs {
            tab.close_session();
        }
        self.tabs.clear();
        self.active_tab = None;
        self.visible = false;
    }

    pub fn open(&mut self, target: TerminalTarget, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let (cols, rows) = self.estimate_grid(window);
        let base_title = target_title(&target);
        let mut tab = TerminalTab {
            id,
            target: target.clone(),
            base_title,
            screen: TerminalScreen::new(cols, rows),
            session: None,
            exited: None,
            error: None,
            scroll_offset: 0,
            _reader: None,
        };
        self.spawn_into_tab(&mut tab, cols, rows, window, cx);
        self.tabs.push(tab);
        self.active_tab = Some(id);
        self.visible = true;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn estimate_grid(&self, window: &Window) -> (u16, u16) {
        let rem = f32::from(window.rem_size()).max(12.);
        let width = f32::from(window.viewport_size().width);
        let height = f32::from(window.viewport_size().height);
        let pane_height = if self.expanded {
            (height * 0.56).max(rem * 16.)
        } else {
            (height * 0.36).clamp(rem * 13., rem * 22.)
        };
        let usable_width = (width - rem * 18.).max(rem * 30.);
        let cols = ((usable_width / (rem * 0.56)) as u16).clamp(40, 220);
        let rows = (((pane_height - rem * 3.5) / (rem * 1.25)) as u16).clamp(8, 60);
        (cols.max(DEFAULT_COLS.min(cols)), rows.max(8))
    }

    fn spawn_into_tab(
        &self,
        tab: &mut TerminalTab,
        cols: u16,
        rows: u16,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        tab.close_session();
        tab.exited = None;
        tab.error = None;
        tab.scroll_offset = 0;
        let (sender, receiver) = async_channel::bounded(256);
        let sink: Arc<dyn IntegratedTerminalSink> = Arc::new(ChannelTerminalSink { sender });
        let host = cx.global::<AppServices>().host().clone();
        match host.spawn_integrated_terminal(&tab.target, cols, rows, sink) {
            Ok(session) => {
                tab.session = Some(session);
                let tab_id = tab.id;
                tab._reader = Some(cx.spawn_in(window, async move |this, cx| {
                    while let Ok(first) = receiver.recv().await {
                        let mut batch = vec![first];
                        for _ in 0..64 {
                            if let Ok(next) = receiver.try_recv() {
                                batch.push(next);
                            } else {
                                break;
                            }
                        }
                        if this
                            .update_in(cx, |this, _, cx| {
                                if let Some(tab) = this.tabs.iter_mut().find(|t| t.id == tab_id) {
                                    for event in batch {
                                        match event {
                                            IntegratedTerminalEvent::Output(bytes) => {
                                                tab.screen.feed(&bytes);
                                            }
                                            IntegratedTerminalEvent::Exited(code) => {
                                                tab.exited = Some(code);
                                                tab.session = None;
                                            }
                                        }
                                    }
                                    cx.notify();
                                }
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                }));
            }
            Err(error) => {
                tab.error = Some(error);
            }
        }
    }

    fn active_tab_mut(&mut self) -> Option<&mut TerminalTab> {
        let id = self.active_tab?;
        self.tabs.iter_mut().find(|tab| tab.id == id)
    }

    fn active_tab_ref(&self) -> Option<&TerminalTab> {
        let id = self.active_tab?;
        self.tabs.iter().find(|tab| tab.id == id)
    }

    fn close_tab(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(pos) = self.tabs.iter().position(|tab| tab.id == id) {
            let mut removed = self.tabs.remove(pos);
            removed.close_session();
            if self.active_tab == Some(id) {
                self.active_tab = self
                    .tabs
                    .get(pos.min(self.tabs.len().saturating_sub(1)))
                    .map(|tab| tab.id);
            }
            if self.tabs.is_empty() {
                self.visible = false;
            }
            cx.notify();
        }
    }

    fn restart_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.active_tab else {
            return;
        };
        let (cols, rows) = self.estimate_grid(window);
        let Some(pos) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        let mut tab = self.tabs.remove(pos);
        tab.screen = TerminalScreen::new(cols, rows);
        self.spawn_into_tab(&mut tab, cols, rows, window, cx);
        self.tabs.insert(pos, tab);
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn write_to_active(&mut self, data: &[u8], cx: &mut Context<Self>) {
        if let Some(tab) = self.active_tab_mut() {
            tab.scroll_offset = 0;
            if let Some(session) = &tab.session
                && let Err(error) = session.write_input(data)
            {
                tab.error = Some(error);
            }
            cx.notify();
        }
    }

    fn copy_active(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_tab_ref() {
            let text = wsldesktop_core::diagnostic::redact_text(&tab.screen.plain_text());
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            window.push_notification(Notification::success(tr!("common.copied")), cx);
        }
    }

    fn cycle_tab(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() < 2 {
            return;
        }
        let current = self
            .active_tab
            .and_then(|id| self.tabs.iter().position(|tab| tab.id == id))
            .unwrap_or(0);
        let next = if forward {
            (current + 1) % self.tabs.len()
        } else {
            (current + self.tabs.len() - 1) % self.tabs.len()
        };
        self.active_tab = Some(self.tabs[next].id);
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn paste_to_active(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .filter(|text| !text.is_empty())
        {
            let normalized = text.replace("\r\n", "\r").replace('\n', "\r");
            self.write_to_active(normalized.as_bytes(), cx);
        }
    }

    fn clear_active(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_tab_mut() {
            tab.screen.clear();
            tab.scroll_offset = 0;
            cx.notify();
        }
    }

    fn resize_active_if_needed(&mut self, window: &Window) {
        let (cols, rows) = self.estimate_grid(window);
        for tab in &mut self.tabs {
            if tab.screen.cols() != usize::from(cols) || tab.screen.rows() != usize::from(rows) {
                tab.screen.resize(cols, rows);
                if let Some(session) = &tab.session {
                    let _ = session.resize(cols, rows);
                }
            }
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let stroke = &event.keystroke;
        let ctrl = stroke.modifiers.control;
        let shift = stroke.modifiers.shift;
        let alt = stroke.modifiers.alt;

        // Allow global shell shortcuts (Command Palette & Terminal Toggle) to bubble up.
        if (ctrl && shift && stroke.key.eq_ignore_ascii_case("p"))
            || (ctrl
                && !shift
                && !alt
                && (stroke.key == "`" || stroke.key.eq_ignore_ascii_case("j")))
        {
            return;
        }

        if ctrl && stroke.key == "tab" {
            self.cycle_tab(!shift, window, cx);
            cx.stop_propagation();
            return;
        }

        if ctrl && shift {
            if stroke.key.eq_ignore_ascii_case("c") {
                self.copy_active(window, cx);
                cx.stop_propagation();
                return;
            }
            if stroke.key.eq_ignore_ascii_case("v") {
                self.paste_to_active(cx);
                cx.stop_propagation();
                return;
            }
            if stroke.key.eq_ignore_ascii_case("w") {
                if let Some(id) = self.active_tab {
                    self.close_tab(id, cx);
                }
                cx.stop_propagation();
                return;
            }
        }

        if shift && !ctrl && !alt && matches!(stroke.key.as_str(), "pageup" | "pagedown") {
            if let Some(tab) = self.active_tab_mut() {
                let page = tab.screen.rows().saturating_sub(2).max(1);
                let max_scroll = tab.screen.scrollback_len();
                if stroke.key == "pageup" {
                    tab.scroll_offset = (tab.scroll_offset + page).min(max_scroll);
                } else {
                    tab.scroll_offset = tab.scroll_offset.saturating_sub(page);
                }
                cx.notify();
            }
            cx.stop_propagation();
            return;
        }

        let bytes: Option<Vec<u8>> = if ctrl && !alt && stroke.key.len() == 1 {
            let ch = stroke
                .key
                .chars()
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            if ch.is_ascii_lowercase() {
                Some(vec![(ch as u8) - b'a' + 1])
            } else {
                None
            }
        } else if alt && !ctrl {
            match stroke.key.as_str() {
                "backspace" => Some(vec![0x1b, 0x7f]),
                "left" => Some(b"\x1bb".to_vec()),
                "right" => Some(b"\x1bf".to_vec()),
                key if key.len() == 1 && key.is_ascii() => {
                    let mut seq = vec![0x1b];
                    seq.extend_from_slice(key.as_bytes());
                    Some(seq)
                }
                _ => None,
            }
        } else {
            match stroke.key.as_str() {
                "enter" => Some(b"\r".to_vec()),
                "backspace" => Some(vec![0x7f]),
                "tab" => Some(b"\t".to_vec()),
                "escape" => Some(vec![0x1b]),
                "up" => Some(b"\x1b[A".to_vec()),
                "down" => Some(b"\x1b[B".to_vec()),
                "right" => Some(b"\x1b[C".to_vec()),
                "left" => Some(b"\x1b[D".to_vec()),
                "home" => Some(b"\x1b[H".to_vec()),
                "end" => Some(b"\x1b[F".to_vec()),
                "delete" => Some(b"\x1b[3~".to_vec()),
                "pageup" => Some(b"\x1b[5~".to_vec()),
                "pagedown" => Some(b"\x1b[6~".to_vec()),
                _ => stroke
                    .key_char
                    .as_ref()
                    .filter(|text| !text.is_empty())
                    .map(|text| text.as_bytes().to_vec()),
            }
        };

        if let Some(bytes) = bytes {
            self.write_to_active(&bytes, cx);
            cx.stop_propagation();
        }
    }

    fn on_scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab_mut() else {
            return;
        };
        let max_scroll = tab.screen.scrollback_len();
        let delta_lines = scroll_delta_lines(event.delta, tab.screen.rows());
        if delta_lines > 0 {
            tab.scroll_offset = (tab.scroll_offset + delta_lines as usize).min(max_scroll);
        } else if delta_lines < 0 {
            tab.scroll_offset = tab.scroll_offset.saturating_sub((-delta_lines) as usize);
        }
        cx.notify();
    }
}

impl Render for IntegratedTerminalDock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.is_visible() {
            return div().into_any_element();
        }
        self.resize_active_if_needed(window);

        let height = if self.expanded {
            (window.viewport_size().height * 0.56).max(window.rem_size() * 16.)
        } else {
            (window.viewport_size().height * 0.36)
                .clamp(window.rem_size() * 13., window.rem_size() * 22.)
        };
        let focused = self.focus.is_focused(window);
        let theme = cx.theme();
        let surface_bg = if theme.is_dark() {
            theme.background
        } else {
            rgba(0x1b1a21ff).into()
        };
        let default_fg: Hsla = if theme.is_dark() {
            theme.foreground
        } else {
            rgba(0xf0eff4ff).into()
        };
        let cursor_bg = theme.primary;
        let active_id = self.active_tab;

        let icon_btn = |id: &'static str, icon: IconName, tip: String| {
            Button::new(id)
                .ghost()
                .xsmall()
                .icon(icon)
                .tooltip(tip.clone())
                .accessibility_label(tip)
        };
        let expand_tip = tr!(if self.expanded {
            "shell.terminal_restore"
        } else {
            "shell.terminal_expand"
        });
        let tab_bar = h_flex()
            .id("integrated-terminal-tabs")
            .w_full()
            .px_2()
            .py_1()
            .gap_1()
            .items_center()
            .justify_between()
            .bg(theme.group_box)
            .border_b_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_1()
                    .overflow_hidden()
                    .children(self.tabs.iter().map(|tab| {
                        let id = tab.id;
                        let is_active = Some(id) == active_id;
                        let running = tab.exited.is_none() && tab.error.is_none();
                        let tab_bg = if is_active {
                            theme.background
                        } else {
                            theme.group_box
                        };
                        let hover_bg = theme.secondary_hover;
                        h_flex()
                            .id(("terminal-tab", id))
                            .items_center()
                            .gap_1p5()
                            .px_2()
                            .py_0p5()
                            .rounded(theme.radius)
                            .border_1()
                            .border_color(if is_active {
                                theme.border
                            } else {
                                theme.group_box
                            })
                            .bg(tab_bg)
                            .hover(move |style| style.bg(if is_active { tab_bg } else { hover_bg }))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    this.active_tab = Some(id);
                                    this.focus.focus(window, cx);
                                    cx.notify();
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Middle,
                                cx.listener(move |this, _, _, cx| {
                                    this.close_tab(id, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child(status_dot(
                                if running {
                                    StatusTone::Success
                                } else {
                                    StatusTone::Muted
                                },
                                cx,
                            ))
                            .child(
                                div()
                                    .max_w(gpui_kit::rems(12.))
                                    .text_xs()
                                    .font_medium()
                                    .text_color(if is_active {
                                        theme.foreground
                                    } else {
                                        theme.muted_foreground
                                    })
                                    .truncate()
                                    .child(tab.title().to_owned()),
                            )
                            .child(
                                div()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .child(
                                        Button::new(("terminal-tab-close", id))
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::Close)
                                            .accessibility_label(tr!("shell.terminal_close_tab"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.close_tab(id, cx);
                                            })),
                                    ),
                            )
                    }))
                    .child({
                        let snapshot = self.wsl_store.read(cx).snapshot();
                        let distros: Vec<String> = if snapshot.environment == WslEnvironment::Ready
                        {
                            snapshot
                                .distros
                                .iter()
                                .filter(|distro| command_available(distro, DistroCommand::Terminal))
                                .map(|distro| distro.name.clone())
                                .collect()
                        } else {
                            Vec::new()
                        };
                        let weak = cx.entity().downgrade();
                        icon_btn("terminal-new", IconName::Plus, tr!("shell.terminal_new"))
                            .disabled(distros.is_empty())
                            .dropdown_menu(move |mut menu, _, _| {
                                for name in &distros {
                                    let weak = weak.clone();
                                    let target = TerminalTarget::WslDistro(name.clone());
                                    menu = menu.item(PopupMenuItem::new(name.clone()).on_click(
                                        move |_, window, cx| {
                                            let _ = weak.update(cx, |this, cx| {
                                                this.open(target.clone(), window, cx)
                                            });
                                        },
                                    ));
                                }
                                menu
                            })
                    }),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .flex_shrink_0()
                    .child(
                        icon_btn("terminal-copy", IconName::Copy, tr!("common.copy")).on_click(
                            cx.listener(|this, _, window, cx| this.copy_active(window, cx)),
                        ),
                    )
                    .child(
                        icon_btn(
                            "terminal-paste",
                            IconName::Clipboard,
                            tr!("shell.terminal_paste"),
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.paste_to_active(cx))),
                    )
                    .child(
                        icon_btn("terminal-clear", IconName::Trash, tr!("common.clear"))
                            .on_click(cx.listener(|this, _, _, cx| this.clear_active(cx))),
                    )
                    .child(
                        icon_btn(
                            "terminal-restart",
                            IconName::RefreshCw,
                            tr!("shell.terminal_restart"),
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.restart_active(window, cx);
                        })),
                    )
                    .child(
                        icon_btn(
                            "terminal-expand",
                            if self.expanded {
                                IconName::Minimize2
                            } else {
                                IconName::Maximize2
                            },
                            expand_tip,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.expanded = !this.expanded;
                            this.resize_active_if_needed(window);
                            cx.notify();
                        })),
                    )
                    .child(
                        icon_btn(
                            "terminal-hide",
                            IconName::ChevronDown,
                            tr!("shell.terminal_hide"),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.visible = false;
                            cx.notify();
                        })),
                    ),
            );

        let body = if let Some(tab) = self.active_tab_ref() {
            let total = tab.screen.total_lines();
            let rows = tab.screen.rows();
            let end = total.saturating_sub(tab.scroll_offset);
            let start = end.saturating_sub(rows);
            let (cursor_row, cursor_col) = tab.screen.cursor();
            let cursor_abs_line = total.saturating_sub(rows) + cursor_row;
            let show_cursor =
                tab.scroll_offset == 0 && tab.exited.is_none() && tab.screen.cursor_visible();
            let line_height = theme.font_size * 1.25;
            let mono = theme.mono_font_family.clone();

            let mut rendered_lines = Vec::with_capacity(rows);
            for line_ix in start..end {
                let mut line = h_flex()
                    .h(line_height)
                    .items_center()
                    .font_family(mono.clone())
                    .text_xs()
                    .whitespace_nowrap();
                if show_cursor && line_ix == cursor_abs_line {
                    let cells = tab.screen.line_cells(line_ix).unwrap_or(&[]);
                    let mut last_non_blank = cells.len();
                    while last_non_blank > cursor_col + 1
                        && cells[last_non_blank - 1].ch == ' '
                        && cells[last_non_blank - 1].style.bg == TerminalColor::Default
                    {
                        last_non_blank -= 1;
                    }
                    let limit = last_non_blank.max((cursor_col + 1).min(cells.len()));
                    for (col_ix, cell) in cells.iter().take(limit).enumerate() {
                        let (fg, bg) = resolve_pair(cell.style, default_fg, surface_bg);
                        let is_cursor = col_ix == cursor_col;
                        let mut ch_el = div()
                            .text_color(if is_cursor && focused { surface_bg } else { fg })
                            .when(cell.style.bold, |el| el.font_semibold())
                            .child(cell.ch.to_string());
                        if is_cursor {
                            ch_el = if focused {
                                ch_el.bg(cursor_bg)
                            } else {
                                ch_el.border_1().border_color(cursor_bg)
                            };
                        } else if let Some(bg) = bg {
                            ch_el = ch_el.bg(bg);
                        }
                        line = line.child(ch_el);
                    }
                } else {
                    let spans = tab.screen.line_spans(line_ix);
                    if spans.is_empty() {
                        line = line.child(div().w_2());
                    } else {
                        for span in spans {
                            let (fg, bg) = resolve_pair(span.style, default_fg, surface_bg);
                            line = line.child(
                                div()
                                    .text_color(fg)
                                    .when_some(bg, |el, bg| el.bg(bg))
                                    .when(span.style.bold, |el| el.font_semibold())
                                    .child(span.text),
                            );
                        }
                    }
                }
                rendered_lines.push(line.into_any_element());
            }

            let status_note = if let Some(error) = &tab.error {
                Some((StatusTone::Danger, wsldesktop_ui::error::render(error)))
            } else {
                tab.exited.map(|code| {
                    (
                        StatusTone::Warning,
                        match code {
                            Some(code) => tr!("shell.terminal_exited", code = code),
                            None => tr!("shell.terminal_exited_unknown"),
                        },
                    )
                })
            };

            let active_tab_id = tab.id;
            let scrolled_up = tab.scroll_offset > 0;
            v_flex()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .bg(surface_bg)
                .px_3()
                .py_2()
                .overflow_hidden()
                .when_some(status_note, |el, (tone, msg)| {
                    el.child(
                        h_flex()
                            .pb_1()
                            .gap_2()
                            .items_center()
                            .text_xs()
                            .text_color(tone.color(cx))
                            .child(Icon::new(IconName::Info).xsmall())
                            .child(div().flex_1().min_w_0().truncate().child(msg))
                            .child(
                                Button::new("terminal-banner-restart")
                                    .outline()
                                    .xsmall()
                                    .icon(IconName::RefreshCw)
                                    .label(tr!("shell.terminal_restart"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.restart_active(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("terminal-banner-close")
                                    .ghost()
                                    .xsmall()
                                    .label(tr!("common.close"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.close_tab(active_tab_id, cx);
                                    })),
                            ),
                    )
                })
                .child(
                    v_flex()
                        .id("integrated-terminal-screen")
                        .test_support()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .overflow_hidden()
                        .children(rendered_lines),
                )
                .when(scrolled_up, |el| {
                    el.child(
                        div().absolute().bottom_2().right_3().child(
                            Button::new("terminal-jump-bottom")
                                .primary()
                                .xsmall()
                                .icon(IconName::ArrowDown)
                                .label(tr!("shell.terminal_jump_bottom"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(tab) = this.active_tab_mut() {
                                        tab.scroll_offset = 0;
                                        cx.notify();
                                    }
                                })),
                        ),
                    )
                })
                .into_any_element()
        } else {
            div().into_any_element()
        };

        v_flex()
            .id("integrated-terminal-panel")
            .test_support()
            .w_full()
            .h(height)
            .flex_shrink_0()
            .border_t_1()
            .border_color(if focused { theme.ring } else { theme.border })
            .bg(surface_bg)
            .track_focus(&self.focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.focus.focus(window, cx);
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(Self::on_key_down))
            .on_scroll(cx.listener(Self::on_scroll))
            .child(tab_bar)
            .child(body)
            .into_any_element()
    }
}

fn target_title(target: &TerminalTarget) -> String {
    match target {
        TerminalTarget::DefaultWsl => "WSL".into(),
        TerminalTarget::WslDistro(name) => name.clone(),
        TerminalTarget::WslcSession(session) => format!("{session} (Shell)"),
        TerminalTarget::WslcContainer { id, .. } => {
            let short = if id.len() > 12 {
                &id[..12]
            } else {
                id.as_str()
            };
            format!("container:{short}")
        }
        TerminalTarget::WslcRun { options, .. } => {
            if options.name.is_empty() {
                options.image.clone()
            } else {
                options.name.clone()
            }
        }
    }
}

fn resolve_pair(
    style: wsldesktop_core::terminal_screen::TerminalStyle,
    default_fg: Hsla,
    surface_bg: Hsla,
) -> (Hsla, Option<Hsla>) {
    let fg = resolve_color(style.fg, default_fg, true);
    let bg = resolve_optional_bg(style.bg);
    if style.inverse {
        (bg.unwrap_or(surface_bg), Some(fg))
    } else {
        (fg, bg)
    }
}

fn resolve_optional_bg(color: TerminalColor) -> Option<Hsla> {
    match color {
        TerminalColor::Default => None,
        other => Some(resolve_color(other, rgba(0x1b1a21ff).into(), false)),
    }
}

fn resolve_color(color: TerminalColor, default: Hsla, _is_fg: bool) -> Hsla {
    match color {
        TerminalColor::Default => default,
        TerminalColor::Rgb(r, g, b) => {
            let packed =
                ((u32::from(r)) << 24) | ((u32::from(g)) << 16) | ((u32::from(b)) << 8) | 0xff;
            rgba(packed).into()
        }
        TerminalColor::Indexed(ix) => ansi_256_color(ix),
    }
}

fn ansi_256_color(ix: u8) -> Hsla {
    const ANSI_16: [u32; 16] = [
        0x1d2026ff, 0xe06c75ff, 0x98c379ff, 0xe5c07bff, 0x61afefff, 0xc678ddff, 0x56b6c2ff,
        0xdcdcdcff, 0x5c6370ff, 0xf28b93ff, 0xb5e890ff, 0xffd68aff, 0x82c4ffff, 0xd999eeff,
        0x78d4e0ff, 0xffffffff,
    ];
    if ix < 16 {
        return rgba(ANSI_16[ix as usize]).into();
    }
    if ix < 232 {
        let n = ix - 16;
        let r = n / 36;
        let g = (n % 36) / 6;
        let b = n % 6;
        let to_channel = |v: u8| if v == 0 { 0u32 } else { u32::from(v) * 40 + 55 };
        let packed = (to_channel(r) << 24) | (to_channel(g) << 16) | (to_channel(b) << 8) | 0xff;
        return rgba(packed).into();
    }
    let gray = u32::from(ix - 232) * 10 + 8;
    rgba((gray << 24) | (gray << 16) | (gray << 8) | 0xff).into()
}

fn scroll_delta_lines(delta: ScrollDelta, viewport_rows: usize) -> i32 {
    match delta {
        ScrollDelta::Lines(point) => (point.y * 3.).round() as i32,
        ScrollDelta::Pixels(point) => (f32::from(point.y) / 16.).round() as i32,
        ScrollDelta::Pages(point) => (point.y * viewport_rows.max(1) as f32).round() as i32,
    }
}

#[cfg(test)]
mod tests {
    use super::scroll_delta_lines;
    use gpui_kit::{ScrollDelta, point, px};

    #[test]
    fn scroll_delta_converts_lines_pixels_and_pages() {
        assert_eq!(scroll_delta_lines(ScrollDelta::Lines(point(0., 2.)), 24), 6);
        assert_eq!(
            scroll_delta_lines(ScrollDelta::Pixels(point(px(0.), px(-48.))), 24),
            -3
        );
        assert_eq!(
            scroll_delta_lines(ScrollDelta::Pages(point(0., 1.5)), 24),
            36
        );
        assert_eq!(
            scroll_delta_lines(ScrollDelta::Pages(point(0., -1.)), 0),
            -1
        );
    }
}
