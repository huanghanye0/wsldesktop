use super::{
    MigrationRequest,
    dialog::{
        ValidationState, browse_button, dialog_error, on_input_change, path_browse_row,
        set_input_value, set_placeholders, text_input,
    },
    migration_workflow::migration_conflict,
};
use crate::{
    coordinator::{AppCoordinator, AppStores},
    features::settings::LocaleChanged,
    io::{pick_file_in, run_in, spawn_io},
    services::AppServices,
};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Div, Entity, IntoElement, Render, Subscription, Task,
    Window,
    assets::IconName,
    base::TestSupportExt,
    component::{
        Disableable, Sizable, WindowExt,
        alert::Alert,
        button::{Button, ButtonVariants},
        h_flex,
        input::InputState,
        scroll::ScrollableElement,
        v_flex,
    },
    div,
    prelude::*,
};
use std::path::PathBuf;
use wsldesktop_core::{
    error::DomainError,
    migration::{
        MigrationEngine, MigrationId, MigrationStage, MigrationTransaction,
        validate_staging_location,
    },
    ports::{FilePickerRequest, WslDistro},
    resource_lock::ResourceLock,
};
use wsldesktop_ui::{
    primitives::{
        StatusTone, cancel_dialog_button, dialog_actions, muted_xs, render_status_banner,
    },
    tr,
};

pub(super) fn open_migration_dialog(
    coordinator: Entity<AppCoordinator>,
    distro: WslDistro,
    window: &mut Window,
    cx: &mut App,
) {
    let name = distro.name.clone();
    let view = cx.new(|cx| MigrationDialog::new(coordinator, distro, window, cx));
    let weak = view.downgrade();
    let width = window.rem_size() * 32.;
    window.open_dialog(cx, move |dialog, _, _| {
        let weak = weak.clone();
        dialog
            .title(tr!("migration.title", name = &name))
            .w(width)
            .child(view.clone())
            .on_ok(move |_, w, cx| {
                let _ = weak.update(cx, |this, cx| this.confirm(w, cx));
                false
            })
    });
}

struct MigrationDialog {
    coordinator: Entity<AppCoordinator>,
    stores: AppStores,
    distro: WslDistro,
    target: Entity<InputState>,
    staging: Entity<InputState>,
    validation: ValidationState,
    picker: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl MigrationDialog {
    fn new(
        coordinator: Entity<AppCoordinator>,
        distro: WslDistro,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let stores = coordinator.read(cx).stores().clone();
        let initial_target = stores
            .settings()
            .read(cx)
            .preferences()
            .default_install_location
            .as_ref()
            .map(|root| root.join(&distro.name).display().to_string())
            .unwrap_or_default();
        let target = text_input(tr!("migration.target"), &initial_target, window, cx);
        let staging = text_input(tr!("migration.staging"), "", window, cx);
        let _subscriptions = vec![
            on_input_change(&target, window, cx, Self::validate),
            on_input_change(&staging, window, cx, Self::validate),
            cx.observe(stores.tasks(), |_, _, cx| cx.notify()),
            cx.observe(stores.wsl(), |_, _, cx| cx.notify()),
            cx.subscribe_in(
                stores.settings(),
                window,
                |this, _, _: &LocaleChanged, w, cx| {
                    set_placeholders(
                        &[
                            (&this.target, tr!("migration.target")),
                            (&this.staging, tr!("migration.staging")),
                        ],
                        w,
                        cx,
                    );
                    cx.notify();
                },
            ),
        ];
        let mut this = Self {
            coordinator,
            stores,
            distro,
            target,
            staging,
            validation: ValidationState::default(),
            picker: None,
            _subscriptions,
        };
        this.validate(window, cx);
        this
    }

    fn validate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let epoch = self.validation.begin();
        let path = PathBuf::from(self.target.read(cx).value().trim());
        let staging = self.staging.read(cx).value().trim().to_owned();
        if path.as_os_str().is_empty() {
            self.validation.checking = false;
            return cx.notify();
        }
        self.validation.checking = true;
        let gateway = cx.global::<AppServices>().wsl().clone();
        self.validation.task = Some(run_in(
            window,
            cx,
            move || {
                gateway.validate_clone_destination("MigrationTarget", &path)?;
                if !staging.is_empty() {
                    let staging = PathBuf::from(staging);
                    validate_staging_location(&staging, &path, &gateway.discover()?.distros)?;
                    gateway.same_volume(&staging, &path)?;
                }
                Ok(())
            },
            move |this, result, _, cx| {
                this.validation.finish(epoch, result, cx);
            },
        ));
        cx.notify();
    }

    fn is_confirmable(&self, cx: &App) -> bool {
        self.validation.valid
            && !self.validation.checking
            && self.picker.is_none()
            && self
                .stores
                .wsl()
                .read(cx)
                .is_migration_available(&self.distro.name)
            && cx
                .global::<AppServices>()
                .locks()
                .check([ResourceLock::WslDistroExclusive(self.distro.name.clone())])
                .is_ok()
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_confirmable(cx) {
            return;
        }
        let mut request = MigrationRequest::new(
            &self.distro.name,
            PathBuf::from(self.target.read(cx).value().trim()),
        );
        let staging = self.staging.read(cx).value().trim().to_owned();
        if !staging.is_empty() {
            request = request.with_staging(PathBuf::from(staging));
        }
        match self
            .coordinator
            .update(cx, |c, cx| c.migrate_wsl(request, cx))
        {
            Ok(_) => window.close_dialog(cx),
            Err(error) => {
                self.validation.error = Some(error);
                cx.notify();
            }
        }
    }

    fn pick(&mut self, staging: bool, window: &mut Window, cx: &mut Context<Self>) {
        let request = FilePickerRequest::Folder {
            title: tr!(if staging {
                "migration.staging"
            } else {
                "migration.target"
            }),
            directory: cx.global::<AppServices>().data_dir().path().into(),
        };
        self.picker = Some(pick_file_in(
            request,
            window,
            cx,
            move |this, result, w, cx| {
                this.picker = None;
                match result {
                    Ok(Some(path)) => {
                        let input = if staging { &this.staging } else { &this.target };
                        set_input_value(input, path.display().to_string(), w, cx);
                        this.validate(w, cx);
                    }
                    Ok(None) => {}
                    Err(error) => this.validation.error = Some(error),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    fn path_row(&self, staging: bool, cx: &mut Context<Self>) -> Div {
        let (input_id, browse_id, label, state) = if staging {
            (
                "migration-staging",
                "migration-staging-browse",
                tr!("migration.staging"),
                &self.staging,
            )
        } else {
            (
                "migration-target",
                "migration-target-browse",
                tr!("migration.target"),
                &self.target,
            )
        };
        let browse = browse_button(browse_id, tr!("wsl.browse"), self.picker.is_some())
            .on_click(cx.listener(move |this, _, w, cx| this.pick(staging, w, cx)));
        v_flex()
            .gap_3()
            .child(div().text_sm().child(label.clone()))
            .child(path_browse_row(input_id, state, label, false, browse))
    }
}

impl Render for MigrationDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let native = MigrationEngine::select(
            self.distro.version,
            self.stores.wsl().read(cx).capabilities(),
        ) == MigrationEngine::Native;
        let actions = dialog_actions(cx)
            .child(cancel_dialog_button("migration-cancel"))
            .child(
                Button::new("migration-confirm")
                    .primary()
                    .icon(IconName::ArrowRight)
                    .label(tr!("migration.move"))
                    .disabled(!self.is_confirmable(cx))
                    .on_click(cx.listener(|this, _, w, cx| this.confirm(w, cx))),
            );
        v_flex()
            .id("migration-dialog")
            .test_support()
            .w_full()
            .gap_3()
            .child(render_status_banner(
                "migration-warning",
                StatusTone::Warning,
                tr!("migration.warning"),
                cx,
            ))
            .child(div().text_sm().child(tr!(if native {
                "migration.native"
            } else {
                "migration.fallback"
            })))
            .child(self.path_row(false, cx))
            .when(!native, |v| {
                v.child(self.path_row(true, cx))
                    .child(muted_xs(tr!("migration.staging_hint"), cx))
            })
            .when(self.validation.checking, |v| {
                v.child(div().text_sm().child(tr!("wsl.checking")))
            })
            .when_some(self.validation.error.as_ref(), |v, err| {
                v.child(dialog_error("migration-error", err, cx))
            })
            .child(actions)
    }
}

pub(crate) fn recovery_banner(
    coordinator: &Entity<AppCoordinator>,
    stores: &AppStores,
    cx: &mut App,
) -> AnyElement {
    let store = stores.wsl().read(cx);
    let transactions = store.migrations().to_vec();
    let scan_error = store.migration_scan_error().is_some();
    let corrupt = store.has_damaged_migration_record();
    let content = v_flex()
        .w_full()
        .max_h(gpui_kit::rems(13.))
        .flex_shrink_0()
        .overflow_y_scrollbar()
        .gap_2()
        .when(scan_error || corrupt, |v| {
            let root = cx
                .global::<AppServices>()
                .data_dir()
                .path()
                .join("migrations");
            let msg = tr!(if scan_error {
                "migration.scan_failed"
            } else {
                "migration.scan_corrupt"
            });
            v.child(
                Alert::error("migration-journal-warning", msg)
                    .title(tr!("migration.recovery_title")),
            )
            .child(
                Button::new("migration-open-records")
                    .small()
                    .outline()
                    .label(tr!("migration.open_records"))
                    .on_click(move |_, w, cx| open_folder(root.clone(), w, cx)),
            )
        })
        .children(
            transactions
                .into_iter()
                .map(|tx| recovery_item(coordinator, stores, tx, cx)),
        );
    v_flex()
        .id("migration-recovery")
        .test_support()
        .w_full()
        .flex_shrink_0()
        .child(content)
        .into_any_element()
}

fn recovery_item(
    coordinator: &Entity<AppCoordinator>,
    stores: &AppStores,
    tx: MigrationTransaction,
    cx: &App,
) -> impl IntoElement + ParentElement + Styled {
    let id_str = tx.id.as_str().to_owned();
    let hint = migration_conflict(stores, &tx, cx)
        .err()
        .map(|err| wsldesktop_ui::error::render(&err));
    let busy = hint.is_some();
    let completing = tx.stage == MigrationStage::Completed || tx.is_finalization_pending();
    let backup = tx
        .staging_archive
        .as_deref()
        .and_then(|p| p.parent())
        .map(PathBuf::from);
    let (resume, rollback, resume_id) = (coordinator.clone(), coordinator.clone(), tx.id.clone());
    let rollback_tx = (
        tx.id.clone(),
        tx.distro_name.clone(),
        tx.source_path.clone(),
    );
    let body = tr!(
        if completing {
            "migration.finalize_body"
        } else {
            "migration.recovery_body"
        },
        name = &tx.distro_name
    );
    let resume_btn = Button::new(format!("migration-resume-{id_str}"))
        .small()
        .outline()
        .label(tr!(if completing {
            "migration.finalize"
        } else {
            "migration.resume"
        }))
        .disabled(busy)
        .when_some(hint.clone(), |b, h| b.tooltip(h))
        .on_click(move |_, w, cx| {
            if let Err(err) = resume.update(cx, |c, cx| c.resume_wsl_migration(&resume_id, cx)) {
                push_error(&err, w, cx);
            }
        });
    let rollback_btn = Button::new(format!("migration-rollback-{id_str}"))
        .small()
        .outline()
        .label(tr!("migration.rollback"))
        .disabled(busy || completing)
        .when_some(hint, |b, h| b.tooltip(h))
        .on_click(move |_, w, cx| {
            open_rollback_dialog(rollback.clone(), rollback_tx.clone(), w, cx)
        });
    let buttons = h_flex()
        .gap_2()
        .child(resume_btn)
        .child(rollback_btn)
        .when_some(backup, |v, backup| {
            v.child(
                Button::new(format!("migration-backup-{id_str}"))
                    .small()
                    .ghost()
                    .label(tr!("migration.open_backup"))
                    .on_click(move |_, w, cx| open_folder(backup.clone(), w, cx)),
            )
        });
    v_flex()
        .id(format!("migration-recovery-{id_str}"))
        .test_support()
        .gap_2()
        .child(
            Alert::error(format!("migration-recovery-alert-{id_str}"), body)
                .title(tr!("migration.recovery_title")),
        )
        .child(buttons)
}

fn open_rollback_dialog(
    coordinator: Entity<AppCoordinator>,
    (id, name, path): (MigrationId, String, PathBuf),
    window: &mut Window,
    cx: &mut App,
) {
    let width = window.rem_size() * 32.;
    window.open_dialog(cx, move |dialog, _, _| {
        let (commit, commit_id) = (coordinator.clone(), id.clone());
        let (keyboard, keyboard_id) = (coordinator.clone(), id.clone());
        let actions = h_flex()
            .justify_end()
            .gap_2()
            .child(cancel_dialog_button("migration-rollback-cancel"))
            .child(
                Button::new("migration-rollback-confirm")
                    .primary()
                    .label(tr!("migration.rollback_commit"))
                    .on_click(move |_, w, cx| {
                        if submit_rollback(&commit, &commit_id, w, cx) {
                            w.close_dialog(cx);
                        }
                    }),
            );
        let body = v_flex()
            .id("migration-rollback-dialog")
            .test_support()
            .gap_3()
            .child(tr!("migration.rollback_body", path = path.display()))
            .child(actions);
        dialog
            .title(tr!("migration.rollback_title", name = &name))
            .w(width)
            .child(body)
            .on_ok(move |_, w, cx| submit_rollback(&keyboard, &keyboard_id, w, cx))
    });
}

fn submit_rollback(
    coordinator: &Entity<AppCoordinator>,
    id: &MigrationId,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    match coordinator.update(cx, |c, cx| c.rollback_wsl_migration(id, cx)) {
        Ok(_) => true,
        Err(error) => {
            push_error(&error, window, cx);
            false
        }
    }
}

fn push_error(error: &DomainError, window: &mut Window, cx: &mut App) {
    window.push_notification(wsldesktop_ui::error::render(error), cx);
}

fn open_folder(path: PathBuf, window: &mut Window, cx: &mut App) {
    let host = cx.global::<AppServices>().host().clone();
    let receiver = spawn_io(move || host.open_path(&path));
    window
        .spawn(cx, async move |cx| {
            if let Ok(Err(error)) = receiver.recv().await {
                let _ = cx.update(|w, cx| push_error(&error, w, cx));
            }
        })
        .detach();
}
