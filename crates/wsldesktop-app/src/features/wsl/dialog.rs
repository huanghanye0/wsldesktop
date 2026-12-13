use super::view::command_label;
use crate::{
    coordinator::{AppCoordinator, AppStores},
    features::settings::LocaleChanged,
    io::{pick_file_in, run_in, spawn_io},
    services::AppServices,
};
use gpui_kit::{
    App, AppContext, Context, Div, ElementId, Entity, IntoElement, Render, SharedString,
    Subscription, Task, Window,
    assets::IconName,
    base::TestSupportExt,
    component::{
        ActiveTheme, Disableable, Selectable, Sizable, WindowExt,
        button::{Button, ButtonVariants},
        h_flex,
        input::{Input, InputEvent, InputState},
        tooltip::Tooltip,
        v_flex,
    },
    div,
    prelude::*,
};
use std::{path::PathBuf, time::Duration};
use wsldesktop_core::{
    error::{DomainError, DomainResult},
    ports::{DistroState, ElevatedAction, FilePickerRequest, LegacyCompactionSupport, WslDistro},
    wsl_lifecycle::{DistroCommand, ExportFormat, WslConfirmation, default_export_format},
};
use wsldesktop_ui::{
    primitives::{
        StatusTone, cancel_dialog_button, dialog_actions, error_text, muted_sm,
        render_status_banner, warning_text,
    },
    tr,
};

#[derive(Clone)]
pub(crate) enum DialogAction {
    Distro(Box<WslDistro>, DistroCommand),
    Shutdown,
    Elevate(ElevatedAction),
}

pub(crate) fn open_dialog(
    coordinator: Entity<AppCoordinator>,
    action: DialogAction,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| WslDialog::new(coordinator, action, window, cx));
    let width = window.rem_size() * 32.;
    window.open_dialog(cx, move |dialog, _, cx| {
        let title = match &view.read(cx).action {
            DialogAction::Distro(d, cmd) => format!("{} — {}", command_label(*cmd), d.name),
            DialogAction::Shutdown => tr!("wsl.shutdown"),
            DialogAction::Elevate(ElevatedAction::EnableWslFeatures) => tr!("wsl.enable"),
            DialogAction::Elevate(_) => tr!("wsl.update"),
        };
        let submit = view.downgrade();
        dialog
            .title(title)
            .w(width)
            .child(view.clone())
            .on_ok(move |_, w, cx| {
                let _ = submit.update(cx, |this, cx| this.confirm(w, cx));
                false
            })
    });
}

#[derive(Default)]
pub(super) struct ValidationState {
    pub(super) valid: bool,
    pub(super) checking: bool,
    pub(super) error: Option<DomainError>,
    pub(super) epoch: u64,
    pub(super) task: Option<Task<()>>,
}

impl ValidationState {
    pub(super) fn begin(&mut self) -> u64 {
        self.valid = false;
        self.error = None;
        self.epoch = self.epoch.wrapping_add(1);
        self.epoch
    }

    pub(super) fn finish<E: 'static, T>(
        &mut self,
        epoch: u64,
        result: DomainResult<T>,
        cx: &mut Context<E>,
    ) -> Option<T> {
        if self.epoch != epoch {
            return None;
        }
        self.checking = false;
        self.valid = result.is_ok();
        let value = match result {
            Ok(v) => {
                self.error = None;
                Some(v)
            }
            Err(e) => {
                self.error = Some(e);
                None
            }
        };
        cx.notify();
        value
    }
}

struct WslDialog {
    coordinator: Entity<AppCoordinator>,
    stores: AppStores,
    action: DialogAction,
    typed: Entity<InputState>,
    name: Entity<InputState>,
    path: Entity<InputState>,
    format: ExportFormat,
    validation: ValidationState,
    legacy: Option<LegacyCompactionSupport>,
    busy: bool,
    picker: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl WslDialog {
    fn new(
        coordinator: Entity<AppCoordinator>,
        action: DialogAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let stores = coordinator.read(cx).stores().clone();
        let (initial_name, format) = match &action {
            DialogAction::Distro(d, _) => (
                format!("{}-copy", d.name),
                default_export_format(d.version, stores.wsl().read(cx).capabilities()),
            ),
            _ => (String::new(), ExportFormat::Tar),
        };
        let initial_path = stores
            .settings()
            .read(cx)
            .preferences()
            .default_install_location
            .as_ref()
            .map(|p| p.join(&initial_name).display().to_string())
            .unwrap_or_default();
        let typed = text_input(tr!("wsl.type_name"), "", window, cx);
        let name = text_input(tr!("wsl.clone_name"), &initial_name, window, cx);
        let path = text_input(tr!("wsl.clone_path"), &initial_path, window, cx);
        let _subscriptions = vec![
            cx.subscribe_in(&typed, window, |_, _, _: &InputEvent, _, cx| cx.notify()),
            on_input_change(&name, window, cx, Self::validate_destination),
            on_input_change(&path, window, cx, Self::validate_destination),
            cx.subscribe_in(
                stores.settings(),
                window,
                |this, _, _: &LocaleChanged, w, cx| {
                    set_placeholders(
                        &[
                            (&this.typed, tr!("wsl.type_name")),
                            (&this.name, tr!("wsl.clone_name")),
                            (&this.path, tr!("wsl.clone_path")),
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
            action,
            typed,
            name,
            path,
            format,
            validation: ValidationState::default(),
            legacy: None,
            busy: false,
            picker: None,
            _subscriptions,
        };
        match this.action {
            DialogAction::Distro(_, DistroCommand::Clone) => this.validate_destination(window, cx),
            DialogAction::Distro(_, DistroCommand::Compact) if !this.has_native_compact(cx) => {
                this.check_legacy(window, cx);
            }
            _ => {}
        }
        this
    }

    fn has_native_compact(&self, cx: &App) -> bool {
        self.stores
            .wsl()
            .read(cx)
            .capabilities()
            .has_native_compact()
    }

    fn check_legacy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.validation.checking = true;
        let host = cx.global::<AppServices>().host().clone();
        self.validation.task = Some(run_in(
            window,
            cx,
            move || host.legacy_compaction_support(),
            |this, result, _, cx| {
                this.validation.checking = false;
                match result {
                    Ok(support) => this.legacy = Some(support),
                    Err(error) => this.validation.error = Some(error),
                }
                cx.notify();
            },
        ));
    }

    fn validate_destination(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let epoch = self.validation.begin();
        self.validation.checking = true;
        let name = self.name.read(cx).value().to_string();
        let path = PathBuf::from(self.path.read(cx).value().as_ref());
        let gateway = cx.global::<AppServices>().wsl().clone();
        self.validation.task = Some(run_debounced_validation(
            window,
            cx,
            move || gateway.validate_clone_destination(&name, &path),
            move |this, res, _, cx| {
                this.validation.finish(epoch, res, cx);
            },
        ));
        cx.notify();
    }

    fn confirmation(&self, cx: &App) -> WslConfirmation {
        let mut c = WslConfirmation::default();
        match &self.action {
            DialogAction::Distro(d, cmd) => {
                if d.state == DistroState::Running
                    || *cmd == DistroCommand::Compact && !self.has_native_compact(cx)
                {
                    c = c.with_interruption();
                }
                if *cmd == DistroCommand::OpenGuestFiles && d.state == DistroState::Stopped {
                    c = c.with_wakeup();
                }
                if *cmd == DistroCommand::Compact && d.is_sparse {
                    c = c.with_sparse_compaction();
                }
                if *cmd == DistroCommand::Unregister {
                    c = c.with_typed_name(self.typed.read(cx).value().to_string());
                }
            }
            DialogAction::Shutdown => c = c.with_interruption(),
            DialogAction::Elevate(_) => {}
        }
        c
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_confirmable(cx) {
            return;
        }
        let confirmation = self.confirmation(cx);
        if let DialogAction::Distro(distro, DistroCommand::Export) = self.action.clone() {
            return self.pick_export(*distro, confirmation, window, cx);
        }
        let (action, native) = (self.action.clone(), self.has_native_compact(cx));
        let name = self.name.read(cx).value().to_string();
        let path = PathBuf::from(self.path.read(cx).value().as_ref());
        let result = self.coordinator.update(cx, |c, cx| match action {
            DialogAction::Distro(d, DistroCommand::Clone) => {
                c.clone_wsl(*d, name, path, confirmation, cx).map(|_| ())
            }
            DialogAction::Distro(d, DistroCommand::Compact) => {
                c.compact_wsl(*d, native, confirmation, cx).map(|_| ())
            }
            DialogAction::Distro(d, cmd) => c.instant_wsl(*d, cmd, confirmation, cx),
            DialogAction::Shutdown => c.shutdown_wsl(confirmation, cx),
            DialogAction::Elevate(act) => c.elevate_wsl(act, cx).map(|_| ()),
        });
        self.accept_result(result, window, cx);
    }

    fn is_confirmable(&self, cx: &App) -> bool {
        if self.busy || self.validation.checking {
            return false;
        }
        match &self.action {
            DialogAction::Distro(_, DistroCommand::Clone) => self.validation.valid,
            DialogAction::Distro(d, DistroCommand::Unregister) => {
                self.typed.read(cx).value().as_ref() == d.name
            }
            DialogAction::Distro(_, DistroCommand::Compact) if !self.has_native_compact(cx) => {
                self.legacy == Some(LegacyCompactionSupport::Available)
            }
            _ => true,
        }
    }

    fn accept_result(
        &mut self,
        result: DomainResult<()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        match result {
            Ok(()) => window.close_dialog(cx),
            Err(error) => {
                self.validation.error = Some(error);
                cx.notify();
            }
        }
    }

    fn pick_export(
        &mut self,
        distro: WslDistro,
        confirmation: WslConfirmation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        self.validation.error = None;
        cx.notify();
        let format = self.format;
        let request = FilePickerRequest::Export {
            title: tr!("wsl.export"),
            directory: cx.global::<AppServices>().data_dir().path().into(),
            file_name: format!("{}.{}", distro.name, format.extension()),
            format,
        };
        self.picker = Some(pick_file_in(
            request,
            window,
            cx,
            move |this, res, w, cx| match res {
                Ok(Some(path)) => {
                    let r = this.coordinator.update(cx, |c, cx| {
                        c.export_wsl(distro, path, format, confirmation, cx)
                            .map(|_| ())
                    });
                    this.accept_result(r, w, cx);
                }
                Ok(None) => {
                    this.busy = false;
                    cx.notify();
                }
                Err(err) => this.accept_result(Err(err), w, cx),
            },
        ));
    }

    fn pick_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        cx.notify();
        let directory = self
            .stores
            .settings()
            .read(cx)
            .preferences()
            .default_install_location
            .clone()
            .unwrap_or_else(|| cx.global::<AppServices>().data_dir().path().into());
        let request = FilePickerRequest::Folder {
            title: tr!("wsl.clone_path"),
            directory,
        };
        self.picker = Some(pick_file_in(request, window, cx, |this, res, w, cx| {
            this.busy = false;
            match res {
                Ok(Some(path)) => {
                    set_input_value(&this.path, path.display().to_string(), w, cx);
                    this.validate_destination(w, cx);
                }
                Ok(None) => {}
                Err(err) => this.validation.error = Some(err),
            }
            cx.notify();
        }));
    }

    fn running_distros(&self, legacy: bool, cx: &App) -> Vec<String> {
        if matches!(self.action, DialogAction::Shutdown) || legacy {
            return self
                .stores
                .wsl()
                .read(cx)
                .snapshot()
                .distros
                .iter()
                .filter(|d| d.state == DistroState::Running)
                .map(|d| d.name.clone())
                .collect();
        }
        let interrupts = |cmd: DistroCommand| {
            matches!(
                cmd,
                DistroCommand::Stop
                    | DistroCommand::Restart
                    | DistroCommand::Export
                    | DistroCommand::Clone
                    | DistroCommand::Compact
                    | DistroCommand::Unregister
            )
        };
        match &self.action {
            DialogAction::Distro(d, cmd) if d.state == DistroState::Running && interrupts(*cmd) => {
                vec![d.name.clone()]
            }
            _ => Vec::new(),
        }
    }
}

impl Render for WslDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (distro, command) = match &self.action {
            DialogAction::Distro(d, cmd) => (Some(d.as_ref()), Some(*cmd)),
            _ => (None, None),
        };
        let unregister = command == Some(DistroCommand::Unregister);
        let legacy = command == Some(DistroCommand::Compact) && !self.has_native_compact(cx);
        let title = match &self.action {
            DialogAction::Distro(_, DistroCommand::Export) => tr!("wsl.choose_save_location"),
            DialogAction::Distro(_, DistroCommand::Unregister) => tr!("wsl.unregister_commit"),
            DialogAction::Distro(_, cmd) => command_label(*cmd).trim_end_matches('…').to_string(),
            DialogAction::Shutdown => tr!("wsl.shutdown_commit"),
            DialogAction::Elevate(ElevatedAction::EnableWslFeatures) => {
                tr!("wsl.enable").trim_end_matches('…').to_string()
            }
            DialogAction::Elevate(_) => tr!("wsl.update").trim_end_matches('…').to_string(),
        };
        let running = self.running_distros(legacy, cx);
        let actions = dialog_actions(cx)
            .child(cancel_dialog_button("wsl-dialog-cancel").disabled(self.busy))
            .child(
                Button::new("wsl-dialog-confirm")
                    .primary()
                    .when(unregister, |b| b.danger())
                    .label(title)
                    .disabled(!self.is_confirmable(cx))
                    .on_click(cx.listener(|this, _, w, cx| this.confirm(w, cx))),
            );
        let mut root = v_flex().id("wsl-dialog").test_support().w_full().gap_3();
        if !running.is_empty() {
            let msg = tr!("wsl.interruption", names = running.join(", "));
            root = root.child(render_status_banner(
                "wsl-interruption",
                StatusTone::Warning,
                msg,
                cx,
            ));
        }
        if matches!(self.action, DialogAction::Shutdown) || legacy {
            root = root.child(tr!("wsl.shutdown_body"));
        }
        if command == Some(DistroCommand::OpenGuestFiles)
            && distro.is_some_and(|d| d.state == DistroState::Stopped)
        {
            root = root.child(tr!("wsl.wakeup"));
        }
        match command {
            Some(DistroCommand::Unregister) => {
                let d = distro.unwrap();
                let path = d
                    .base_path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| tr!("common.not_available"));
                let usage = d
                    .allocated_bytes
                    .map(wsldesktop_ui::task::bytes)
                    .unwrap_or_else(|| tr!("common.not_available"));
                let tip = path.clone();
                let path_box = div()
                    .id("wsl-unregister-path")
                    .test_support()
                    .aria_label(path.clone())
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_sm()
                    .px_3()
                    .py_2()
                    .bg(cx.theme().muted)
                    .rounded(cx.theme().radius)
                    .truncate()
                    .child(path)
                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx));
                let warn = render_status_banner(
                    "wsl-unregister-warning",
                    StatusTone::Danger,
                    tr!("wsl.unregister_body", name = &d.name),
                    cx,
                );
                root = root
                    .child(warn)
                    .child(div().text_sm().child(tr!("wsl.install_folder_label")))
                    .child(path_box)
                    .child(
                        div()
                            .text_sm()
                            .child(tr!("wsl.physical_usage", value = usage)),
                    )
                    .child(
                        Input::new(&self.typed)
                            .id("wsl-typed-name")
                            .aria_label(tr!("wsl.unregister_commit")),
                    );
            }
            Some(DistroCommand::Clone) => {
                let browse = browse_button("wsl-pick-folder", tr!("wsl.browse"), self.busy)
                    .small()
                    .on_click(cx.listener(|this, _, w, cx| this.pick_folder(w, cx)));
                root = root
                    .child(tr!("wsl.clone_body"))
                    .child(labeled_input(
                        tr!("wsl.clone_name"),
                        "wsl-clone-name",
                        &self.name,
                        false,
                    ))
                    .child(div().text_sm().child(tr!("wsl.clone_path")))
                    .child(path_browse_row(
                        "wsl-clone-path",
                        &self.path,
                        tr!("wsl.clone_path"),
                        false,
                        browse,
                    ));
            }
            Some(DistroCommand::Export) => {
                let allow_vhd = default_export_format(
                    distro.unwrap().version,
                    self.stores.wsl().read(cx).capabilities(),
                ) == ExportFormat::Vhd;
                let formats = [ExportFormat::Vhd, ExportFormat::Tar, ExportFormat::TarGz]
                    .into_iter()
                    .filter(|f| *f != ExportFormat::Vhd || allow_vhd)
                    .map(|format| {
                        Button::new(format!("wsl-format-{}", format.extension()))
                            .small()
                            .outline()
                            .selected(self.format == format)
                            .label(format.extension())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.format = format;
                                cx.notify();
                            }))
                    });
                root = root
                    .child(tr!("wsl.export_body"))
                    .child(h_flex().gap_2().children(formats));
            }
            Some(DistroCommand::Compact) => {
                root = root.child(tr!("wsl.compact_body"));
                if distro.is_some_and(|d| d.is_sparse) {
                    root = root.child(warning_text(tr!("wsl.sparse_body"), cx));
                }
                if legacy {
                    let key = if self.legacy == Some(LegacyCompactionSupport::Available) {
                        "wsl.legacy_body"
                    } else {
                        "wsl.upgrade_body"
                    };
                    root = root.child(tr!(key));
                }
            }
            _ => {}
        }
        if matches!(self.action, DialogAction::Elevate(_)) {
            root = root.child(tr!("wsl.uac_body"));
        }
        if self.validation.checking {
            root = root.child(muted_sm(tr!("wsl.checking"), cx));
        }
        if let Some(err) = self.validation.error.as_ref() {
            root = root.child(dialog_error("wsl-dialog-error", err, cx));
        }
        root.child(actions)
    }
}

pub(super) fn text_input<E: 'static>(
    placeholder: impl Into<SharedString>,
    initial: &str,
    window: &mut Window,
    cx: &mut Context<E>,
) -> Entity<InputState> {
    let placeholder = placeholder.into();
    let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
    if !initial.is_empty() {
        set_input_value(&input, initial.to_owned(), window, cx);
    }
    input
}

pub(super) fn set_input_value(
    input: &Entity<InputState>,
    value: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) {
    let value = value.into();
    input.update(cx, |s, cx| s.set_value(value, window, cx));
}

pub(super) fn set_placeholders(
    entries: &[(&Entity<InputState>, String)],
    window: &mut Window,
    cx: &mut App,
) {
    for (input, text) in entries {
        let text: SharedString = text.clone().into();
        input.update(cx, |s, cx| s.set_placeholder(text, window, cx));
    }
}

pub(super) fn on_input_change<E: 'static>(
    input: &Entity<InputState>,
    window: &mut Window,
    cx: &mut Context<E>,
    mut on_change: impl FnMut(&mut E, &mut Window, &mut Context<E>) + 'static,
) -> Subscription {
    cx.subscribe_in(input, window, move |this, _, event: &InputEvent, w, cx| {
        if matches!(event, InputEvent::Change) {
            on_change(this, w, cx);
        }
    })
}

pub(super) fn run_debounced_validation<E: 'static, T: Send + 'static>(
    window: &mut Window,
    cx: &mut Context<E>,
    work: impl FnOnce() -> T + Send + 'static,
    on_done: impl FnOnce(&mut E, T, &mut Window, &mut Context<E>) + 'static,
) -> Task<()> {
    cx.spawn_in(window, async move |this, cx| {
        cx.background_executor()
            .timer(Duration::from_millis(250))
            .await;
        let receiver = spawn_io(work);
        if let Ok(result) = receiver.recv().await {
            let _ = this.update_in(cx, |this, w, cx| on_done(this, result, w, cx));
        }
    })
}

pub(super) fn dialog_error(
    id: impl Into<ElementId>,
    error: &DomainError,
    cx: &App,
) -> impl IntoElement + ParentElement + Styled {
    error_text(error, cx).id(id).test_support()
}

pub(super) fn labeled_input(
    label: impl Into<SharedString>,
    id: impl Into<ElementId>,
    state: &Entity<InputState>,
    readonly: bool,
) -> Div {
    let label = label.into();
    v_flex()
        .gap_2()
        .child(div().text_sm().child(label.clone()))
        .child(
            Input::new(state)
                .id(id)
                .readonly(readonly)
                .aria_label(label),
        )
}

pub(super) fn browse_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    disabled: bool,
) -> Button {
    Button::new(id)
        .outline()
        .icon(IconName::FolderOpen)
        .label(label)
        .disabled(disabled)
}

pub(super) fn path_browse_row(
    input_id: impl Into<ElementId>,
    state: &Entity<InputState>,
    aria_label: impl Into<SharedString>,
    readonly: bool,
    browse: Button,
) -> Div {
    let input = Input::new(state)
        .id(input_id)
        .readonly(readonly)
        .flex_1()
        .min_w_0()
        .aria_label(aria_label);
    h_flex().gap_2().child(input).child(browse)
}
