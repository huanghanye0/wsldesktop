use super::{
    UpdateCheckState, UpdateInstallState, aria_label_text, test_col,
    update::{has_downloadable_asset, preferred_install_mode},
};
use crate::{coordinator::AppRuntime, services::AppServices};
use gpui_kit::{
    App, InteractiveElement, IntoElement, KeyBinding, ParentElement, RenderOnce, Role,
    ScrollHandle, Styled, TestSupportExt, Window,
    base::Link,
    component::{
        ActiveTheme, Disableable, Sizable, StyledExt, WindowExt,
        button::{Button, ButtonVariants},
        h_flex,
        progress::Progress,
        scroll::ScrollableElement,
        switch::Switch,
        v_flex,
    },
    div,
    prelude::*,
    rems,
};
use wsldesktop_core::{app_data_dir::AppDataSource, ports::ReleaseInfo};
use wsldesktop_ui::{task::bytes as format_bytes, tr};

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
        let check_focus = window
            .use_keyed_state("settings-check-update-focus", cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let notes_focus = window
            .use_keyed_state("settings-release-notes-focus", cx, |_, cx| {
                cx.focus_handle()
            })
            .read(cx)
            .clone();
        let coordinator = cx.global::<AppRuntime>().coordinator().clone();
        let services = cx.global::<AppServices>();
        let install_mode = preferred_install_mode(services);
        let store = coordinator.read(cx).stores().settings().clone();
        let settings = store.read(cx);
        let enabled = settings.preferences().update_check_enabled;
        let prerelease = settings.preferences().include_prerelease;
        let state = settings.update_check().clone();
        let install_state = settings.update_install().clone();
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
                Some(*r)
            }
            _ => None,
        };
        let is_downloading = matches!(install_state, UpdateInstallState::Downloading { .. });
        let is_restarting = matches!(install_state, UpdateInstallState::Restarting { .. });
        let (enabled_store, prerelease_store) = (store.clone(), store.clone());
        let check_coordinator = coordinator.clone();
        let check_btn = Button::new("settings-check-update")
            .outline()
            .small()
            .track_focus(&check_focus)
            .label(tr!("settings.update_check_now"))
            .disabled(
                !enabled
                    || matches!(settings.update_check(), UpdateCheckState::Checking)
                    || is_downloading
                    || is_restarting,
            )
            .on_click(move |_, window, cx| {
                check_focus.focus(window, cx);
                check_coordinator.update(cx, |c, cx| c.request_update_check(true, cx))
            });
        let install_status = match &install_state {
            UpdateInstallState::Idle => None,
            UpdateInstallState::Downloading {
                version,
                transferred_bytes,
                total_bytes,
            } => {
                let downloaded = format_bytes(*transferred_bytes);
                let (label, pct) = match total_bytes.filter(|&total| total > 0) {
                    Some(total) => {
                        let percent =
                            ((*transferred_bytes as f64 / total as f64) * 100.0).clamp(0.0, 100.0);
                        (
                            tr!(
                                "settings.update_downloading_known",
                                version = version,
                                downloaded = downloaded,
                                total = format_bytes(total),
                                percent = percent.round() as u32
                            ),
                            Some(percent as f32),
                        )
                    }
                    None => (
                        tr!(
                            "settings.update_downloading",
                            version = version,
                            downloaded = downloaded
                        ),
                        None,
                    ),
                };
                let cancel_coordinator = coordinator.clone();
                Some(
                    v_flex()
                        .id("settings-update-progress")
                        .test_support()
                        .gap_1p5()
                        .w_full()
                        .min_w_0()
                        .child(
                            aria_label_text("settings-update-install-status", Role::Label, label)
                                .text_xs()
                                .text_color(cx.theme().muted_foreground),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .w_full()
                                .child(
                                    Progress::new("settings-update-progress-bar")
                                        .value(pct.unwrap_or(0.0))
                                        .loading(pct.is_none())
                                        .flex_1(),
                                )
                                .child(
                                    Button::new("settings-update-cancel")
                                        .ghost()
                                        .small()
                                        .label(tr!("settings.update_cancel_download"))
                                        .on_click(move |_, _, cx| {
                                            cancel_coordinator
                                                .update(cx, |c, cx| c.cancel_update_install(cx))
                                        }),
                                ),
                        )
                        .into_any_element(),
                )
            }
            UpdateInstallState::Launched { version } => Some(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .child(
                        aria_label_text(
                            "settings-update-install-status",
                            Role::Label,
                            tr!("settings.update_installer_launched", version = version),
                        )
                        .text_xs()
                        .text_color(cx.theme().success),
                    )
                    .into_any_element(),
            ),
            UpdateInstallState::Restarting { version } => Some(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .child(
                        aria_label_text(
                            "settings-update-install-status",
                            Role::Label,
                            tr!("settings.update_portable_restarting", version = version),
                        )
                        .text_xs()
                        .text_color(cx.theme().success),
                    )
                    .into_any_element(),
            ),
            UpdateInstallState::Failed(error) => Some(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .child(
                        aria_label_text(
                            "settings-update-install-status",
                            Role::Label,
                            crate::features::tasks::diagnostics::summary(error),
                        )
                        .text_xs()
                        .text_color(cx.theme().danger),
                    )
                    .into_any_element(),
            ),
        };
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
            .when_some(install_status, |col, status| col.child(status))
            .child(h_flex().gap_2().flex_wrap().child(check_btn).when_some(
                available,
                |row, release| {
                    let version = release.version.clone();
                    let can_download = has_downloadable_asset(&release, install_mode);
                    let download_btn = can_download.then(|| {
                        let dl_coordinator = coordinator.clone();
                        let dl_release = release.clone();
                        Button::new("settings-update-download")
                            .primary()
                            .small()
                            .label(tr!("settings.update_download_install"))
                            .disabled(is_downloading || is_restarting)
                            .on_click(move |_, _, cx| {
                                dl_coordinator.update(cx, |c, cx| {
                                    c.start_update_install(dl_release.clone(), cx)
                                })
                            })
                    });
                    let notes_release = release.clone();
                    let notes = Button::new("settings-release-notes")
                        .outline()
                        .small()
                        .track_focus(&notes_focus)
                        .label(tr!("settings.release_notes"))
                        .on_click(move |_, window, cx| {
                            notes_focus.focus(window, cx);
                            open_release_notes(notes_release.clone(), window, cx)
                        });
                    let skip = Button::new("settings-skip-version")
                        .ghost()
                        .small()
                        .label(tr!("settings.skip_version"))
                        .disabled(is_downloading || is_restarting)
                        .on_click(move |_, _, cx| {
                            store.update(cx, |s, cx| {
                                s.update_preferences(
                                    |p| p.skipped_version = Some(version.clone()),
                                    cx,
                                )
                            })
                        });
                    row.when_some(download_btn, |row, btn| row.child(btn))
                        .child(notes)
                        .child(skip)
                },
            ))
    }
}

pub(crate) fn open_release_notes(release: ReleaseInfo, window: &mut Window, cx: &mut App) {
    let services = cx.global::<AppServices>();
    let source = services.data_dir().source();
    let install_mode = preferred_install_mode(services);
    let can_download = has_downloadable_asset(&release, install_mode);
    let scroll = ScrollHandle::default();
    let notes: String = release.notes.chars().take(12000).collect();
    window.open_dialog(cx, move |dialog, window, cx| {
        let download_focus = window
            .use_keyed_state("settings-release-download-focus", cx, |_, cx| {
                cx.focus_handle()
            })
            .read(cx)
            .clone();
        let is_busy = {
            let coordinator = cx.global::<AppRuntime>().coordinator();
            let store = coordinator.read(cx).stores().settings();
            matches!(
                store.read(cx).update_install(),
                UpdateInstallState::Downloading { .. } | UpdateInstallState::Restarting { .. }
            )
        };
        let (link_color, ring_color, border_color, surface_bg) = (
            cx.theme().link,
            cx.theme().ring,
            cx.theme().border,
            cx.theme().secondary.opacity(0.35),
        );
        let download_url = release.url.clone();
        let instructions = tr!(match (can_download, source) {
            (true, AppDataSource::Portable) => "settings.update_auto_portable_instructions",
            (true, AppDataSource::LocalAppData) => "settings.update_auto_standard_instructions",
            (true, AppDataSource::CommandLine | AppDataSource::Environment) =>
                "settings.update_auto_custom_instructions",
            (false, AppDataSource::Portable) => "settings.update_portable_instructions",
            (false, AppDataSource::LocalAppData) => "settings.update_standard_instructions",
            (false, AppDataSource::CommandLine | AppDataSource::Environment) =>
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
            .rounded_md()
            .border_1()
            .border_color(border_color)
            .bg(surface_bg)
            .p_3()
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
            .child(download);
        let update_release = release.clone();
        let footer = h_flex()
            .w_full()
            .justify_end()
            .gap_2()
            .child(
                Button::new("settings-release-close")
                    .label(tr!("settings.release_close"))
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .when(can_download, |row| {
                row.child(
                    Button::new("settings-release-update")
                        .primary()
                        .label(tr!("settings.update_download_install"))
                        .disabled(is_busy)
                        .on_click(move |_, window, cx| {
                            let coordinator = cx.global::<AppRuntime>().coordinator().clone();
                            coordinator.update(cx, |c, cx| {
                                c.start_update_install(update_release.clone(), cx)
                            });
                            window.close_dialog(cx);
                        }),
                )
            });
        dialog
            .width(window.rem_size() * 32.)
            .title(tr!("settings.release_title", version = &release.version))
            .child(content)
            .footer(footer)
    });
}
