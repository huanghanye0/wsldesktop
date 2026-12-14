use super::{
    dialog::{
        ValidationState, browse_button, dialog_error, labeled_input, on_input_change,
        path_browse_row, run_debounced_validation, set_input_value, set_placeholders, text_input,
    },
    workflow::io_error,
};
use crate::{
    coordinator::{AppCoordinator, AppStores},
    features::settings::{LocaleChanged, install_location::InstallLocationEditor},
    io::{pick_file_in, run_in},
    services::AppServices,
    shell::DirtyDraft,
};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, IntoElement, Render, SharedString, Subscription,
    Task, Window,
    assets::IconName,
    base::TestSupportExt,
    component::{
        ActiveTheme, Disableable, IndexPath, Selectable, Sizable, WindowExt,
        button::{Button, ButtonVariants},
        checkbox::Checkbox,
        h_flex,
        input::InputState,
        scroll::ScrollableElement,
        select::{SearchableVec, Select, SelectEvent, SelectState},
        v_flex,
    },
    div,
    prelude::*,
};
use std::path::PathBuf;
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind, IoOperation, ValidationCode},
    migration::WslVersion,
    ports::{FilePickerRequest, WslDistro, WslEnvironment},
    task::{CancellationKind, TaskId, TaskState},
    wsl_install::{
        ImportFormat, InstallOptions, OnlineDistro, OnlinePackage, SpacePreflight,
        import_action_with_options, suggest_name,
    },
    wsl_lifecycle::{DistroCommand, WslConfirmation},
};
use wsldesktop_ui::{
    primitives::{
        StatusTone, cancel_dialog_button, dialog_actions, disclosure_button, error_text,
        form_section, muted_sm, render_status_banner,
    },
    tr,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum InstallRequested {
    Online,
    Local,
}

pub(crate) fn open_install_dialog(
    coordinator: Entity<AppCoordinator>,
    mode: InstallRequested,
    draft: DirtyDraft,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| InstallDialog::new(coordinator, mode, draft, window, cx));
    let width = window.rem_size() * 32.;
    window.open_dialog(cx, move |dialog, _, _| {
        let (confirm, cancel) = (view.downgrade(), view.downgrade());
        dialog
            .title(tr!("wsl_install.title"))
            .w(width)
            .centered()
            .child(view.clone())
            .on_ok(move |_, w, cx| {
                let _ = confirm.update(cx, |this, cx| this.confirm(w, cx));
                false
            })
            .on_cancel(move |_, _, cx| {
                cancel
                    .upgrade()
                    .is_none_or(|v| !v.read(cx).root.read(cx).is_saving())
            })
    });
}

#[derive(Default)]
struct InstallState {
    advanced: bool,
    in_place: bool,
    in_place_confirmed: bool,
    copy_location: Option<String>,
    space_warning: bool,
    task_id: Option<TaskId>,
    online: Vec<OnlineDistro>,
    selected_online: Option<String>,
    file: Option<PathBuf>,
    suggested: String,
    loading: bool,
    picking: bool,
    source_error: Option<DomainError>,
    source_epoch: u64,
    validation: ValidationState,
    loader: Option<Task<()>>,
    picker: Option<Task<()>>,
}

struct InstallDialog {
    coordinator: Entity<AppCoordinator>,
    stores: AppStores,
    mode: InstallRequested,
    root: Entity<InstallLocationEditor>,
    name: Entity<InputState>,
    location: Entity<InputState>,
    source: Entity<InputState>,
    catalog: Entity<SelectState<SearchableVec<SharedString>>>,
    versions: Entity<SelectState<SearchableVec<SharedString>>>,
    version: WslVersion,
    vhd_size: Entity<InputState>,
    automatic_path: Option<String>,
    state: InstallState,
    _subscriptions: Vec<Subscription>,
}

impl InstallDialog {
    fn new(
        coordinator: Entity<AppCoordinator>,
        mode: InstallRequested,
        draft: DirtyDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let stores = coordinator.read(cx).stores().clone();
        let version = stores
            .wsl()
            .read(cx)
            .snapshot()
            .default_version
            .unwrap_or(WslVersion::Wsl2);
        let root = cx.new(|cx| {
            InstallLocationEditor::new(
                "wizard-install-root",
                stores.clone(),
                Some(draft),
                window,
                cx,
            )
        });
        let name = text_input(tr!("wsl_install.name_placeholder"), "", window, cx);
        let location = text_input(tr!("wsl_install.location_placeholder"), "", window, cx);
        let source = cx.new(|cx| InputState::new(window, cx));
        let vhd_size = text_input(tr!("wsl_install.vhd_size_placeholder"), "", window, cx);
        let catalog =
            cx.new(|cx| SelectState::new(SearchableVec::new(Vec::new()), None, window, cx));
        let version_ix = Some(IndexPath::new(0).row(usize::from(version != WslVersion::Wsl1)));
        let versions = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(vec!["WSL 1".into(), "WSL 2".into()]),
                version_ix,
                window,
                cx,
            )
        });
        let _subscriptions = vec![
            on_input_change(&vhd_size, window, cx, Self::validate),
            on_input_change(&name, window, cx, Self::sync_path),
            on_input_change(&location, window, cx, |this, w, cx| {
                if this.automatic_path.as_deref() != Some(this.location.read(cx).value().as_ref()) {
                    this.automatic_path = None;
                }
                this.validate(w, cx);
            }),
            cx.observe_in(&root, window, |this, _, w, cx| this.sync_path(w, cx)),
            cx.subscribe_in(
                &catalog,
                window,
                |this, _, event: &SelectEvent<SearchableVec<SharedString>>, w, cx| {
                    let SelectEvent::Confirm(value) = event;
                    this.state.selected_online = value
                        .as_ref()
                        .and_then(|v| {
                            this.state
                                .online
                                .iter()
                                .find(|d| catalog_label(d) == v.as_ref())
                        })
                        .map(|d| d.name().to_owned());
                    if let Some(name) = this.state.selected_online.clone() {
                        this.suggest(&name, w, cx);
                    }
                    this.validate(w, cx);
                },
            ),
            cx.subscribe_in(
                &versions,
                window,
                |this, _, event: &SelectEvent<SearchableVec<SharedString>>, w, cx| {
                    let SelectEvent::Confirm(value) = event;
                    this.version = if value.as_ref().is_some_and(|v| v.as_ref() == "WSL 1") {
                        WslVersion::Wsl1
                    } else {
                        WslVersion::Wsl2
                    };
                    this.validate(w, cx);
                },
            ),
            cx.observe(stores.wsl(), |_, _, cx| cx.notify()),
            cx.observe(stores.tasks(), |_, _, cx| cx.notify()),
            cx.subscribe_in(
                stores.settings(),
                window,
                |this, _, _: &LocaleChanged, w, cx| {
                    set_placeholders(
                        &[
                            (&this.name, tr!("wsl_install.name_placeholder")),
                            (&this.location, tr!("wsl_install.location_placeholder")),
                            (&this.vhd_size, tr!("wsl_install.vhd_size_placeholder")),
                        ],
                        w,
                        cx,
                    );
                    this.validate(w, cx);
                    cx.notify();
                },
            ),
        ];
        let mut this = Self {
            coordinator,
            stores,
            mode,
            root,
            name,
            location,
            source,
            catalog,
            versions,
            version,
            vhd_size,
            automatic_path: Some(String::new()),
            state: InstallState::default(),
            _subscriptions,
        };
        if mode == InstallRequested::Online {
            this.load_catalog(false, window, cx);
        }
        this
    }

    fn selected(&self) -> Option<&OnlineDistro> {
        self.state
            .selected_online
            .as_ref()
            .and_then(|name| self.state.online.iter().find(|d| d.name() == name))
    }

    fn local_format(&self) -> Option<ImportFormat> {
        (self.mode == InstallRequested::Local)
            .then_some(self.state.file.as_deref())
            .flatten()
            .and_then(|path| ImportFormat::from_path(path).ok())
    }

    fn switch_mode(&mut self, mode: InstallRequested, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.in_place {
            self.set_in_place(false, window, cx);
        }
        self.mode = mode;
        self.state.source_epoch = self.state.source_epoch.wrapping_add(1);
        self.state.loading = false;
        self.state.picking = false;
        self.state.validation.error = None;
        self.state.source_error = None;
        if mode == InstallRequested::Online && self.state.online.is_empty() {
            self.load_catalog(false, window, cx);
        }
        self.validate(window, cx);
        cx.notify();
    }

    fn suggest(&mut self, seed: &str, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.name.read(cx).value();
        if current.is_empty() || current.as_ref() == self.state.suggested {
            self.state.suggested =
                suggest_name(seed, &self.stores.wsl().read(cx).snapshot().distros);
            set_input_value(&self.name, self.state.suggested.clone(), window, cx);
            self.sync_path(window, cx);
        }
    }

    fn sync_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.in_place {
            return self.validate(window, cx);
        }
        if self.automatic_path.as_deref() != Some(self.location.read(cx).value().as_ref()) {
            self.automatic_path = None;
        }
        if let Some(last) = &self.automatic_path {
            let path = self
                .root
                .read(cx)
                .value(cx)
                .join(self.name.read(cx).value().as_ref())
                .display()
                .to_string();
            if path != *last {
                self.automatic_path = Some(path.clone());
                set_input_value(&self.location, path, window, cx);
            }
        }
        self.validate(window, cx);
    }

    fn validate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let epoch = self.state.validation.begin();
        self.state.space_warning = false;
        let options = match self.options(cx) {
            Ok(options) => options,
            Err(error) => {
                self.state.validation.error = Some(error);
                self.state.validation.checking = false;
                return cx.notify();
            }
        };
        let name = self.name.read(cx).value().to_string();
        let has_source = match self.mode {
            InstallRequested::Local => self.state.file.is_some(),
            InstallRequested::Online => self.selected().is_some(),
        };
        if name.is_empty() || !has_source {
            self.state.validation.checking = false;
            return cx.notify();
        }
        let path = PathBuf::from(self.location.read(cx).value().as_ref());
        let file = (self.mode == InstallRequested::Local)
            .then(|| self.state.file.clone())
            .flatten();
        if let Some(file) = &file
            && let Err(error) = import_action_with_options(
                &name,
                &path,
                file,
                self.version,
                self.stores.wsl().read(cx).capabilities(),
                options,
            )
        {
            self.state.validation.error = Some(error);
            self.state.validation.checking = false;
            return cx.notify();
        }
        self.state.validation.checking = true;
        let gateway = cx.global::<AppServices>().wsl().clone();
        self.state.validation.task = Some(run_debounced_validation(
            window,
            cx,
            move || {
                if options.is_in_place() {
                    gateway.validate_in_place_destination(&name, file.as_ref().unwrap())?;
                } else {
                    gateway.validate_clone_destination(&name, &path)?;
                }
                let space = if let Some(file) = &file {
                    let bytes = std::fs::metadata(file)
                        .map_err(|e| io_error(file, IoOperation::Read, &e))?
                        .len();
                    SpacePreflight::import(
                        ImportFormat::from_path(file)?,
                        bytes,
                        options.is_in_place(),
                    )
                } else {
                    SpacePreflight::online()
                };
                space.check(gateway.available_disk_space(&path)?)
            },
            move |this, result, _, cx| {
                if let Some(warn) = this.state.validation.finish(epoch, result, cx) {
                    this.state.space_warning = warn;
                }
            },
        ));
        cx.notify();
    }

    fn load_catalog(&mut self, refresh: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.state.loading = true;
        self.state.source_error = None;
        let epoch = self.state.source_epoch;
        let gateway = cx.global::<AppServices>().wsl().clone();
        let work = move || {
            if refresh {
                gateway.refresh_online_distros()
            } else {
                gateway.online_distros()
            }
        };
        self.state.loader = Some(run_in(window, cx, work, move |this, result, w, cx| {
            if this.state.source_epoch != epoch {
                return;
            }
            this.state.loading = false;
            match result {
                Ok(distros) => {
                    this.state.selected_online = distros.first().map(|d| d.name().to_owned());
                    let items: Vec<SharedString> =
                        distros.iter().map(|d| catalog_label(d).into()).collect();
                    let selected = this
                        .state
                        .selected_online
                        .as_ref()
                        .map(|_| IndexPath::new(0).row(0));
                    this.state.online = distros;
                    this.catalog.update(cx, |s, cx| {
                        s.set_items(SearchableVec::new(items), w, cx);
                        s.set_selected_index(selected, w, cx);
                    });
                    if let Some(name) = this.state.selected_online.clone() {
                        this.suggest(&name, w, cx);
                    }
                }
                Err(error) => this.state.source_error = Some(error),
            }
            this.validate(w, cx);
            cx.notify();
        }));
        cx.notify();
    }

    fn pick_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.picking = true;
        self.state.source_error = None;
        self.state.source_epoch = self.state.source_epoch.wrapping_add(1);
        let epoch = self.state.source_epoch;
        let request = FilePickerRequest::Import {
            title: tr!("wsl_install.local_source_title"),
            directory: self.root.read(cx).value(cx),
        };
        self.state.picker = Some(pick_file_in(
            request,
            window,
            cx,
            move |this, result, w, cx| {
                if this.state.source_epoch != epoch {
                    return;
                }
                this.state.picking = false;
                match result {
                    Ok(Some(path)) => {
                        if this.state.in_place {
                            this.set_in_place(false, w, cx);
                        }
                        set_input_value(&this.source, path.display().to_string(), w, cx);
                        if ImportFormat::from_path(&path).ok() == Some(ImportFormat::Vhdx) {
                            this.version = WslVersion::Wsl2;
                            this.versions.update(cx, |s, cx| {
                                s.set_selected_index(Some(IndexPath::new(0).row(1)), w, cx)
                            });
                        }
                        let seed = path
                            .file_stem()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned();
                        this.state.file = Some(path);
                        this.suggest(&seed, w, cx);
                        this.validate(w, cx);
                    }
                    Ok(None) => {}
                    Err(error) => this.state.source_error = Some(error),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    fn advanced_badge(&self, is_vhdx: bool, cx: &App) -> Option<(StatusTone, SharedString)> {
        if is_vhdx && self.state.in_place && !self.state.in_place_confirmed {
            return Some((
                StatusTone::Warning,
                tr!("wsl_install.advanced_confirmation_needed").into(),
            ));
        }
        let default_version = self
            .stores
            .wsl()
            .read(cx)
            .snapshot()
            .default_version
            .unwrap_or(WslVersion::Wsl2);
        let vhd_set =
            self.supports_vhd_size(cx) && !self.vhd_size.read(cx).value().trim().is_empty();
        let customized = usize::from(!is_vhdx && self.version != default_version)
            + usize::from(vhd_set)
            + usize::from(is_vhdx && self.state.in_place);
        (customized > 0).then(|| {
            (
                StatusTone::Primary,
                tr!("wsl_install.advanced_customized", count = customized).into(),
            )
        })
    }

    fn supports_vhd_size(&self, cx: &App) -> bool {
        self.version == WslVersion::Wsl2
            && self
                .stores
                .wsl()
                .read(cx)
                .capabilities()
                .has_install_vhd_size()
            && match self.mode {
                InstallRequested::Online => self
                    .selected()
                    .is_some_and(|d| matches!(d.package(), OnlinePackage::Modern { .. })),
                InstallRequested::Local => self.local_format() == Some(ImportFormat::Wsl),
            }
    }

    fn options(&self, cx: &App) -> DomainResult<InstallOptions> {
        let value = self.vhd_size.read(cx).value();
        let size = if self.supports_vhd_size(cx) && !value.trim().is_empty() {
            let parsed = value
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|s| *s > 0)
                .ok_or_else(|| {
                    DomainError::new(ErrorKind::ValidationFailed {
                        field: tr!("wsl_install.vhd_size"),
                        code: ValidationCode::InvalidValue,
                    })
                })?;
            Some(parsed)
        } else {
            None
        };
        Ok(InstallOptions::default()
            .with_vhd_size_gib(size)
            .with_in_place(self.state.in_place))
    }

    fn set_in_place(&mut self, enabled: bool, window: &mut Window, cx: &mut Context<Self>) {
        if enabled == self.state.in_place {
            return;
        }
        self.state.in_place = enabled;
        self.state.in_place_confirmed = false;
        if enabled {
            self.state.copy_location = Some(self.location.read(cx).value().to_string());
            if let Some(parent) = self.state.file.as_ref().and_then(|f| f.parent()) {
                set_input_value(&self.location, parent.display().to_string(), window, cx);
            }
        } else if let Some(path) = self.state.copy_location.take() {
            set_input_value(&self.location, path, window, cx);
        }
        self.validate(window, cx);
        cx.notify();
    }

    fn is_confirmable(&self, cx: &App) -> bool {
        let root = self.root.read(cx);
        self.state.task_id.is_none()
            && (!self.state.in_place || self.state.in_place_confirmed)
            && self.state.validation.valid
            && !self.state.validation.checking
            && !self.state.loading
            && !self.state.picking
            && !root.is_saving()
            && !root.is_dirty(cx)
            && self.stores.wsl().read(cx).snapshot().environment == WslEnvironment::Ready
            && match self.mode {
                InstallRequested::Online => self.selected().is_some(),
                InstallRequested::Local => self.state.file.is_some(),
            }
    }

    fn confirm(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if !self.is_confirmable(cx) {
            return;
        }
        let options = match self.options(cx) {
            Ok(options) => options,
            Err(error) => {
                self.state.validation.error = Some(error);
                return cx.notify();
            }
        };
        let name = self.name.read(cx).value().to_string();
        let location = PathBuf::from(self.location.read(cx).value().as_ref());
        let (mode, version) = (self.mode, self.version);
        let file = self.state.file.clone();
        let distro = self.selected().cloned();
        let result = self.coordinator.update(cx, |c, cx| match mode {
            InstallRequested::Local => {
                c.import_wsl_with_options(name, location, file.unwrap(), version, options, cx)
            }
            InstallRequested::Online => c.install_online_wsl_with_options(
                distro.unwrap(),
                name,
                location,
                version,
                options,
                cx,
            ),
        });
        match result {
            Ok(id) => self.state.task_id = Some(id),
            Err(error) => self.state.validation.error = Some(error),
        }
        cx.notify();
    }

    fn open_installed_terminal(
        &mut self,
        distro: WslDistro,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.validation.error = self
            .coordinator
            .update(cx, |c, cx| {
                c.instant_wsl(
                    distro,
                    DistroCommand::Terminal,
                    WslConfirmation::default(),
                    cx,
                )
            })
            .err();
        if self.state.validation.error.is_none() {
            w.close_dialog(cx);
        }
        cx.notify();
    }

    fn mode_button(&self, mode: InstallRequested, cx: &mut Context<Self>) -> Button {
        let (id, icon, label) = match mode {
            InstallRequested::Online => (
                "wsl-install-online-mode",
                IconName::Download,
                "wsl_install.online_source",
            ),
            InstallRequested::Local => (
                "wsl-install-local-mode",
                IconName::FileArchive,
                "wsl_install.local_source",
            ),
        };
        Button::new(id)
            .small()
            .outline()
            .icon(icon)
            .label(tr!(label))
            .selected(self.mode == mode)
            .on_click(cx.listener(move |this, _, w, cx| this.switch_mode(mode, w, cx)))
    }

    fn render_source(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.mode == InstallRequested::Local {
            let pick = browse_button(
                "wsl-install-pick-source",
                tr!("wsl_install.pick_source"),
                self.state.picking,
            )
            .on_click(cx.listener(|this, _, w, cx| this.pick_source(w, cx)));
            let row = path_browse_row(
                "wsl-install-source",
                &self.source,
                tr!("wsl_install.source_file"),
                true,
                pick,
            );
            return form_section(
                "wsl-install-source-section",
                tr!("wsl_install.source_file"),
                cx,
            )
            .child(row)
            .into_any_element();
        }
        form_section(
            "wsl-install-source-section",
            tr!("wsl_install.catalog_label"),
            cx,
        )
        .child(
            Select::new(&self.catalog)
                .id("wsl-install-catalog")
                .placeholder(tr!("wsl_install.catalog_placeholder"))
                .accessibility_label(tr!("wsl_install.catalog_label"))
                .disabled(self.state.loading),
        )
        .child(
            Button::new("wsl-install-reload-catalog")
                .small()
                .ghost()
                .icon(IconName::RefreshCw)
                .label(tr!("common.refresh"))
                .disabled(self.state.loading)
                .on_click(cx.listener(|this, _, w, cx| this.load_catalog(true, w, cx))),
        )
        .when(self.state.loading, |v| {
            v.child(muted_sm(tr!("wsl_install.loading_catalog"), cx))
        })
        .into_any_element()
    }

    fn render_advanced(&self, is_vhdx: bool, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .gap_2()
            .pl_3()
            .pt_1()
            .border_l_2()
            .border_color(cx.theme().border)
            .child(div().text_sm().child(tr!("wsl_install.version")))
            .child(
                Select::new(&self.versions)
                    .id("wsl-install-version")
                    .accessibility_label(tr!("wsl_install.version"))
                    .disabled(is_vhdx),
            )
            .when(self.supports_vhd_size(cx), |v| {
                v.child(labeled_input(
                    tr!("wsl_install.vhd_size"),
                    "wsl-install-vhd-size",
                    &self.vhd_size,
                    false,
                ))
            })
            .when(is_vhdx, |v| {
                v.child(
                    Checkbox::new("wsl-install-in-place")
                        .label(tr!("wsl_install.in_place"))
                        .checked(self.state.in_place)
                        .on_click(
                            cx.listener(|this, checked, w, cx| this.set_in_place(*checked, w, cx)),
                        ),
                )
            })
            .when(is_vhdx && self.state.in_place, |v| {
                v.child(
                    Checkbox::new("wsl-install-in-place-confirm")
                        .label(tr!("wsl_install.in_place_risk"))
                        .checked(self.state.in_place_confirmed)
                        .on_click(cx.listener(|this, checked, _, cx| {
                            this.state.in_place_confirmed = *checked;
                            cx.notify();
                        })),
                )
            })
            .into_any_element()
    }

    fn render_task(
        &mut self,
        id: TaskId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tasks = self.stores.tasks().read(cx);
        let Some(record) = tasks.records().iter().find(|r| r.id == id).cloned() else {
            return div().child(tr!("wsl_install.waiting")).into_any_element();
        };
        let log = tasks
            .log(id)
            .map(|l| {
                l.lines()
                    .iter()
                    .rev()
                    .take(6)
                    .rev()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        let active = matches!(record.state, TaskState::Queued | TaskState::Running);
        let name = self.name.read(cx).value().to_string();
        let expected = self
            .stores
            .wsl()
            .read(cx)
            .snapshot()
            .distros
            .iter()
            .find(|d| d.name == name)
            .cloned();
        let log_view = div()
            .font_family(cx.theme().mono_font_family.clone())
            .text_xs()
            .max_h(window.viewport_size().height * 0.25)
            .overflow_y_scrollbar()
            .child(if log.is_empty() {
                tr!("wsl_install.no_log")
            } else {
                log
            });
        let actions = h_flex()
            .gap_2()
            .justify_end()
            .child(
                Button::new("wsl-install-view-log")
                    .label(tr!("tasks.log"))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        crate::features::tasks::view::open_log(
                            this.stores.tasks().clone(),
                            id,
                            w,
                            cx,
                        );
                    })),
            )
            .when(
                active && record.cancellation == CancellationKind::Cancellable,
                |v| {
                    v.child(
                        Button::new("wsl-install-cancel-download")
                            .label(tr!("common.cancel"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.state.validation.error =
                                    this.coordinator.update(cx, |c, cx| c.cancel(id, cx)).err();
                                cx.notify();
                            })),
                    )
                },
            )
            .when(record.state == TaskState::Succeeded, |v| {
                v.child(
                    Button::new("wsl-install-open-terminal")
                        .label(tr!("wsl_install.open_terminal"))
                        .disabled(expected.is_none())
                        .on_click(cx.listener(move |this, _, w, cx| {
                            if let Some(distro) = expected.clone() {
                                this.open_installed_terminal(distro, w, cx);
                            }
                        })),
                )
            })
            .child(
                Button::new("wsl-install-result-close")
                    .label(tr!("wsl_install.close"))
                    .on_click(|_, w, cx| w.close_dialog(cx)),
            );
        v_flex()
            .id("wsl-install-result")
            .test_support()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .child(wsldesktop_ui::task::state(record.state)),
            )
            .when(active, |v| {
                v.child(div().text_sm().child(tr!("wsl_install.running_task")))
            })
            .when_some(record.error.as_ref(), |v, err| {
                v.child(dialog_error("wsl-install-task-error", err, cx))
            })
            .when_some(self.state.validation.error.as_ref(), |v, err| {
                v.child(error_text(err, cx))
            })
            .when(record.state == TaskState::Failed, |v| {
                v.child(
                    div()
                        .id("wsl-install-cleanup-guidance")
                        .test_support()
                        .text_sm()
                        .child(tr!("wsl_install.failed_cleanup")),
                )
                .child(
                    div()
                        .id("wsl-install-error-log")
                        .test_support()
                        .w_full()
                        .min_w_0()
                        .child(log_view),
                )
            })
            .child(actions)
            .into_any_element()
    }
}

impl Render for InstallDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(id) = self.state.task_id {
            return self.render_task(id, window, cx);
        }
        let is_local = self.mode == InstallRequested::Local;
        let is_vhdx = self.local_format() == Some(ImportFormat::Vhdx);
        let is_legacy = !is_local
            && self
                .selected()
                .is_some_and(|d| matches!(d.package(), OnlinePackage::Legacy { .. }));
        let is_package_oobe = self.local_format() == Some(ImportFormat::Wsl)
            && self
                .stores
                .wsl()
                .read(cx)
                .capabilities()
                .has_install_from_file();
        let source = self.render_source(cx);
        let badge = self.advanced_badge(is_vhdx, cx);
        let advanced = disclosure_button(
            "wsl-install-advanced",
            tr!("wsl_install.advanced"),
            Some(tr!("wsl_install.advanced_description").into()),
            badge,
            None,
            self.state.advanced,
            cx,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.state.advanced = !this.state.advanced;
            cx.notify();
        }));
        let fields = v_flex()
            .p_1()
            .gap_3()
            .child(source)
            .when(is_legacy, |v| {
                v.child(
                    muted_sm(tr!("wsl_install.legacy_flow"), cx)
                        .id("wsl-install-legacy-flow")
                        .test_support(),
                )
            })
            .when_some(self.state.source_error.as_ref(), |v, err| {
                v.child(dialog_error("wsl-install-source-error", err, cx))
            })
            .child(labeled_input(
                tr!("wsl_install.name"),
                "wsl-install-name",
                &self.name,
                false,
            ))
            .child(labeled_input(
                tr!("wsl_install.location"),
                "wsl-install-location",
                &self.location,
                self.state.in_place,
            ))
            .when_some(self.state.validation.error.as_ref(), |v, err| {
                v.child(dialog_error("wsl-install-error", err, cx))
            })
            .child(self.root.clone())
            .when(self.root.read(cx).is_dirty(cx), |v| {
                v.child(muted_sm(tr!("wsl_install.save_before_install"), cx))
            })
            .child(advanced)
            .when(self.state.advanced, |v| {
                v.child(self.render_advanced(is_vhdx, cx))
            })
            .when(self.state.space_warning, |v| {
                v.child(render_status_banner(
                    "wsl-install-space-warning",
                    StatusTone::Warning,
                    tr!("wsl_install.space_warning"),
                    cx,
                ))
            })
            .child(muted_sm(
                tr!(if is_local {
                    "wsl_install.import_non_interruptible"
                } else {
                    "wsl_install.non_interruptible"
                }),
                cx,
            ))
            .when(is_local, |v| {
                v.child(muted_sm(
                    tr!(if is_package_oobe {
                        "wsl_install.package_oobe"
                    } else {
                        "wsl_install.import_user"
                    }),
                    cx,
                ))
            });
        let scroll = div()
            .id("wsl-install-scroll")
            .w_full()
            .max_h(window.viewport_size().height * 0.6)
            .child(fields)
            .overflow_y_scrollbar();
        let actions = dialog_actions(cx)
            .id("wsl-install-actions")
            .test_support()
            .child(
                cancel_dialog_button("wsl-install-cancel").disabled(self.root.read(cx).is_saving()),
            )
            .child(
                Button::new("wsl-install-confirm")
                    .primary()
                    .icon(if is_local {
                        IconName::FileArchive
                    } else {
                        IconName::Download
                    })
                    .label(tr!(if is_local {
                        "wsl_install.import"
                    } else {
                        "wsl_install.install"
                    }))
                    .disabled(!self.is_confirmable(cx))
                    .on_click(cx.listener(|this, _, w, cx| this.confirm(w, cx))),
            );
        v_flex()
            .id("wsl-install-dialog")
            .test_support()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .child(self.mode_button(InstallRequested::Online, cx))
                    .child(self.mode_button(InstallRequested::Local, cx)),
            )
            .child(
                div()
                    .id("wsl-install-fields")
                    .test_support()
                    .w_full()
                    .min_h_0()
                    .child(scroll),
            )
            .child(actions)
            .into_any_element()
    }
}

fn catalog_label(distro: &OnlineDistro) -> String {
    if distro.name() == distro.friendly_name() {
        distro.name().into()
    } else {
        format!("{} — {}", distro.name(), distro.friendly_name())
    }
}
