use crate::{
    coordinator::{AppRuntime, AppStores},
    features::settings::{
        LeaveAction, LeaveDialogSpec, LocaleChanged, defer_update, open_unsaved_leave_dialog,
        recv_domain, test_col,
    },
    io::{pick_file_in, run_in},
    services::AppServices,
    shell::DirtyDraft,
};
use gpui_kit::{
    App, AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Subscription,
    Task, Window,
    assets::IconName,
    component::{
        Disableable,
        button::{Button, ButtonVariants},
        checkbox::Checkbox,
        h_flex,
        input::{Input, InputEvent, InputState},
    },
    prelude::FluentBuilder,
};
use std::path::{Path, PathBuf};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    ports::FilePickerRequest,
    wsl_config::WslConfigDocument,
};
use wsldesktop_ui::{
    primitives::{danger_text, heading_sm, muted_xs},
    tr,
};

pub(crate) struct InstallLocationEditor {
    id: &'static str,
    stores: AppStores,
    input: Entity<InputState>,
    saved: PathBuf,
    draft: Option<DirtyDraft>,
    sync: bool,
    expected: Option<Option<[u8; 32]>>,
    loading: bool,
    saving: bool,
    picking: bool,
    error: Option<DomainError>,
    operation: Option<Task<()>>,
    picker: Option<Task<()>>,
    subscriptions: Vec<Subscription>,
    pending_leave: Option<LeaveAction>,
}

impl InstallLocationEditor {
    pub(crate) fn new(
        id: &'static str,
        stores: AppStores,
        draft: Option<DirtyDraft>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let saved = stored_location(&stores, cx);
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(saved.display().to_string())
                .placeholder(tr!("wsl_install.root_placeholder"))
        });
        let subscriptions = vec![
            cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    if this.expected.is_some()
                        && !this
                            .error
                            .as_ref()
                            .is_some_and(|e| e.kind() == &ErrorKind::ConfigConflict)
                    {
                        this.error = None;
                    }
                    this.set_draft_dirty(this.is_dirty(cx));
                    cx.notify();
                }
            }),
            cx.observe(stores.wsl(), |_, _, cx| cx.notify()),
            cx.observe_in(stores.settings(), window, |this, _, window, cx| {
                if !this.is_dirty(cx) && !this.saving {
                    let saved = stored_location(&this.stores, cx);
                    if saved != this.saved {
                        this.saved = saved.clone();
                        this.set_input(&saved, window, cx);
                        this.reload(window, cx);
                    }
                }
                cx.notify();
            }),
            cx.subscribe_in(
                stores.settings(),
                window,
                |this, _, _: &LocaleChanged, window, cx| {
                    this.input.update(cx, |s, cx| {
                        s.set_placeholder(tr!("wsl_install.root_placeholder"), window, cx)
                    });
                    cx.notify();
                },
            ),
        ];
        let mut this = Self {
            id,
            stores,
            input,
            saved,
            draft,
            sync: true,
            expected: None,
            loading: false,
            saving: false,
            picking: false,
            error: None,
            operation: None,
            picker: None,
            subscriptions,
            pending_leave: None,
        };
        this.reload(window, cx);
        this
    }

    pub(crate) fn value(&self, cx: &App) -> PathBuf {
        PathBuf::from(self.input.read(cx).value().as_ref())
    }

    pub(crate) fn is_saving(&self) -> bool {
        self.saving
    }

    pub(crate) fn is_dirty(&self, cx: &App) -> bool {
        self.value(cx) != self.saved
    }

    fn set_input(&self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |s, cx| {
            s.set_value(path.display().to_string(), window, cx)
        });
    }

    fn set_draft_dirty(&self, dirty: bool) {
        if let Some(draft) = &self.draft {
            draft.set_dirty(dirty);
        }
    }

    fn set_saving_state(&mut self, saving: bool) {
        self.saving = saving;
        if let Some(draft) = &self.draft {
            draft.set_saving(saving || self.picking);
        }
    }

    fn sync_supported(&self, cx: &App) -> bool {
        self.stores
            .wsl()
            .read(cx)
            .capabilities()
            .has_install_path_config()
    }

    fn sync_blocked(&self, cx: &App) -> bool {
        self.sync && self.sync_supported(cx) && (self.loading || self.expected.is_none())
    }

    pub(crate) fn request_leave(
        &mut self,
        action: LeaveAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let invalid = self.validation(cx).is_err() || self.sync_blocked(cx);
        let (discard, save) = (cx.entity().downgrade(), cx.entity().downgrade());
        open_unsaved_leave_dialog(
            LeaveDialogSpec {
                saving: self.saving,
                dirty: self.is_dirty(cx),
                save_disabled: invalid,
                cancel_id: "install-location-leave-cancel",
                discard_id: "install-location-leave-discard",
                save_id: "install-location-leave-save",
            },
            action,
            move |window, cx| {
                discard
                    .update(cx, |this, cx| {
                        if this.saving {
                            false
                        } else {
                            this.discard(window, cx);
                            true
                        }
                    })
                    .unwrap_or(false)
            },
            move |action, window, cx| {
                if invalid {
                    return false;
                }
                defer_update(save.clone(), window, cx, |this, window, cx| {
                    this.pending_leave = Some(action);
                    this.save(window, cx);
                });
                true
            },
            window,
            cx,
        );
    }

    fn discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.saved = stored_location(&self.stores, cx);
        let saved = self.saved.clone();
        self.set_input(&saved, window, cx);
        self.pending_leave = None;
        self.set_draft_dirty(false);
        self.reload(window, cx);
        cx.notify();
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.loading = true;
        self.error = None;
        let host = cx.global::<AppServices>().host().clone();
        self.operation = Some(run_in(
            window,
            cx,
            move || host.load_wsl_config(),
            |this, result, _, cx| {
                this.loading = false;
                match result {
                    Ok(doc) => {
                        this.expected = Some(doc.as_ref().map(WslConfigDocument::fingerprint))
                    }
                    Err(error) => {
                        this.expected = None;
                        this.error = Some(error);
                    }
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    fn validation(&self, cx: &App) -> DomainResult<()> {
        WslConfigDocument::from_bytes(Vec::new())?.with_install_location(&self.value(cx))?;
        Ok(())
    }

    fn pick_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving || self.picking {
            return;
        }
        let current = self.value(cx);
        let directory = if current.is_absolute() && current.exists() {
            current
        } else if let Some(parent) = current.parent().filter(|p| p.exists()) {
            parent.to_path_buf()
        } else {
            cx.global::<AppServices>().data_dir().path().to_owned()
        };
        let request = FilePickerRequest::Folder {
            title: tr!("wsl_install.root"),
            directory,
        };
        self.picking = true;
        self.set_saving_state(self.saving);
        self.error = None;
        cx.notify();
        self.picker = Some(pick_file_in(
            request,
            window,
            cx,
            |this, result, window, cx| {
                this.picking = false;
                this.set_saving_state(this.saving);
                this.picker = None;
                match result {
                    Ok(Some(path)) => {
                        this.set_input(&path, window, cx);
                        this.set_draft_dirty(this.is_dirty(cx));
                        this.error = None;
                    }
                    Ok(None) => {}
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            },
        ));
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving || self.picking || self.validation(cx).is_err() || self.sync_blocked(cx) {
            self.pending_leave = None;
            return;
        }
        let sync = self.sync && self.sync_supported(cx);
        self.set_saving_state(true);
        self.error = None;
        let root = self.value(cx);
        let expected = self.expected.flatten();
        let receiver = if sync {
            let coordinator = cx.global::<AppRuntime>().coordinator().clone();
            match coordinator.update(cx, |c, cx| {
                c.save_install_location(root.clone(), expected, cx)
            }) {
                Ok(receiver) => receiver,
                Err(error) => {
                    self.set_saving_state(false);
                    self.pending_leave = None;
                    self.error = Some(error);
                    cx.notify();
                    return;
                }
            }
        } else {
            let (sender, receiver) = async_channel::bounded(1);
            let _ = sender.try_send(Ok(()));
            receiver
        };
        self.operation = Some(cx.spawn_in(window, async move |this, cx| {
            let result = recv_domain(receiver).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.set_saving_state(false);
                match result {
                    Ok(()) => {
                        this.saved = root.clone();
                        this.set_draft_dirty(false);
                        if !sync {
                            this.stores.settings().update(cx, |store, cx| {
                                store.update_preferences(
                                    |p| p.default_install_location = Some(root),
                                    cx,
                                );
                            });
                        }
                        this.reload(window, cx);
                        if let Some(action) = this.pending_leave.take() {
                            window.defer(cx, move |window, cx| action(window, cx));
                        }
                    }
                    Err(error) => {
                        this.pending_leave = None;
                        if error.kind() == &ErrorKind::ConfigConflict {
                            this.expected = None;
                        }
                        this.error = Some(error);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

fn stored_location(stores: &AppStores, cx: &App) -> PathBuf {
    stores
        .settings()
        .read(cx)
        .preferences()
        .default_install_location
        .clone()
        .unwrap_or_default()
}

impl Render for InstallLocationEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _ = &self.subscriptions;
        let supported = self.sync_supported(cx);
        let validation = self.validation(cx).err();
        let busy = self.saving || self.picking;
        let disabled = busy || validation.is_some() || !self.is_dirty(cx) || self.sync_blocked(cx);
        let error = validation
            .as_ref()
            .or(self.error.as_ref())
            .map(wsldesktop_ui::error::render);
        let input = Input::new(&self.input)
            .id(format!("{}-input", self.id))
            .flex_1()
            .min_w_0()
            .disabled(busy)
            .aria_label(tr!("wsl_install.root"));
        let browse = Button::new(format!("{}-browse", self.id))
            .outline()
            .icon(IconName::FolderOpen)
            .label(tr!("common.browse"))
            .disabled(busy)
            .on_click(cx.listener(|this, _, window, cx| this.pick_folder(window, cx)));
        let save = Button::new(format!("{}-save", self.id))
            .outline()
            .icon(IconName::Check)
            .loading(self.saving)
            .label(tr!("wsl_install.save_root"))
            .disabled(disabled)
            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx)));
        test_col(self.id)
            .w_full()
            .min_w_0()
            .gap_2()
            .child(heading_sm(tr!("wsl_install.root"), cx))
            .child(h_flex().gap_2().child(input).child(browse).child(save))
            .child(muted_xs(tr!("wsl_install.root_guidance"), cx))
            .when(supported, |view| {
                view.child(
                    Checkbox::new(format!("{}-sync", self.id))
                        .label(tr!("wsl_install.sync_config"))
                        .checked(self.sync)
                        .disabled(self.saving)
                        .on_click(cx.listener(|this, checked, _, cx| {
                            this.sync = *checked;
                            cx.notify();
                        })),
                )
            })
            .when_some(error, |view, error| view.child(danger_text(error, cx)))
            .when(supported && self.error.is_some(), |view| {
                view.child(
                    Button::new(format!("{}-reload", self.id))
                        .ghost()
                        .label(tr!("wsl_install.reload_config"))
                        .disabled(self.loading || self.saving)
                        .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx))),
                )
            })
    }
}
