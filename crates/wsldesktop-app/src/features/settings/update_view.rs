use super::{UpdateCheckState, aria_label_text, test_col};
use crate::{coordinator::AppRuntime, services::AppServices};
use gpui_kit::{
    App, ClipboardItem, InteractiveElement, IntoElement, KeyBinding, ParentElement, RenderOnce,
    Role, ScrollHandle, Styled, TestSupportExt, Window,
    base::Link,
    component::{
        ActiveTheme, Disableable, Sizable, StyledExt, WindowExt,
        button::{Button, ButtonVariants},
        h_flex,
        scroll::ScrollableElement,
        switch::Switch,
    },
    div,
    prelude::*,
    rems,
};
use wsldesktop_core::{app_data_dir::AppDataSource, ports::ReleaseInfo};
use wsldesktop_ui::tr;

gpui_kit::actions!(release_download, [OpenReleaseDownload]);

pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([KeyBinding::new(
        "enter",
        OpenReleaseDownload,
        Some("ReleaseDownload"),
    )]);
}

#[derive(IntoElement)]
pub(super) struct AboutUpdate;

impl RenderOnce for AboutUpdate {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let notes_focus = window
            .use_keyed_state("settings-release-notes-focus", cx, |_, cx| {
                cx.focus_handle()
            })
            .read(cx)
            .clone();
        let coordinator = cx.global::<AppRuntime>().coordinator().clone();
        let store = coordinator.read(cx).stores().settings().clone();
        let settings = store.read(cx);
        let enabled = settings.preferences().update_check_enabled;
        let prerelease = settings.preferences().include_prerelease;
        let state = settings.update_check().clone();
        let skipped = settings.preferences().skipped_version.clone();
        let title = match &state {
            UpdateCheckState::Idle => tr!("settings.update_idle"),
            UpdateCheckState::Checking => tr!("settings.update_checking"),
            UpdateCheckState::UpToDate => tr!("settings.update_current"),
            UpdateCheckState::Failed(error) => crate::features::tasks::diagnostics::summary(error),
            UpdateCheckState::Available(r) if skipped.as_deref() == Some(&r.version) => {
                tr!("settings.update_skipped", version = &r.version)
            }
            UpdateCheckState::Available(r) => {
                tr!("settings.update_available", version = &r.version)
            }
        };
        let available = match state {
            UpdateCheckState::Available(r) if enabled && skipped.as_deref() != Some(&r.version) => {
                Some(r)
            }
            _ => None,
        };
        let (enabled_store, prerelease_store) = (store.clone(), store.clone());
        let check_btn = Button::new("settings-check-update")
            .outline()
            .small()
            .label(tr!("settings.update_check_now"))
            .disabled(!enabled || matches!(settings.update_check(), UpdateCheckState::Checking))
            .on_click(move |_, _, cx| {
                coordinator.update(cx, |c, cx| c.request_update_check(true, cx))
            });
        test_col("settings-update-card")
            .gap_2()
            .w_full()
            .min_w_0()
            .child(div().font_semibold().child(tr!("settings.updates")))
            .child(
                Switch::new("settings-update-enabled")
                    .label(tr!("settings.update_enabled"))
                    .checked(enabled)
                    .on_click(move |v, _, cx| {
                        enabled_store.update(cx, |s, cx| {
                            s.update_preferences(|p| p.update_check_enabled = *v, cx)
                        })
                    }),
            )
            .child(
                Switch::new("settings-update-prerelease")
                    .label(tr!("settings.update_prerelease"))
                    .checked(prerelease)
                    .disabled(!enabled)
                    .on_click(move |v, _, cx| {
                        prerelease_store.update(cx, |s, cx| {
                            s.update_preferences(|p| p.include_prerelease = *v, cx)
                        })
                    }),
            )
            .child(aria_label_text("settings-update-result", Role::Label, title).text_sm())
            .child(h_flex().gap_2().flex_wrap().child(check_btn).when_some(
                available,
                |row, release| {
                    let version = release.version.clone();
                    let notes = Button::new("settings-release-notes")
                        .outline()
                        .small()
                        .track_focus(&notes_focus)
                        .label(tr!("settings.release_notes"))
                        .on_click(move |_, window, cx| {
                            notes_focus.focus(window, cx);
                            open_release_notes(release.clone(), window, cx)
                        });
                    let skip = Button::new("settings-skip-version")
                        .ghost()
                        .small()
                        .label(tr!("settings.skip_version"))
                        .on_click(move |_, _, cx| {
                            store.update(cx, |s, cx| {
                                s.update_preferences(
                                    |p| p.skipped_version = Some(version.clone()),
                                    cx,
                                )
                            })
                        });
                    row.child(notes).child(skip)
                },
            ))
    }
}

fn open_release_notes(release: ReleaseInfo, window: &mut Window, cx: &mut App) {
    let source = cx.global::<AppServices>().data_dir().source();
    let scroll = ScrollHandle::default();
    let notes: String = release.notes.chars().take(12000).collect();
    window.open_dialog(cx, move |dialog, window, cx| {
        let download_focus = window
            .use_keyed_state("settings-release-download-focus", cx, |_, cx| {
                cx.focus_handle()
            })
            .read(cx)
            .clone();
        let (link_color, ring_color) = (cx.theme().link, cx.theme().ring);
        let download_url = release.url.clone();
        let instructions = tr!(match source {
            AppDataSource::Portable => "settings.update_portable_instructions",
            AppDataSource::LocalAppData => "settings.update_standard_instructions",
            AppDataSource::CommandLine | AppDataSource::Environment =>
                "settings.update_custom_instructions",
        });
        let notes_body = if notes.is_empty() {
            tr!("settings.release_no_notes")
        } else {
            notes.clone()
        };
        let notes_pane = div()
            .id("settings-release-notes-scroll")
            .test_support()
            .relative()
            .w_full()
            .min_w_0()
            .h(rems(12.))
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .vertical_scrollbar(&scroll)
            .child(div().text_sm().child(notes_body));
        let download = div()
            .id("settings-release-download")
            .test_support()
            .track_focus(&download_focus)
            .key_context("ReleaseDownload")
            .on_action(move |_: &OpenReleaseDownload, _, cx| {
                cx.open_url(&download_url);
                cx.stop_propagation();
            })
            .child(
                Link::new("settings-release-download-link")
                    .href(release.url.clone())
                    .accessibility_label(tr!("settings.download_release"))
                    .open_with(|url, _, _, cx| cx.open_url(url))
                    .text_color(link_color)
                    .underline()
                    .cursor_pointer()
                    .focus_visible(move |link| link.border_1().border_color(ring_color))
                    .child(tr!("settings.download_release")),
            );
        let content = test_col("settings-release-dialog")
            .gap_3()
            .min_w_0()
            .child(
                aria_label_text("settings-release-instructions", Role::Label, instructions)
                    .text_sm(),
            )
            .child(notes_pane)
            .child(download)
            .when(source == AppDataSource::LocalAppData, |pane| {
                pane.child(
                    Button::new("settings-winget-copy")
                        .outline()
                        .label(tr!("settings.copy_winget"))
                        .on_click(|_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                "winget upgrade --id HuangHanye.WSLDesktop --exact".into(),
                            ));
                        }),
                )
            });
        dialog
            .width(window.rem_size() * 32.)
            .title(tr!("settings.release_title", version = &release.version))
            .child(content)
            .footer(
                Button::new("settings-release-close")
                    .label(tr!("settings.release_close"))
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
    });
}
