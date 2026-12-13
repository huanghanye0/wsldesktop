use super::{ConfigEditor, ConfigTarget, backups_dir, diff_frame};
use crate::{
    features::settings::{defer_update, recv_domain, test_col},
    io::spawn_domain,
    services::AppServices,
};
use gpui_kit::{
    App, Context, Entity, IntoElement, Render, Styled, Task, WeakEntity, Window,
    assets::IconName,
    component::{
        Disableable, Selectable, Sizable, WindowExt,
        button::{Button, ButtonVariants},
        diff::DiffState,
        h_flex, v_flex,
    },
    prelude::*,
    rems,
};
use std::cmp::Reverse;
use wsldesktop_core::{
    configuration::{ConfigBackup, ConfigBackupId, ConfigSnapshot, HostConfigRequest},
    error::{DomainError, DomainResult},
};
use wsldesktop_ui::{
    primitives::{cancel_dialog_button, dialog_actions, error_text, muted_sm},
    tr,
};

pub(super) fn open_backups(
    editor: WeakEntity<ConfigEditor>,
    target: ConfigTarget,
    source: String,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| BackupDialog::new(editor, target, source, window, cx));
    window.open_dialog(cx, move |dialog, window, _| {
        dialog
            .title(tr!("config.backups_title"))
            .w(window.rem_size() * 42.)
            .child(view.clone())
            .on_ok(|_, _, _| false)
    });
}

struct BackupPreview {
    backup: ConfigBackup,
    snapshot: DomainResult<ConfigSnapshot>,
    diff: Option<Entity<DiffState>>,
}

struct BackupDialog {
    editor: WeakEntity<ConfigEditor>,
    previews: Vec<BackupPreview>,
    selected: Option<ConfigBackupId>,
    loading: bool,
    error: Option<DomainError>,
    operation: Option<Task<()>>,
}

impl BackupDialog {
    fn new(
        editor: WeakEntity<ConfigEditor>,
        target: ConfigTarget,
        source: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            editor,
            previews: Vec::new(),
            selected: None,
            loading: true,
            error: None,
            operation: None,
        };
        let services = cx.global::<AppServices>();
        let (host, wsl, dir) = (
            services.host().clone(),
            services.wsl().clone(),
            backups_dir(cx),
        );
        let receiver = spawn_domain(move || {
            let host_req = |kind| HostConfigRequest::new(kind, dir.clone());
            let mut backups = match &target {
                ConfigTarget::Host(kind) => host.host_config_backups(&host_req(*kind)),
                ConfigTarget::Distro(request) => wsl.distro_config_backups(request),
            }?;
            backups.sort_by_key(|b| Reverse(b.id()));
            backups.dedup_by_key(|b| b.id());
            Ok(backups
                .into_iter()
                .take(5)
                .map(|backup| {
                    let snapshot = match &target {
                        ConfigTarget::Host(kind) => {
                            host.preview_host_config_backup(&host_req(*kind), &backup)
                        }
                        ConfigTarget::Distro(req) => wsl.preview_distro_config_backup(req, &backup),
                    };
                    (backup, snapshot)
                })
                .collect::<Vec<_>>())
        });
        this.operation = Some(cx.spawn_in(window, async move |this, cx| {
            let result = recv_domain(receiver).await;
            let result = cx
                .background_executor()
                .spawn(async move {
                    result.map(|previews| {
                        previews
                            .into_iter()
                            .map(|(backup, snapshot)| {
                                match snapshot.and_then(|s| {
                                    super::conflict::diff_files(&source, s.document().source_text())
                                        .map(|files| (s, files))
                                }) {
                                    Ok((snapshot, files)) => (backup, Ok(snapshot), Some(files)),
                                    Err(error) => (backup, Err(error), None),
                                }
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .await;
            let _ = this.update_in(cx, |this, _, cx| {
                this.loading = false;
                match result {
                    Ok(previews) => {
                        this.previews = previews
                            .into_iter()
                            .map(|(backup, snapshot, files)| BackupPreview {
                                backup,
                                snapshot,
                                diff: files.map(|f| cx.new(|cx| DiffState::new(f, cx))),
                            })
                            .collect();
                        this.selected = this.previews.first().map(|p| p.backup.id());
                    }
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        }));
        this
    }

    fn selected_preview(&self) -> Option<&BackupPreview> {
        self.previews
            .iter()
            .find(|p| Some(p.backup.id()) == self.selected)
    }

    fn use_backup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snapshot) = self
            .selected_preview()
            .and_then(|p| p.snapshot.as_ref().ok())
        else {
            return;
        };
        let source = snapshot.document().source_text().to_owned();
        window.close_dialog(cx);
        defer_update(self.editor.clone(), window, cx, |editor, window, cx| {
            editor.request_backup_source(source, window, cx)
        });
    }
}

impl Render for BackupDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.selected_preview();
        let error = self
            .error
            .as_ref()
            .or_else(|| selected.and_then(|p| p.snapshot.as_ref().err()));
        let list = v_flex()
            .w_40()
            .gap_2()
            .children(self.previews.iter().map(|preview| {
                let id = preview.backup.id();
                Button::new(format!("config-backup-{}", id.file_name()))
                    .outline()
                    .small()
                    .label(wsldesktop_ui::task::timestamp(id.timestamp_ms()))
                    .selected(Some(id) == self.selected)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some(id);
                        cx.notify();
                    }))
            }));
        let preview_pane = v_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .children(selected.map(|p| tr!("config.backup_size", bytes = p.backup.bytes())))
            .child(diff_frame(
                "config-backup-diff",
                selected.and_then(|p| p.diff.as_ref()),
                rems(16.),
                cx,
            ));
        let use_btn = Button::new("config-backup-use")
            .primary()
            .icon(IconName::Clock)
            .label(tr!("config.use_backup"))
            .disabled(selected.is_none_or(|p| p.snapshot.is_err()))
            .on_click(cx.listener(|this, _, window, cx| this.use_backup(window, cx)));
        test_col("config-backups-view")
            .gap_3()
            .child(muted_sm(tr!("config.backups_body"), cx))
            .when(self.loading, |view| view.child(tr!("common.loading")))
            .when(
                !self.loading && self.previews.is_empty() && self.error.is_none(),
                |view| view.child(tr!("config.no_backups")),
            )
            .when_some(error, |view, error| view.child(error_text(error, cx)))
            .when(!self.previews.is_empty(), |view| {
                view.child(
                    h_flex()
                        .items_stretch()
                        .w_full()
                        .gap_3()
                        .child(list)
                        .child(preview_pane),
                )
            })
            .child(
                dialog_actions(cx)
                    .child(cancel_dialog_button("config-backups-close"))
                    .child(use_btn),
            )
    }
}
