use gpui_kit::{
    App, BoxShadow, Div, ElementId, Hsla, Image, IntoElement, ObjectFit, ParentElement,
    ScrollHandle, Styled,
    assets::IconName,
    base::TestSupportExt,
    component::{
        ActiveTheme, Icon, Sizable, StyledExt, WindowExt,
        button::{Button, ButtonVariants},
        h_flex,
        scroll::ScrollableElement,
        v_flex,
    },
    div, img, linear_color_stop, linear_gradient, point,
    prelude::*,
    px, relative,
};
use std::sync::Arc;
use wsldesktop_core::error::DomainError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusTone {
    Success,
    Warning,
    Danger,
    Info,
    Primary,
    Muted,
}

impl StatusTone {
    pub fn color(self, cx: &App) -> Hsla {
        let theme = cx.theme();
        match self {
            Self::Success => theme.success,
            Self::Warning => theme.warning,
            Self::Danger => theme.danger,
            Self::Info => theme.info,
            Self::Primary => theme.primary,
            Self::Muted => theme.muted_foreground,
        }
    }
}

pub fn tactile_panel_shadows(cx: &App) -> Vec<BoxShadow> {
    let theme = cx.theme();
    let (rim_alpha, shade_alpha, drop_alpha) = if theme.is_dark() {
        (0.14, 0.30, 0.46)
    } else {
        (0.88, 0.18, 0.12)
    };
    vec![
        BoxShadow {
            color: theme.popover.opacity(rim_alpha),
            offset: point(px(0.), px(1.5)),
            blur_radius: px(4.),
            spread_radius: px(0.),
            inset: true,
        },
        BoxShadow {
            color: theme.border.opacity(shade_alpha),
            offset: point(px(0.), px(-1.)),
            blur_radius: px(2.5),
            spread_radius: px(0.),
            inset: true,
        },
        BoxShadow {
            color: theme.overlay.opacity(drop_alpha),
            offset: point(px(0.), px(6.)),
            blur_radius: px(18.),
            spread_radius: px(-4.),
            inset: false,
        },
        BoxShadow {
            color: theme.overlay.opacity(drop_alpha * 0.65),
            offset: point(px(0.), px(1.5)),
            blur_radius: px(4.),
            spread_radius: px(0.),
            inset: false,
        },
    ]
}

fn tactile_groove_shadows(cx: &App) -> Vec<BoxShadow> {
    let theme = cx.theme();
    let alpha = if theme.is_dark() { 0.46 } else { 0.16 };
    vec![
        BoxShadow {
            color: theme.overlay.opacity(alpha),
            offset: point(px(0.), px(1.)),
            blur_radius: px(2.5),
            spread_radius: px(0.),
            inset: true,
        },
        BoxShadow {
            color: theme
                .popover
                .opacity(if theme.is_dark() { 0.12 } else { 0.72 }),
            offset: point(px(0.), px(-1.)),
            blur_radius: px(1.5),
            spread_radius: px(0.),
            inset: true,
        },
    ]
}

fn tactile_bead_shadows(color: Hsla, cx: &App) -> Vec<BoxShadow> {
    let theme = cx.theme();
    vec![
        BoxShadow {
            color: theme
                .popover
                .opacity(if theme.is_dark() { 0.55 } else { 0.78 }),
            offset: point(px(0.), px(1.)),
            blur_radius: px(1.5),
            spread_radius: px(0.),
            inset: true,
        },
        BoxShadow {
            color: color.opacity(if theme.is_dark() { 0.48 } else { 0.36 }),
            offset: point(px(0.), px(0.)),
            blur_radius: px(6.),
            spread_radius: px(0.),
            inset: false,
        },
        BoxShadow {
            color: color.opacity(0.24),
            offset: point(px(0.), px(1.5)),
            blur_radius: px(3.),
            spread_radius: px(0.),
            inset: false,
        },
    ]
}

pub fn bubble_sheen_panel<I: Into<ElementId>>(
    id: I,
    cx: &App,
) -> impl IntoElement + ParentElement + Styled + gpui_kit::StatefulInteractiveElement + use<I> {
    let theme = cx.theme();
    let top_tint = theme
        .popover
        .opacity(if theme.is_dark() { 0.10 } else { 0.55 });
    let bottom_tint = theme
        .progress_bar
        .opacity(if theme.is_dark() { 0.09 } else { 0.06 });
    let rim_left = theme
        .popover
        .opacity(if theme.is_dark() { 0.14 } else { 0.75 });
    let rim_right = theme
        .progress_bar
        .opacity(if theme.is_dark() { 0.90 } else { 0.85 });
    v_flex()
        .id(id.into())
        .test_support()
        .relative()
        .overflow_hidden()
        .bg(theme.group_box)
        .border_1()
        .border_color(theme.border)
        .rounded(theme.radius_lg)
        .shadow(tactile_panel_shadows(cx))
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(theme.radius_lg)
                .bg(linear_gradient(
                    135.,
                    linear_color_stop(top_tint, 0.),
                    linear_color_stop(bottom_tint, 1.),
                )),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h_0p5()
                .bg(linear_gradient(
                    90.,
                    linear_color_stop(rim_left, 0.),
                    linear_color_stop(rim_right, 1.),
                )),
        )
}

pub fn quiet_panel<I: Into<ElementId>>(
    id: I,
    cx: &App,
) -> impl IntoElement + ParentElement + Styled + use<I> {
    v_flex()
        .id(id.into())
        .test_support()
        .bg(cx.theme().group_box)
        .border_1()
        .border_color(cx.theme().border)
        .rounded(cx.theme().radius_lg)
}

pub fn brand_emblem(logo: Arc<Image>) -> Div {
    div()
        .size_6()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .child(img(logo).size_full().object_fit(ObjectFit::Contain))
}

pub fn status_dot(tone: StatusTone, cx: &App) -> Div {
    let color = tone.color(cx);
    div()
        .size_2()
        .flex_shrink_0()
        .rounded_full()
        .bg(color)
        .shadow(tactile_bead_shadows(color, cx))
}

pub fn status_indicator(
    tone: StatusTone,
    label: impl Into<gpui_kit::SharedString>,
    cx: &App,
) -> Div {
    h_flex()
        .items_center()
        .gap_1p5()
        .flex_shrink_0()
        .child(status_dot(tone, cx))
        .child(
            div()
                .text_xs()
                .font_medium()
                .text_color(if tone == StatusTone::Muted {
                    cx.theme().muted_foreground
                } else {
                    cx.theme().foreground
                })
                .child(label.into()),
        )
}

pub fn status_pill<I: Into<ElementId>, S: Into<gpui_kit::SharedString>>(
    id: I,
    tone: StatusTone,
    label: S,
    cx: &App,
) -> impl IntoElement + ParentElement + Styled + use<I, S> {
    status_pill_button(id, tone, label, false, cx).test_support()
}

pub fn status_pill_button<I: Into<ElementId>, S: Into<gpui_kit::SharedString>>(
    id: I,
    tone: StatusTone,
    label: S,
    selected: bool,
    cx: &App,
) -> gpui_kit::Stateful<Div> {
    let theme = cx.theme();
    let hover_bg = theme.secondary_hover;
    let active_bg = theme.secondary_active;
    let selected_bg = theme
        .primary
        .opacity(if theme.is_dark() { 0.22 } else { 0.12 });
    let selected_border = theme.primary.opacity(0.65);
    h_flex()
        .id(id.into())
        .items_center()
        .gap_1p5()
        .px_2p5()
        .py_0p5()
        .rounded_full()
        .bg(if selected {
            selected_bg
        } else {
            theme.group_box
        })
        .border_1()
        .border_color(if selected {
            selected_border
        } else {
            theme.border
        })
        .hover(move |style| style.bg(if selected { selected_bg } else { hover_bg }))
        .active(move |style| style.bg(active_bg))
        .on_mouse_down(gpui_kit::MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .shadow(vec![
            BoxShadow {
                color: theme
                    .popover
                    .opacity(if theme.is_dark() { 0.14 } else { 0.7 }),
                offset: point(px(0.), px(1.)),
                blur_radius: px(1.5),
                spread_radius: px(0.),
                inset: true,
            },
            BoxShadow {
                color: theme
                    .overlay
                    .opacity(if theme.is_dark() { 0.38 } else { 0.12 }),
                offset: point(px(0.), px(1.5)),
                blur_radius: px(3.),
                spread_radius: px(0.),
                inset: false,
            },
        ])
        .flex_shrink_0()
        .child(status_dot(tone, cx))
        .child(
            div()
                .text_xs()
                .font_medium()
                .text_color(theme.foreground)
                .child(label.into()),
        )
}

pub fn capacity_meter(ratio: Option<f32>, tone: StatusTone, cx: &App) -> Div {
    let theme = cx.theme();
    let fraction = ratio.map(|value| {
        let clamped = value.clamp(0.0, 1.0);
        if clamped > 0.0 && clamped < 0.03 {
            0.03
        } else {
            clamped
        }
    });
    let fill_start = match tone {
        StatusTone::Primary => theme.progress_bar,
        other => other.color(cx),
    };
    let fill_end = match tone {
        StatusTone::Primary => theme.button_primary_hover,
        StatusTone::Success => theme.progress_bar,
        other => other.color(cx),
    };
    div()
        .w_full()
        .h_1p5()
        .rounded_full()
        .bg(theme.muted)
        .shadow(tactile_groove_shadows(cx))
        .overflow_hidden()
        .when_some(fraction, |track, fraction| {
            track.child(
                div()
                    .h_full()
                    .w(relative(fraction))
                    .rounded_full()
                    .bg(linear_gradient(
                        90.,
                        linear_color_stop(fill_start, 0.),
                        linear_color_stop(fill_end, 1.),
                    ))
                    .shadow(vec![BoxShadow {
                        color: theme.popover.opacity(0.55),
                        offset: point(px(0.), px(1.)),
                        blur_radius: px(1.),
                        spread_radius: px(0.),
                        inset: true,
                    }]),
            )
        })
}

pub fn surface_panel<I: Into<ElementId>>(
    id: I,
    cx: &App,
) -> impl IntoElement + ParentElement + Styled + use<I> {
    v_flex()
        .id(id.into())
        .test_support()
        .bg(cx.theme().group_box)
        .border_1()
        .border_color(cx.theme().border)
        .rounded(cx.theme().radius_lg)
        .shadow(tactile_panel_shadows(cx))
}

pub fn section_panel<I: Into<ElementId>, S: Into<gpui_kit::SharedString>>(
    id: I,
    title: S,
    cx: &App,
) -> impl IntoElement + ParentElement + Styled + use<I, S> {
    surface_panel(id, cx).p_4().gap_3().child(
        div()
            .text_sm()
            .font_semibold()
            .text_color(cx.theme().foreground)
            .child(title.into()),
    )
}

pub fn metadata_chip(label: impl Into<gpui_kit::SharedString>, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .px_2()
        .py_0p5()
        .rounded_full()
        .bg(theme.muted)
        .border_1()
        .border_color(theme.border.opacity(0.7))
        .text_xs()
        .font_medium()
        .text_color(theme.muted_foreground)
        .flex_shrink_0()
        .child(label.into())
}

pub fn semantic_tag(tone: StatusTone, label: impl Into<gpui_kit::SharedString>, cx: &App) -> Div {
    let theme = cx.theme();
    let color = tone.color(cx);
    let bg_alpha = if theme.is_dark() { 0.18 } else { 0.11 };
    let border_alpha = if theme.is_dark() { 0.40 } else { 0.30 };
    div()
        .px_1p5()
        .py_0p5()
        .rounded_full()
        .bg(if tone == StatusTone::Muted {
            theme.muted
        } else {
            color.opacity(bg_alpha)
        })
        .border_1()
        .border_color(if tone == StatusTone::Muted {
            theme.border.opacity(0.7)
        } else {
            color.opacity(border_alpha)
        })
        .text_xs()
        .font_medium()
        .text_color(if tone == StatusTone::Muted {
            theme.muted_foreground
        } else {
            color
        })
        .flex_shrink_0()
        .child(label.into())
}

pub fn disclosure_button(
    id: impl Into<ElementId>,
    title: impl Into<gpui_kit::SharedString>,
    description: Option<gpui_kit::SharedString>,
    badge: Option<(StatusTone, gpui_kit::SharedString)>,
    secondary_badge: Option<gpui_kit::SharedString>,
    expanded: bool,
    cx: &App,
) -> Button {
    let title: gpui_kit::SharedString = title.into();
    let theme = cx.theme();
    Button::new(id)
        .ghost()
        .w_full()
        .h_auto()
        .px_3()
        .py_2()
        .rounded(theme.radius)
        .border_1()
        .border_color(if expanded {
            theme.border
        } else {
            theme.border.opacity(0.7)
        })
        .bg(if expanded {
            theme
                .background
                .opacity(if theme.is_dark() { 0.7 } else { 0.85 })
        } else {
            theme
                .muted
                .opacity(if theme.is_dark() { 0.35 } else { 0.45 })
        })
        .aria_expanded(expanded)
        .accessibility_label(title.clone())
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap_2()
                        .child(
                            Icon::new(if expanded {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .xsmall()
                            .text_color(theme.muted_foreground),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_0p5()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_semibold()
                                        .text_color(theme.foreground)
                                        .truncate()
                                        .child(title),
                                )
                                .when_some(description, |col, description| {
                                    col.child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .truncate()
                                            .child(description),
                                    )
                                }),
                        ),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .flex_shrink_0()
                        .when_some(badge, |row, (tone, label)| {
                            row.child(semantic_tag(tone, label, cx))
                        })
                        .when_some(secondary_badge, |row, label| {
                            row.child(metadata_chip(label, cx))
                        }),
                ),
        )
}

pub fn kbd_hint(label: impl Into<gpui_kit::SharedString>, cx: &App) -> Div {
    div()
        .px_1p5()
        .py_0p5()
        .rounded(cx.theme().radius)
        .bg(cx.theme().muted)
        .border_1()
        .border_color(cx.theme().border)
        .font_family(cx.theme().mono_font_family.clone())
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .flex_shrink_0()
        .child(label.into())
}

pub fn empty_state<
    I: Into<ElementId>,
    S1: Into<gpui_kit::SharedString>,
    S2: Into<gpui_kit::SharedString>,
>(
    id: I,
    icon: IconName,
    title: S1,
    body: S2,
    cx: &App,
) -> impl IntoElement + ParentElement + Styled + use<I, S1, S2> {
    let theme = cx.theme();
    surface_panel(id, cx).w_full().p_6().gap_3().child(
        h_flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .size_10()
                    .rounded_full()
                    .bg(linear_gradient(
                        135.,
                        linear_color_stop(
                            theme
                                .popover
                                .opacity(if theme.is_dark() { 0.35 } else { 0.90 }),
                            0.,
                        ),
                        linear_color_stop(theme.progress_bar.opacity(0.24), 1.),
                    ))
                    .border_1()
                    .border_color(theme.border)
                    .shadow(tactile_bead_shadows(theme.progress_bar, cx))
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .child(Icon::new(icon).small().text_color(theme.foreground)),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        div()
                            .text_base()
                            .font_semibold()
                            .text_color(theme.foreground)
                            .child(title.into()),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(body.into()),
                    ),
            ),
    )
}

pub fn ratio_u64(used: u64, total: u64) -> Option<f32> {
    if total == 0 {
        None
    } else {
        Some((used as f64 / total as f64) as f32)
    }
}

pub fn usage_tone(ratio: Option<f32>) -> StatusTone {
    match ratio {
        Some(value) if value >= 0.9 => StatusTone::Danger,
        Some(value) if value >= 0.78 => StatusTone::Warning,
        _ => StatusTone::Primary,
    }
}

pub fn metric_pair(
    id: impl Into<ElementId>,
    label: impl Into<gpui_kit::SharedString>,
    value: impl Into<gpui_kit::SharedString>,
    cx: &App,
) -> Div {
    let value: gpui_kit::SharedString = value.into();
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .truncate()
                .child(label.into()),
        )
        .child(
            div()
                .id(id.into())
                .test_support()
                .aria_label(value.clone())
                .text_xs()
                .font_medium()
                .font_family(cx.theme().mono_font_family.clone())
                .text_color(cx.theme().foreground)
                .flex_shrink_0()
                .child(value),
        )
}

pub fn dialog_actions(cx: &App) -> Div {
    h_flex()
        .w_full()
        .items_center()
        .justify_end()
        .gap_2()
        .pt_3()
        .border_t_1()
        .border_color(cx.theme().border)
}

pub fn dialog_lead_icon(icon: IconName, tone: StatusTone, cx: &App) -> Div {
    let theme = cx.theme();
    let color = tone.color(cx);
    let bg_alpha = if theme.is_dark() { 0.18 } else { 0.11 };
    let border_alpha = if theme.is_dark() { 0.36 } else { 0.26 };
    div()
        .size_9()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .rounded(theme.radius_lg)
        .bg(if tone == StatusTone::Muted {
            theme.muted
        } else {
            color.opacity(bg_alpha)
        })
        .border_1()
        .border_color(if tone == StatusTone::Muted {
            theme.border
        } else {
            color.opacity(border_alpha)
        })
        .child(Icon::new(icon).small().text_color(color))
}

pub fn form_section<I: Into<ElementId>, S: Into<gpui_kit::SharedString>>(
    id: I,
    title: S,
    cx: &App,
) -> impl IntoElement + ParentElement + Styled + use<I, S> {
    v_flex()
        .id(id.into())
        .test_support()
        .w_full()
        .p_3()
        .gap_2()
        .bg(cx.theme().background)
        .border_1()
        .border_color(cx.theme().border)
        .rounded(cx.theme().radius)
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(cx.theme().muted_foreground)
                .child(title.into()),
        )
}

pub fn muted_xs(text: impl Into<gpui_kit::SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

pub fn muted_sm(text: impl Into<gpui_kit::SharedString>, cx: &App) -> Div {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

pub fn heading_sm(text: impl Into<gpui_kit::SharedString>, cx: &App) -> Div {
    div()
        .text_sm()
        .font_semibold()
        .text_color(cx.theme().foreground)
        .child(text.into())
}

pub fn danger_text(text: impl Into<gpui_kit::SharedString>, cx: &App) -> Div {
    div()
        .text_sm()
        .text_color(cx.theme().danger)
        .child(text.into())
}

pub fn warning_text(text: impl Into<gpui_kit::SharedString>, cx: &App) -> Div {
    div()
        .text_sm()
        .text_color(cx.theme().warning)
        .child(text.into())
}

pub fn error_text(error: &DomainError, cx: &App) -> Div {
    danger_text(crate::error::render(error), cx)
}

pub fn dialog_notice(
    icon: IconName,
    tone: StatusTone,
    body: impl Into<gpui_kit::SharedString>,
    hint: Option<gpui_kit::SharedString>,
    cx: &App,
) -> Div {
    h_flex()
        .items_start()
        .gap_3()
        .child(dialog_lead_icon(icon, tone, cx))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1p5()
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().foreground)
                        .child(body.into()),
                )
                .when_some(hint, |col, hint| col.child(muted_xs(hint, cx))),
        )
}

pub fn cancel_dialog_button(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .label(crate::tr!("common.cancel"))
        .on_click(|_, window, cx| window.close_dialog(cx))
}

pub fn scroll_pane<I: Into<ElementId>>(
    id: I,
    scroll: &ScrollHandle,
) -> impl IntoElement + ParentElement + Styled + use<I> {
    div()
        .id(id.into())
        .test_support()
        .size_full()
        .min_h_0()
        .relative()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .vertical_scrollbar(scroll)
}

pub fn render_status_banner<I: Into<ElementId>, S: Into<gpui_kit::SharedString>>(
    id: I,
    tone: StatusTone,
    message: S,
    cx: &App,
) -> impl IntoElement + ParentElement + Styled + use<I, S> {
    h_flex()
        .id(id.into())
        .test_support()
        .items_center()
        .gap_2()
        .px_3()
        .py_2()
        .rounded(cx.theme().radius)
        .bg(cx.theme().group_box)
        .border_1()
        .border_color(tone.color(cx))
        .shadow(tactile_panel_shadows(cx))
        .child(status_dot(tone, cx))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_sm()
                .text_color(if tone == StatusTone::Danger {
                    cx.theme().danger
                } else {
                    cx.theme().foreground
                })
                .child(message.into()),
        )
}
