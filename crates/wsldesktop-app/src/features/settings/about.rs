use super::{aria_label_text, test_col};
use crate::{
    coordinator::{AppCoordinator, AppRuntime, WorkerMessage},
    io::{catch_domain, send_named_io},
    services::AppServices,
};
use gpui_kit::{
    App, Context, IntoElement, RenderOnce, Role, ScrollHandle, Styled, Window,
    assets::IconName,
    component::{
        ActiveTheme, Sizable, StyledExt, button::Button, h_flex, tooltip::Tooltip, v_flex,
    },
    div,
    prelude::*,
};
use wsldesktop_core::{app_data_dir::AppDataSource, error::DomainResult};
use wsldesktop_ui::{
    primitives::{brand_emblem, heading_sm, muted_xs, scroll_pane, surface_panel},
    tr,
};

impl AppCoordinator {
    pub(crate) fn open_data_dir(&mut self, cx: &mut Context<Self>) -> DomainResult<()> {
        let services = cx.global::<AppServices>();
        let path = services.data_dir().path().to_owned();
        let host = services.host().clone();
        send_named_io("open-data-directory", &self.worker_sender(), move || {
            WorkerMessage::DataDirectoryOpened(catch_domain(|| host.open_path(&path)))
        })
    }
}

#[derive(IntoElement)]
pub(crate) struct AboutPane {
    scroll: ScrollHandle,
}

impl AboutPane {
    pub(crate) fn new(scroll: ScrollHandle) -> Self {
        Self { scroll }
    }
}

impl RenderOnce for AboutPane {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let root = cx.global::<AppServices>().data_dir();
        let mode = tr!(match root.source() {
            AppDataSource::Portable => "settings.mode_portable",
            AppDataSource::LocalAppData => "settings.mode_standard",
            AppDataSource::CommandLine | AppDataSource::Environment => "settings.mode_custom",
        });
        let path = root.path().display().to_string();
        let full_path = path.clone();
        let mono = cx.theme().mono_font_family.clone();

        let version = aria_label_text(
            "settings-about-version",
            Role::Label,
            env!("CARGO_PKG_VERSION"),
        )
        .font_family(mono.clone())
        .text_xs()
        .font_medium();
        let mode_label = aria_label_text("settings-about-mode", Role::Label, mode)
            .text_xs()
            .font_medium();
        let identity = surface_panel("settings-about-identity", cx)
            .flex_1()
            .min_w_0()
            .p_3()
            .gap_2()
            .child(
                h_flex()
                    .items_center()
                    .gap_2p5()
                    .child(brand_emblem(crate::app_logo()).size_8())
                    .child(
                        v_flex()
                            .gap_0p5()
                            .child(div().text_base().font_semibold().child("WSLDesktop"))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(muted_xs(tr!("settings.version"), cx))
                                    .child(version),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(muted_xs(tr!("settings.running_mode"), cx))
                    .child(mode_label),
            );

        let data_dir = aria_label_text("settings-about-data-dir", Role::Label, path)
            .px_2p5()
            .py_1p5()
            .rounded(cx.theme().radius)
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().border)
            .font_family(mono)
            .text_xs()
            .truncate()
            .tooltip(move |window, cx| Tooltip::new(full_path.clone()).build(window, cx));
        let open_btn = Button::new("settings-open-data-dir")
            .outline()
            .small()
            .icon(IconName::FolderOpen)
            .label(tr!("settings.open_data_folder"))
            .on_click(|_, window, cx| {
                let coordinator = cx.global::<AppRuntime>().coordinator().clone();
                if let Err(error) = coordinator.update(cx, |c, cx| c.open_data_dir(cx)) {
                    crate::features::tasks::notify_error(error, None, window, cx);
                }
            });
        let storage = surface_panel("settings-about-storage", cx)
            .flex_1()
            .min_w_0()
            .p_3()
            .gap_2()
            .child(heading_sm(tr!("settings.data_folder"), cx))
            .child(data_dir)
            .child(h_flex().child(open_btn));

        scroll_pane("settings-about-scroll", &self.scroll).child(
            test_col("settings-about")
                .w_full()
                .min_w_0()
                .pr_3()
                .pb_2()
                .gap_3()
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .items_stretch()
                        .gap_3()
                        .child(identity)
                        .child(storage),
                )
                .child(
                    surface_panel("settings-about-update", cx)
                        .p_3()
                        .child(super::update_view::AboutUpdate),
                ),
        )
    }
}
