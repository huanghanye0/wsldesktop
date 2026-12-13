use super::{ConfigEditor, ConfigTarget, backups_dir, diff_frame};
use crate::{
    coordinator::AppRuntime,
    features::settings::{defer_update, recv_domain, test_col},
    io::spawn_domain,
    services::AppServices,
};
use gpui_kit::{
    App, Context, Entity, IntoElement, Render, Styled, Task, WeakEntity, Window,
    assets::IconName,
    component::{
        Disableable, Selectable, WindowExt,
        button::{Button, ButtonVariants},
        diff::{DiffFile, DiffState},
    },
    prelude::*,
    rems,
};
use wsldesktop_core::{
    configuration::{ConfigSnapshot, HostConfigRequest},
    error::{DomainError, DomainResult, ErrorKind},
};
use wsldesktop_ui::{
    primitives::{
        StatusTone, cancel_dialog_button, dialog_actions, error_text, render_status_banner,
    },
    tr,
};

pub(super) fn open_conflict(
    editor: WeakEntity<ConfigEditor>,
    target: ConfigTarget,
    source: String,
    window: &mut Window,
    cx: &mut App,
) {
    let file = target.file_name();
    let view = cx.new(|cx| ConflictDialog::new(editor, target, source, window, cx));
    window.open_dialog(cx, move |dialog, window, _| {
        dialog
            .title(tr!("config.conflict_title", file = file))
            .w(window.rem_size() * 42.)
            .child(view.clone())
            .on_ok(|_, _, _| false)
    });
}

struct ConflictDialog {
    editor: WeakEntity<ConfigEditor>,
    disk: Option<ConfigSnapshot>,
    diff: Option<Entity<DiffState>>,
    show_diff: bool,
    error: Option<DomainError>,
    operation: Option<Task<()>>,
}

impl ConflictDialog {
    fn new(
        editor: WeakEntity<ConfigEditor>,
        target: ConfigTarget,
        source: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            editor,
            disk: None,
            diff: None,
            show_diff: false,
            error: None,
            operation: None,
        };
        let receiver = match target {
            ConfigTarget::Distro(request) => {
                let coordinator = cx.global::<AppRuntime>().coordinator().clone();
                match coordinator.update(cx, |c, cx| c.load_distro_configuration(*request, cx)) {
                    Ok(receiver) => receiver,
                    Err(error) => {
                        this.error = Some(error);
                        return this;
                    }
                }
            }
            ConfigTarget::Host(kind) => {
                let host = cx.global::<AppServices>().host().clone();
                let request = HostConfigRequest::new(kind, backups_dir(cx));
                spawn_domain(move || host.load_host_config(&request))
            }
        };
        this.operation = Some(cx.spawn_in(window, async move |this, cx| {
            let result = recv_domain(receiver).await;
            let result = cx
                .background_executor()
                .spawn(async move {
                    result.and_then(|disk| {
                        let files = diff_files(disk.document().source_text(), &source)?;
                        Ok((disk, files))
                    })
                })
                .await;
            let _ = this.update_in(cx, |this, _, cx| {
                match result {
                    Ok((disk, files)) => {
                        this.disk = Some(disk);
                        this.diff = Some(cx.new(|cx| DiffState::new(files, cx)));
                    }
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        }));
        this
    }

    fn resolve(&mut self, overwrite: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(disk) = self.disk.clone() else {
            return;
        };
        window.close_dialog(cx);
        defer_update(
            self.editor.clone(),
            window,
            cx,
            move |editor, window, cx| editor.resolve_conflict(disk, overwrite, window, cx),
        );
    }
}

impl Render for ConflictDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let diff_btn = Button::new("config-conflict-diff")
            .ghost()
            .selected(self.show_diff)
            .aria_expanded(self.show_diff)
            .icon(IconName::GitCompare)
            .label(tr!("config.view_diff"))
            .disabled(self.diff.is_none())
            .on_click(cx.listener(|this, _, _, cx| {
                this.show_diff = !this.show_diff;
                cx.notify();
            }));
        let reload_btn = Button::new("config-conflict-reload")
            .outline()
            .icon(IconName::RefreshCw)
            .label(tr!("config.reload_disk"))
            .disabled(self.disk.is_none())
            .on_click(cx.listener(|this, _, window, cx| this.resolve(false, window, cx)));
        let overwrite_btn = Button::new("config-conflict-overwrite")
            .danger()
            .label(tr!("config.overwrite"))
            .disabled(self.disk.is_none())
            .on_click(cx.listener(|this, _, window, cx| this.resolve(true, window, cx)));
        test_col("config-conflict-view")
            .w_full()
            .gap_3()
            .child(render_status_banner(
                "config-conflict-warning",
                StatusTone::Warning,
                tr!("config.conflict_body"),
                cx,
            ))
            .when(self.disk.is_none() && self.error.is_none(), |view| {
                view.child(tr!("common.loading"))
            })
            .when_some(self.error.as_ref(), |view, error| {
                view.child(error_text(error, cx))
            })
            .when(self.show_diff, |view| {
                view.child(diff_frame(
                    "config-conflict-diff-view",
                    self.diff.as_ref(),
                    rems(18.),
                    cx,
                ))
            })
            .child(
                dialog_actions(cx)
                    .flex_wrap()
                    .child(cancel_dialog_button("config-conflict-cancel"))
                    .child(diff_btn)
                    .child(reload_btn)
                    .child(overwrite_btn),
            )
    }
}

pub(super) fn diff_files(disk: &str, draft: &str) -> DomainResult<Vec<DiffFile>> {
    if disk == draft {
        return Ok(vec![DiffFile::unchanged("config", disk)]);
    }
    let diff = similar::TextDiff::configure()
        .timeout(std::time::Duration::from_millis(100))
        .diff_lines(disk, draft);
    DiffFile::parse(
        &diff
            .unified_diff()
            .header("disk/config", "draft/config")
            .to_string(),
    )
    .map_err(|_| DomainError::new(ErrorKind::SerializationFailed))
}
