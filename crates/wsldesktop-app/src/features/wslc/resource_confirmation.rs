use super::{
    ResourceDialogAction, ResourceRequested, check_box, dialog_frame, flex_fill, inspect_id_key,
    is_vhd_volume, json_str, resource_commands::ResourceConfirmation, small_icon_btn,
};
use crate::{coordinator::AppCoordinator, services::AppServices};
use gpui_kit::{
    App, AppContext, ClipboardItem, Context, Entity, Task, TestSupportExt, Window,
    assets::IconName,
    component::{
        ActiveTheme, Disableable, Sizable, WindowExt,
        button::{Button, ButtonVariants},
        input::{Editor, EditorState},
    },
    div,
    prelude::*,
};
use wsldesktop_core::{
    error::{DomainError, ErrorKind},
    ports::WslcResource,
    resource_lock::WslcResourceKind,
    wslc::resources::ResourceOperation,
};
use wsldesktop_ui::{
    primitives::{StatusTone, dialog_actions, error_text, muted_sm, render_status_banner},
    tr,
};

pub(crate) fn open_confirmation(
    coordinator: Entity<AppCoordinator>,
    request: ResourceRequested,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| ConfirmationDialog::new(coordinator, request, window, cx));
    window.open_alert_dialog(cx, move |dialog, window, cx| {
        let submit = view.downgrade();
        dialog
            .title(view.read(cx).title())
            .w(window.rem_size() * 36.)
            .footer(div())
            .child(view.clone())
            .on_ok(move |_, window, cx| {
                let _ = submit.update(cx, |this, cx| this.confirm(window, cx));
                false
            })
    });
}

struct ConfirmationDialog {
    coordinator: Entity<AppCoordinator>,
    request: ResourceRequested,
    resources: Vec<WslcResource>,
    editor: Entity<EditorState>,
    loaded: bool,
    destroy_vhd: bool,
    error: Option<DomainError>,
    task: Option<Task<()>>,
}

impl ConfirmationDialog {
    fn new(
        coordinator: Entity<AppCoordinator>,
        request: ResourceRequested,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| EditorState::new(window, cx));
        let mut this = Self {
            coordinator,
            request,
            resources: Vec::new(),
            editor,
            loaded: false,
            destroy_vhd: false,
            error: None,
            task: None,
        };
        this.load(window, cx);
        this
    }
    fn title(&self) -> String {
        match &self.request.action {
            ResourceDialogAction::Inspect(r) => tr!("wslc_resource.inspect_title", name = r.name),
            ResourceDialogAction::Remove(r) => tr!("wslc_resource.delete_title", name = r.name),
            _ => tr!("wslc_resource.prune"),
        }
    }
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.request.session.clone() else {
            self.error = Some(DomainError::new(ErrorKind::PermissionDenied));
            return;
        };
        self.loaded = false;
        self.destroy_vhd = false;
        self.error = None;
        let action = self.request.action.clone();
        let prune = matches!(action, ResourceDialogAction::Prune(_));
        let gateway = cx.global::<AppServices>().wslc().clone();
        self.task = Some(crate::io::run_in_domain(
            window,
            cx,
            move || {
                let resources = match action {
                    ResourceDialogAction::Inspect(r) | ResourceDialogAction::Remove(r) => {
                        let key = inspect_id_key(r.kind);
                        let record = gateway
                            .inspect_resource(&session.id, r.kind, &r.id)?
                            .into_iter()
                            .find(|rec| super::map_str(rec, key) == Some(&r.id))
                            .ok_or_else(|| {
                                DomainError::new(ErrorKind::InvalidIdentifier {
                                    value: r.id.clone(),
                                })
                            })?;
                        Ok(vec![r.with_properties(record)])
                    }
                    ResourceDialogAction::Prune(kind) => {
                        gateway.prune_candidates(&session.id, kind)
                    }
                    _ => Err(DomainError::new(ErrorKind::UnsupportedCapability)),
                }?;
                let text = if prune {
                    resources
                        .iter()
                        .map(|r| format!("{} · {}", r.name, r.id))
                        .collect::<Vec<_>>()
                        .join("\n")
                } else {
                    let records: Vec<_> =
                        resources.iter().map(|r| r.properties().clone()).collect();
                    wsldesktop_core::wslc::format_inspect(&records)?
                };
                Ok((resources, text))
            },
            |this, result, window, cx| {
                this.task = None;
                match result {
                    Ok((resources, text)) => {
                        this.resources = resources;
                        this.loaded = true;
                        this.editor
                            .update(cx, |s, cx| s.set_value(text, window, cx));
                    }
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            },
        ));
    }
    fn is_vhd(&self) -> bool {
        self.resources.iter().any(is_vhd_volume)
    }
    fn has_connected_containers(&self) -> bool {
        self.resources.iter().any(|r| {
            r.kind == WslcResourceKind::Network
                && r.properties()
                    .get("Containers")
                    .and_then(|v| v.as_object())
                    .is_some_and(|c| !c.is_empty())
        })
    }
    fn is_confirmable(&self) -> bool {
        self.loaded
            && self.error.is_none()
            && !self.resources.is_empty()
            && (!self.is_vhd() || self.destroy_vhd)
            && !self.has_connected_containers()
    }
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if matches!(self.request.action, ResourceDialogAction::Inspect(_)) {
            window.close_dialog(cx);
            return true;
        }
        let Some(session) = self
            .is_confirmable()
            .then(|| self.request.session.clone())
            .flatten()
        else {
            return false;
        };
        let operation = match &self.request.action {
            ResourceDialogAction::Remove(r) => ResourceOperation::Remove {
                kind: r.kind,
                id: r.id.clone(),
            },
            ResourceDialogAction::Prune(kind) => ResourceOperation::Prune(*kind),
            _ => return false,
        };
        let confirmation = ResourceConfirmation::new(self.resources.clone())
            .with_vhd_destruction(self.destroy_vhd);
        match self.coordinator.update(cx, |c, cx| {
            c.wslc_resource_operation(session, operation, Some(confirmation), cx)
        }) {
            Ok(()) => {
                window.close_dialog(cx);
                true
            }
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                false
            }
        }
    }
    fn risk_notice(&self, vhd: bool) -> Option<String> {
        match &self.request.action {
            ResourceDialogAction::Prune(WslcResourceKind::Image) => {
                Some(tr!("wslc_resource.prune_images_notice"))
            }
            ResourceDialogAction::Prune(WslcResourceKind::Volume) => {
                Some(tr!("wslc_resource.prune_volumes_notice"))
            }
            ResourceDialogAction::Remove(r) if vhd => {
                Some(tr!("wslc_resource.delete_vhd_notice", name = r.name))
            }
            ResourceDialogAction::Remove(r)
                if r.kind == WslcResourceKind::Network && self.has_connected_containers() =>
            {
                Some(tr!("wslc_resource.network_connected_notice"))
            }
            ResourceDialogAction::Remove(_) => Some(tr!("wslc_resource.delete_notice")),
            _ => None,
        }
    }
}

impl Render for ConfirmationDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let inspect = matches!(self.request.action, ResourceDialogAction::Inspect(_));
        let vhd = self.is_vhd() && !inspect;
        let path = self
            .resources
            .first()
            .and_then(|r| r.properties().get("Status"))
            .and_then(|s| json_str(s, "HostPath"))
            .unwrap_or("—")
            .to_owned();
        let confirm_label = if vhd {
            "wslc_resource.delete_vhd"
        } else if matches!(self.request.action, ResourceDialogAction::Prune(_)) {
            "wslc_resource.prune"
        } else {
            "wslc_resource.delete"
        };
        dialog_frame("wslc-resource-confirmation", window)
            .when_some(self.risk_notice(vhd), |v, notice| {
                v.child(render_status_banner(
                    "wslc-resource-risk",
                    StatusTone::Danger,
                    notice,
                    cx,
                ))
            })
            .when(vhd, |v| {
                v.child(
                    div()
                        .id("wslc-vhd-host-path")
                        .test_support()
                        .w_full()
                        .text_sm()
                        .font_family(cx.theme().mono_font_family.clone())
                        .px_3()
                        .py_2()
                        .bg(cx.theme().muted)
                        .rounded(cx.theme().radius)
                        .truncate()
                        .aria_label(path.clone())
                        .child(path),
                )
            })
            .when(!self.loaded && self.error.is_none(), |v| {
                v.child(muted_sm(tr!("wslc_resource.loading_details"), cx))
            })
            .child(
                flex_fill()
                    .id("wslc-resource-inspect")
                    .test_support()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(cx.theme().radius)
                    .child(Editor::new(&self.editor).readonly(true).h_full()),
            )
            .when(vhd, |v| {
                v.child(check_box(
                    "wslc-vhd-destruction-consent",
                    "wslc_resource.destroy_vhd_consent",
                    self.destroy_vhd,
                    |this, v, _, cx| {
                        this.destroy_vhd = v;
                        cx.notify();
                    },
                    cx,
                ))
            })
            .when_some(self.error.as_ref(), |v, e| v.child(error_text(e, cx)))
            .when(self.loaded && self.resources.is_empty(), |v| {
                v.child(
                    div()
                        .text_sm()
                        .child(tr!("wslc_resource.no_prune_candidates")),
                )
            })
            .child(
                dialog_actions(cx)
                    .id("wslc-resource-confirmation-actions")
                    .test_support()
                    .when(inspect, |v| {
                        v.child(
                            small_icon_btn("wslc-resource-copy", IconName::Copy, "common.copy")
                                .ghost()
                                .disabled(!self.loaded)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        this.editor.read(cx).value().to_string(),
                                    ))
                                })),
                        )
                    })
                    .child(
                        Button::new("wslc-resource-close")
                            .small()
                            .label(tr!(if inspect {
                                "common.close"
                            } else {
                                "common.cancel"
                            }))
                            .on_click(cx.listener(|_, _, win, cx| win.close_dialog(cx))),
                    )
                    .when(!inspect, |v| {
                        v.child(
                            small_icon_btn(
                                "wslc-resource-delete-confirm",
                                IconName::Trash,
                                confirm_label,
                            )
                            .danger()
                            .disabled(!self.is_confirmable())
                            .on_click(cx.listener(
                                |this, _, win, cx| {
                                    this.confirm(win, cx);
                                },
                            )),
                        )
                    }),
            )
    }
}
