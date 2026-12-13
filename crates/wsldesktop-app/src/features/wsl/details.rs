use super::view::{
    DistroMenuState, command_label, disk_usage, distro_menu_button, distro_path_label,
    distro_status, execute_distro_command, lock_hint, toggle_command, version_label,
};
use crate::{
    coordinator::{AppCoordinator, AppStores},
    features::settings::configuration::{ConfigEditor, ConfigTarget},
    services::AppServices,
    shell::DirtyDraft,
};
use gpui_kit::{
    AnyElement, App, Context, Entity, EventEmitter, IntoElement, KeyDownEvent, Render, Styled,
    TestSupportExt, Window,
    assets::IconName,
    component::{
        ActiveTheme, Disableable, Icon, Sizable, StyledExt,
        button::{Button, ButtonVariants},
        h_flex,
        tab::{Tab, TabBar},
        v_flex,
    },
    div,
    prelude::*,
};
use std::rc::Rc;
use wsldesktop_core::{
    configuration::GuestConfigRequest,
    error::DomainError,
    ports::{WslDistro, WslEnvironment},
    resource_lock::ResourceLock,
    wsl_lifecycle::{DistroCommand, command_available},
};
use wsldesktop_ui::{
    primitives::{
        capacity_meter, danger_text, heading_sm, metadata_chip, metric_pair, surface_panel,
        usage_tone, warning_text,
    },
    tr,
};

#[derive(Clone)]
pub(crate) struct DetailsRequested(pub(crate) WslDistro);
pub(crate) struct DistroListRequested;

pub(crate) struct DistroDetailsView {
    coordinator: Entity<AppCoordinator>,
    distro: WslDistro,
    stores: AppStores,
    draft: Option<DirtyDraft>,
    configuration: bool,
    editor: Option<Entity<ConfigEditor>>,
    identity_changed: bool,
    error: Option<DomainError>,
}
impl EventEmitter<DistroListRequested> for DistroDetailsView {}

impl DistroDetailsView {
    pub(crate) fn new(
        coordinator: Entity<AppCoordinator>,
        distro: WslDistro,
        stores: AppStores,
        draft: DirtyDraft,
    ) -> Self {
        Self {
            coordinator,
            distro,
            stores,
            draft: Some(draft),
            configuration: false,
            editor: None,
            identity_changed: false,
            error: None,
        }
    }

    pub(crate) fn distro(&self) -> &WslDistro {
        &self.distro
    }

    pub(crate) fn editor(&self) -> Option<Entity<ConfigEditor>> {
        self.editor.clone()
    }

    pub(crate) fn synchronize(&mut self, current: Option<&WslDistro>, cx: &mut Context<Self>) {
        let same_identity = current.is_some_and(|c| {
            c.registry_id == self.distro.registry_id
                && c.base_path == self.distro.base_path
                && c.version == self.distro.version
        });
        if !same_identity {
            self.identity_changed = true;
        } else if let Some(current) = current {
            self.distro = current.clone();
        }
        if let Some(editor) = &self.editor {
            editor.update(cx, |editor, cx| editor.synchronize_distro(current, cx));
        }
        cx.notify();
    }

    fn run_command(&mut self, command: DistroCommand, window: &mut Window, cx: &mut Context<Self>) {
        self.error =
            execute_distro_command(&self.coordinator, self.distro.clone(), command, window, cx)
                .err();
        cx.notify();
    }

    fn change_tab(&mut self, configuration: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.configuration == configuration
            || configuration && (self.distro.is_orphaned || self.identity_changed)
        {
            return;
        }
        if let Some(editor) = &self.editor {
            let weak = cx.entity().downgrade();
            editor.update(cx, |editor, cx| {
                editor.request_leave(
                    Rc::new(move |w, cx| {
                        let _ = weak.update(cx, |this, cx| this.apply_tab(configuration, w, cx));
                    }),
                    window,
                    cx,
                );
            });
            return;
        }
        self.apply_tab(configuration, window, cx);
    }

    fn apply_tab(&mut self, configuration: bool, window: &mut Window, cx: &mut Context<Self>) {
        if configuration && self.editor.is_none() {
            let backups = cx
                .global::<AppServices>()
                .data_dir()
                .path()
                .join("config-backups");
            let request = GuestConfigRequest::new(self.distro.clone(), backups);
            let (draft, stores) = (self.draft.take().unwrap(), self.stores.clone());
            self.editor = Some(cx.new(|cx| {
                ConfigEditor::new(
                    ConfigTarget::Distro(Box::new(request)),
                    stores,
                    draft,
                    window,
                    cx,
                )
            }));
        }
        self.configuration = configuration;
        cx.notify();
    }

    fn render_overview(&self, cx: &App) -> AnyElement {
        let (disk_summary, disk_ratio) = disk_usage(&self.distro);
        let runtime = surface_panel("distro-details-runtime", cx)
            .p_4()
            .gap_3()
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .child(heading_sm(tr!("wsl.details"), cx))
                    .child(distro_status(self.distro.state, cx)),
            )
            .child(metric_pair(
                "distro-version",
                "WSL",
                version_label(self.distro.version),
                cx,
            ))
            .when_some(self.distro.flavor.as_ref(), |panel, flavor| {
                let os = format!(
                    "{flavor} {}",
                    self.distro.os_version.as_deref().unwrap_or_default()
                );
                panel.child(metric_pair("distro-flavor", "OS", os.trim().to_owned(), cx))
            });
        let path_row = h_flex()
            .items_center()
            .gap_2()
            .pt_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                Icon::new(IconName::FolderOpen)
                    .xsmall()
                    .text_color(cx.theme().muted_foreground),
            )
            .child(distro_path_label(
                "distro-details-path",
                self.distro.base_path.as_deref(),
                cx,
            ));
        let storage = surface_panel("distro-details-storage", cx)
            .p_4()
            .gap_3()
            .child(metric_pair(
                "distro-storage",
                tr!("overview.storage"),
                disk_summary,
                cx,
            ))
            .child(capacity_meter(disk_ratio, usage_tone(disk_ratio), cx))
            .child(path_row);
        v_flex()
            .w_full()
            .min_w_0()
            .gap_4()
            .child(runtime)
            .child(storage)
            .when(self.distro.is_orphaned, |v| {
                v.child(warning_text(tr!("wsl.orphaned_config"), cx))
            })
            .into_any_element()
    }
}

impl Render for DistroDetailsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let wsl_store = self.stores.wsl().read(cx);
        let runtime_ready = wsl_store.snapshot().environment == WslEnvironment::Ready;
        let pending = wsl_store.is_action_pending(&self.distro.name);
        let migration_available = !wsl_store.has_damaged_migration_record()
            && wsl_store.migration_scan_error().is_none()
            && wsl_store.migrations().is_empty();
        let error = self
            .error
            .as_ref()
            .or(wsl_store.action_error())
            .map(wsldesktop_ui::error::render);
        let lock = lock_hint(
            ResourceLock::WslDistroExclusive(self.distro.name.clone()),
            cx,
        );
        let (toggle_cmd, toggle_icon) = toggle_command(self.distro.state);
        let blocked = !runtime_ready || self.identity_changed || lock.is_some() || pending;
        let weak = cx.entity().downgrade();
        let menu_button = distro_menu_button(
            "distro-details-menu",
            self.coordinator.clone(),
            DistroMenuState {
                distro: self.distro.clone(),
                runtime_ready,
                pending,
                locked: lock.is_some(),
                migration_available,
                disabled: self.identity_changed,
            },
            move |cmd, w, cx| {
                let _ = weak.update(cx, |this, cx| this.run_command(cmd, w, cx));
            },
        );
        let actions = h_flex()
            .items_center()
            .gap_1()
            .flex_shrink_0()
            .child(
                Button::new("distro-details-terminal")
                    .small()
                    .primary()
                    .icon(IconName::Terminal)
                    .label(tr!("wsl.terminal"))
                    .disabled(blocked || !command_available(&self.distro, DistroCommand::Terminal))
                    .when_some(lock.clone(), |b, h| b.tooltip(h))
                    .on_click(cx.listener(|this, _, w, cx| {
                        this.run_command(DistroCommand::Terminal, w, cx);
                    })),
            )
            .child(
                Button::new("distro-details-toggle")
                    .small()
                    .outline()
                    .icon(toggle_icon)
                    .label(command_label(toggle_cmd))
                    .loading(pending)
                    .disabled(blocked || !command_available(&self.distro, toggle_cmd))
                    .when_some(lock, |b, h| b.tooltip(h))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.run_command(toggle_cmd, w, cx);
                    })),
            )
            .child(menu_button);
        let header = h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .child(
                Button::new("distro-back")
                    .ghost()
                    .small()
                    .icon(IconName::ArrowLeft)
                    .label(tr!("wsl.back_to_list"))
                    .tooltip(tr!("wsl.back_to_list_tooltip"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DistroListRequested))),
            )
            .when(self.distro.is_default, |r| {
                r.child(
                    Icon::new(IconName::Star)
                        .xsmall()
                        .text_color(cx.theme().warning),
                )
            })
            .child(
                div()
                    .text_lg()
                    .font_semibold()
                    .text_color(cx.theme().foreground)
                    .truncate()
                    .child(self.distro.name.clone()),
            )
            .child(metadata_chip(version_label(self.distro.version), cx))
            .child(distro_status(self.distro.state, cx))
            .child(div().flex_1().min_w_0())
            .child(actions);
        let tabs = TabBar::new("distro-tabs")
            .segmented()
            .selected_index(usize::from(self.configuration))
            .child(tab_item("distro-details-tab", tr!("wsl.details"), false))
            .child(tab_item(
                "distro-config-tab",
                tr!("wsl.configuration"),
                self.distro.is_orphaned || self.identity_changed,
            ))
            .on_click(cx.listener(|this, ix: &usize, w, cx| this.change_tab(*ix == 1, w, cx)));
        let in_config = self.configuration;
        v_flex()
            .id("distro-details")
            .test_support()
            .size_full()
            .min_h_0()
            .gap_3()
            .on_key_down(cx.listener(move |_, event: &KeyDownEvent, _, cx| {
                if !in_config && event.keystroke.key == "escape" {
                    cx.emit(DistroListRequested);
                }
            }))
            .child(header)
            .when_some(error, |v, err| {
                v.child(
                    danger_text(err, cx)
                        .id("distro-details-error")
                        .test_support(),
                )
            })
            .child(h_flex().child(tabs))
            .when(self.identity_changed, |v| {
                v.child(warning_text(tr!("config.identity_changed"), cx))
            })
            .child(if self.configuration {
                div()
                    .flex_1()
                    .min_h_0()
                    .children(self.editor.clone())
                    .into_any_element()
            } else {
                self.render_overview(cx)
            })
    }
}

fn tab_item(id: &'static str, label: String, disabled: bool) -> Tab {
    Tab::new()
        .aria_label(label.clone())
        .disabled(disabled)
        .child(div().id(id).test_support().child(label))
}
