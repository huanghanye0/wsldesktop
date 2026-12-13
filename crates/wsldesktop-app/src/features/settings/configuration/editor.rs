use super::{
    ConfigApproval, ConfigRestartScope, backups_dir,
    fields::{ConfigField, FieldKey, FieldKind, fields},
};
use crate::{
    coordinator::{AppRuntime, AppStores},
    features::settings::{
        LeaveAction, LeaveDialogSpec, LocaleChanged, aria_label_text, defer_update,
        open_unsaved_leave_dialog, recv_domain, test_col, test_row,
    },
    io::{catch_domain, pick_file_in, run_in, spawn_domain},
    services::AppServices,
    shell::DirtyDraft,
};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, Hsla, IntoElement, ParentElement, Render, Role,
    ScrollHandle, SharedString, Styled, Subscription, Task, TestSupportExt, Window,
    assets::IconName,
    component::{
        ActiveTheme, Disableable, Icon, IndexPath, Selectable, Sizable, StyledExt, WindowExt,
        button::{Button, ButtonVariants},
        h_flex,
        input::{Editor, EditorState, Input, InputEvent, InputState},
        menu::{DropdownMenu, PopupMenuItem},
        notification::Notification,
        scroll::ScrollableElement,
        select::{SearchableVec, Select, SelectEvent, SelectState},
        v_flex,
    },
    div, point,
    prelude::*,
    px, relative, rems,
};
use std::{
    collections::BTreeMap,
    net::Ipv4Addr,
    path::{Path, PathBuf},
    rc::Rc,
};
use wsldesktop_core::{
    configuration::{
        ConfigChanges, ConfigDocument, ConfigDraft, ConfigFormat, ConfigSnapshot,
        ConfigSourceApproval, DefaultUserApproval, GuestConfigRequest, HostConfigKind,
        HostConfigRequest, WslcSetting, WslcSettingsDocument, parse_ini_bool, parse_ini_integer,
        parse_ini_size, parse_ini_source, parse_wslc_size,
    },
    error::{DomainError, DomainResult, ErrorKind, ValidationCode},
    migration::WslVersion,
    ports::{DistroState, FilePickerRequest, WslDistro, WslcSnapshot},
    resource_lock::ResourceLock,
    wsl_config::WslConfigDocument,
    wsl_lifecycle::DistroCommand,
};
use wsldesktop_ui::{
    primitives::{
        StatusTone, cancel_dialog_button, danger_text, disclosure_button, heading_sm, muted_sm,
        muted_xs, semantic_tag, tactile_panel_shadows, warning_text,
    },
    tr,
};

mod environment;
mod external;

#[derive(Clone, Debug)]
pub(crate) enum ConfigTarget {
    Host(HostConfigKind),
    Distro(Box<GuestConfigRequest>),
}

impl ConfigTarget {
    pub(crate) fn format(&self) -> ConfigFormat {
        match self {
            Self::Host(kind) => kind.format(),
            Self::Distro(_) => ConfigFormat::WslConf,
        }
    }
    pub(super) fn file_name(&self) -> &'static str {
        match self.format() {
            ConfigFormat::WslConfig => ".wslconfig",
            ConfigFormat::WslConf => "/etc/wsl.conf",
            ConfigFormat::WslcSettings => "settings.yaml",
        }
    }
    fn id(&self) -> &'static str {
        match self {
            Self::Host(HostConfigKind::WslConfig) => "wslconfig",
            Self::Host(HostConfigKind::WslcSettings) => "wslc",
            Self::Distro(_) => "distro",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ConfigSaved {
    target: ConfigTarget,
    snapshot: ConfigSnapshot,
    changes: ConfigChanges,
    wslc_runtime: Option<DomainResult<WslcSnapshot>>,
}

impl ConfigSaved {
    pub(crate) fn new(
        target: ConfigTarget,
        snapshot: ConfigSnapshot,
        changes: ConfigChanges,
    ) -> Self {
        Self {
            target,
            snapshot,
            changes,
            wslc_runtime: None,
        }
    }
    pub(crate) fn target(&self) -> &ConfigTarget {
        &self.target
    }
    pub(crate) fn snapshot(&self) -> &ConfigSnapshot {
        &self.snapshot
    }
    pub(crate) fn changes(&self) -> ConfigChanges {
        self.changes
    }
    pub(crate) fn with_wslc_runtime(mut self, result: DomainResult<WslcSnapshot>) -> Self {
        self.wslc_runtime = Some(result);
        self
    }
    pub(crate) fn wslc_runtime(&self) -> Option<&DomainResult<WslcSnapshot>> {
        self.wslc_runtime.as_ref()
    }
}

enum FieldInput {
    Text(Entity<InputState>),
    Choice(Entity<SelectState<SearchableVec<SharedString>>>),
}

enum LoadReceiver {
    Host(async_channel::Receiver<DomainResult<(ConfigSnapshot, u64)>>),
    Distro(async_channel::Receiver<DomainResult<ConfigSnapshot>>),
}

struct ConfirmDialogSpec {
    title: Box<dyn Fn() -> String>,
    cancel_id: &'static str,
    confirm_id: &'static str,
    confirm_label: &'static str,
    danger: bool,
    track_confirming: bool,
}

#[derive(Default)]
struct ValidationReport {
    error: Option<DomainError>,
    unknown_paths: Vec<String>,
    soft_warnings: Vec<(String, String)>,
    duplicates: Vec<String>,
}

impl ValidationReport {
    fn unknown_summary(&self) -> String {
        let keys = join_first_n(&self.unknown_paths, 8);
        if self.unknown_paths.len() > 8 {
            tr!(
                "config.unknown_more",
                keys = keys,
                count = self.unknown_paths.len() - 8
            )
        } else {
            keys
        }
    }
}

const WSLC_SENSITIVE_SETTINGS: [(WslcSetting, &str, &str); 2] = [
    (
        WslcSetting::StoragePath,
        "config.storage_path_warning",
        "%LOCALAPPDATA%",
    ),
    (
        WslcSetting::CredentialStore,
        "config.credential_store_warning",
        "wincred",
    ),
];

pub(crate) struct ConfigEditor {
    target: ConfigTarget,
    stores: AppStores,
    draft: DirtyDraft,
    model: Option<ConfigDraft>,
    raw: Entity<EditorState>,
    filter: Entity<InputState>,
    inputs: Vec<FieldInput>,
    form: bool,
    advanced: bool,
    unlocked: bool,
    customizing: bool,
    loading: bool,
    saving: bool,
    sync: bool,
    error: Option<DomainError>,
    validation: ValidationReport,
    memory_total: u64,
    windows_build: Option<u32>,
    host_info: Option<Task<()>>,
    network_mode: String,
    logical_processors: usize,
    last_install_location: Option<PathBuf>,
    reload_pending: bool,
    scroll: ScrollHandle,
    restart_scroll: ScrollHandle,
    external_copy: Option<PathBuf>,
    operation: Option<Task<()>>,
    subscriptions: Vec<Subscription>,
    pending_leave: Option<LeaveAction>,
    identity_changed: bool,
    confirming: bool,
}

impl ConfigEditor {
    pub(crate) fn new(
        target: ConfigTarget,
        stores: AppStores,
        draft: DirtyDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let lang = if target.format() == ConfigFormat::WslcSettings {
            "yaml"
        } else {
            "plaintext"
        };
        let raw = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(lang)
                .line_number(true)
        });
        let filter =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr!("config.filter_placeholder")));
        let inputs: Vec<_> =
            fields(target.format())
                .iter()
                .map(|field| match field.kind {
                    FieldKind::Boolean | FieldKind::Choice(_) => FieldInput::Choice(cx.new(|cx| {
                        SelectState::new(
                            choice_items(field, None),
                            Some(IndexPath::new(0).row(0)),
                            window,
                            cx,
                        )
                    })),
                    _ => FieldInput::Text(cx.new(|cx| {
                        InputState::new(window, cx).placeholder(tr!("config.use_default"))
                    })),
                })
                .collect();
        let mut subscriptions = vec![
            cx.subscribe_in(&raw, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change)
                    && !this.sync
                    && !this.readonly()
                    && let Some(model) = &mut this.model
                {
                    let source = this.raw.read(cx).value().to_string();
                    if source != model.source() {
                        model.set_source(source);
                        this.draft.set_dirty(model.is_dirty());
                        this.error = None;
                        this.sync_fields(window, cx);
                        cx.notify();
                    }
                }
            }),
            cx.subscribe_in(&filter, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.scroll.set_offset(point(px(0.), px(0.)));
                    cx.notify();
                }
            }),
            cx.subscribe_in(
                stores.settings(),
                window,
                |this, _, _: &LocaleChanged, window, cx| {
                    this.filter.update(cx, |s, cx| {
                        s.set_placeholder(tr!("config.filter_placeholder"), window, cx)
                    });
                    this.sync_fields(window, cx);
                    cx.notify();
                },
            ),
            cx.observe(stores.tasks(), |_, _, cx| cx.notify()),
            cx.observe(stores.wsl(), |_, _, cx| cx.notify()),
            cx.observe(stores.wslc(), |_, _, cx| cx.notify()),
            cx.observe_in(stores.settings(), window, |this, _, window, cx| {
                let loc = this
                    .stores
                    .settings()
                    .read(cx)
                    .preferences()
                    .default_install_location
                    .clone();
                if loc != this.last_install_location {
                    this.last_install_location = loc;
                    if matches!(this.target, ConfigTarget::Host(HostConfigKind::WslConfig))
                        && !this.is_dirty()
                        && !this.saving
                        && !this.confirming
                    {
                        if this.loading {
                            this.reload_pending = true;
                        } else {
                            this.reload(window, cx);
                        }
                    }
                }
            }),
        ];
        for (ix, input) in inputs.iter().enumerate() {
            subscriptions.push(match input {
                FieldInput::Text(input) => cx.subscribe_in(
                    input,
                    window,
                    move |this, _, event: &InputEvent, window, cx| {
                        if matches!(event, InputEvent::Change) {
                            this.field_changed(ix, window, cx);
                        }
                    },
                ),
                FieldInput::Choice(input) => cx.subscribe_in(
                    input,
                    window,
                    move |this, _, _: &SelectEvent<SearchableVec<SharedString>>, window, cx| {
                        this.field_changed(ix, window, cx)
                    },
                ),
            });
        }
        let last_install_location = stores
            .settings()
            .read(cx)
            .preferences()
            .default_install_location
            .clone();
        let mut this = Self {
            target,
            stores,
            draft,
            model: None,
            raw,
            filter,
            inputs,
            form: true,
            advanced: false,
            unlocked: false,
            customizing: false,
            loading: false,
            saving: false,
            sync: false,
            error: None,
            validation: ValidationReport::default(),
            memory_total: 0,
            windows_build: None,
            host_info: None,
            network_mode: "nat".into(),
            logical_processors: std::thread::available_parallelism().map_or(0, usize::from),
            last_install_location,
            reload_pending: false,
            scroll: ScrollHandle::new(),
            restart_scroll: ScrollHandle::new(),
            external_copy: None,
            operation: None,
            subscriptions,
            pending_leave: None,
            identity_changed: false,
            confirming: false,
        };
        let host = cx.global::<AppServices>().host().clone();
        this.host_info = Some(run_in(
            window,
            cx,
            move || catch_domain(|| host.windows_build_number()).ok(),
            |this, build, _, cx| {
                this.windows_build = build;
                cx.notify();
            },
        ));
        if matches!(
            this.target,
            ConfigTarget::Host(HostConfigKind::WslcSettings)
        ) {
            this.stores
                .wslc()
                .update(cx, |store, cx| store.request_refresh(cx));
        }
        if !this.needs_wakeup() {
            this.reload(window, cx);
        }
        this
    }

    pub(crate) fn is_dirty(&self) -> bool {
        self.model.as_ref().is_some_and(ConfigDraft::is_dirty)
    }

    pub(crate) fn synchronize_distro(
        &mut self,
        current: Option<&WslDistro>,
        cx: &mut Context<Self>,
    ) {
        let ConfigTarget::Distro(request) = &self.target else {
            return;
        };
        let same_identity = current.is_some_and(|current| {
            current.registry_id == request.distro().registry_id
                && current.base_path == request.distro().base_path
                && current.version == request.distro().version
        });
        if !same_identity {
            self.identity_changed = true;
        } else if !self.loading
            && !self.saving
            && let Some(current) = current
        {
            let allowed = request.is_wakeup_allowed()
                && current.state == DistroState::Stopped
                && request.distro().state == DistroState::Stopped;
            let mut next = GuestConfigRequest::new(current.clone(), backups_dir(cx));
            if allowed {
                next = next.with_wakeup();
            }
            self.target = ConfigTarget::Distro(Box::new(next));
        }
        cx.notify();
    }

    pub(crate) fn request_leave(
        &mut self,
        action: LeaveAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.confirming {
            return;
        }
        let (discard, save) = (cx.entity().downgrade(), cx.entity().downgrade());
        open_unsaved_leave_dialog(
            LeaveDialogSpec {
                saving: self.saving,
                dirty: self.is_dirty(),
                save_disabled: self.readonly() || self.validation.error.is_some(),
                cancel_id: "config-leave-cancel",
                discard_id: "config-leave-discard",
                save_id: "config-leave-save",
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
                save.update(cx, |this, cx| this.save_before_leaving(action, window, cx))
                    .unwrap_or(false)
            },
            window,
            cx,
        );
    }

    fn save_before_leaving(
        &mut self,
        action: LeaveAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.saving || self.readonly() || self.validation.error.is_some() {
            return false;
        }
        self.pending_leave = Some(action);
        defer_update(cx.entity().downgrade(), window, cx, |editor, window, cx| {
            editor.save(window, cx)
        });
        true
    }

    pub(crate) fn discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving || self.confirming {
            return;
        }
        if let Some(model) = &mut self.model {
            model.discard();
        }
        self.draft.set_dirty(false);
        self.error = None;
        self.sync_all(window, cx);
        cx.notify();
    }

    pub(super) fn resolve_conflict(
        &mut self,
        disk: ConfigSnapshot,
        overwrite: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.saving || self.identity_changed {
            return;
        }
        let source = self.model.as_ref().map(|model| model.source().to_owned());
        let mut draft = ConfigDraft::new(disk);
        if overwrite && let Some(source) = source {
            draft.set_source(source);
        }
        self.draft.set_dirty(draft.is_dirty());
        self.model = Some(draft);
        self.error = None;
        self.sync_all(window, cx);
        if overwrite {
            self.save(window, cx);
        }
        cx.notify();
    }

    fn request_unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ConfigTarget::Distro(request) = &self.target else {
            return;
        };
        if !request.distro().is_managed || request.distro().is_orphaned || self.saving {
            return;
        }
        let distro_name = request.distro().name.clone();
        self.open_confirm_dialog(
            ConfirmDialogSpec {
                title: Box::new(move || tr!("config.unlock_title", name = distro_name.clone())),
                cancel_id: "config-unlock-cancel",
                confirm_id: "config-unlock-confirm",
                confirm_label: "config.unlock_confirm",
                danger: true,
                track_confirming: false,
            },
            |_| tr!("config.unlock_risk").into_any_element(),
            |this, _, cx| {
                this.unlocked = true;
                cx.notify();
            },
            window,
            cx,
        );
    }

    fn needs_wakeup(&self) -> bool {
        matches!(
            &self.target,
            ConfigTarget::Distro(r)
                if r.distro().state == DistroState::Stopped && !r.is_wakeup_allowed()
        )
    }

    fn readonly(&self) -> bool {
        self.loading
            || self.saving
            || self.confirming
            || self.identity_changed
            || self.needs_wakeup()
            || self.model.is_none()
            || matches!(
                &self.target,
                ConfigTarget::Distro(r)
                    if r.distro().is_orphaned
                        || !matches!(
                            r.distro().state,
                            DistroState::Running | DistroState::Stopped
                        )
                        || r.distro().is_managed && !self.unlocked
            )
            || self.target.format() == ConfigFormat::WslcSettings
                && !self.customizing
                && self
                    .model
                    .as_ref()
                    .is_some_and(|m| m.baseline().bytes().is_none())
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading
            || self.saving
            || self.confirming
            || self.identity_changed
            || self.needs_wakeup()
        {
            return;
        }
        if matches!(&self.target, ConfigTarget::Distro(r) if r.distro().is_orphaned) {
            self.error = Some(DomainError::new(ErrorKind::UnsupportedCapability));
            return;
        }
        self.loading = true;
        self.error = None;
        let receiver = match &self.target {
            ConfigTarget::Distro(request) => {
                let coordinator = cx.global::<AppRuntime>().coordinator().clone();
                match coordinator.update(cx, |c, cx| {
                    c.load_distro_configuration(request.as_ref().clone(), cx)
                }) {
                    Ok(receiver) => LoadReceiver::Distro(receiver),
                    Err(error) => {
                        self.loading = false;
                        self.error = Some(error);
                        cx.notify();
                        return;
                    }
                }
            }
            ConfigTarget::Host(kind) => {
                let request = HostConfigRequest::new(*kind, backups_dir(cx));
                let services = cx.global::<AppServices>();
                let (host, telemetry) = (services.host().clone(), services.telemetry().clone());
                LoadReceiver::Host(spawn_domain(move || {
                    let snapshot = host.load_host_config(&request)?;
                    let mem = telemetry.sample().ok().map_or(0, |s| s.memory_total_bytes);
                    Ok((snapshot, mem))
                }))
            }
        };
        self.operation = Some(cx.spawn_in(window, async move |this, cx| {
            let result = match receiver {
                LoadReceiver::Host(rx) => recv_domain(rx).await,
                LoadReceiver::Distro(rx) => recv_domain(rx).await.map(|s| (s, 0)),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.loading = false;
                if std::mem::take(&mut this.reload_pending) {
                    this.reload(window, cx);
                    return;
                }
                match result {
                    Ok((snapshot, memory)) => {
                        let model = ConfigDraft::new(snapshot);
                        if model.document().is_err() {
                            this.form = false;
                        }
                        this.model = Some(model);
                        this.memory_total = memory;
                        this.draft.set_dirty(false);
                        this.sync_all(window, cx);
                    }
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn request_reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let weak = cx.entity().downgrade();
        self.request_leave(
            Rc::new(move |window, cx| {
                let _ = weak.update(cx, |this, cx| this.reload(window, cx));
            }),
            window,
            cx,
        );
    }

    pub(super) fn update_model(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut ConfigDraft) -> Option<DomainError>,
    ) {
        if let Some(model) = &mut self.model {
            self.error = edit(model);
            self.draft.set_dirty(model.is_dirty());
            self.sync_all(window, cx);
            cx.notify();
        }
    }

    fn sync_raw(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync = true;
        if let Some(model) = &self.model {
            let source = model.source().to_owned();
            self.raw.update(cx, |s, cx| s.set_value(source, window, cx));
        }
        self.sync = false;
    }

    fn field_changed(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.sync || self.readonly() {
            return;
        }
        let value = match &self.inputs[ix] {
            FieldInput::Text(input) => {
                let value = input.read(cx).value().to_string();
                (!value.is_empty()).then_some(value)
            }
            FieldInput::Choice(input) => input
                .read(cx)
                .selected_value()
                .filter(|value| value.as_ref() != tr!("config.use_default"))
                .map(ToString::to_string),
        };
        let Some(model) = &mut self.model else {
            return;
        };
        let field = &fields(self.target.format())[ix];
        if field.value(model).ok().flatten() == value {
            return;
        }
        self.error = field.set(model, value.as_deref()).err();
        self.draft.set_dirty(model.is_dirty());
        self.sync_raw(window, cx);
        self.refresh_validation();
        if self.error.is_some() {
            self.sync_fields(window, cx);
        }
        cx.notify();
    }

    fn sync_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_raw(window, cx);
        self.sync_fields(window, cx);
    }

    fn sync_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync = true;
        for (ix, field) in fields(self.target.format()).iter().enumerate() {
            let value = self
                .model
                .as_ref()
                .and_then(|m| field.value(m).ok().flatten());
            match &self.inputs[ix] {
                FieldInput::Text(input) => input.update(cx, |s, cx| {
                    s.set_placeholder(tr!("config.use_default"), window, cx);
                    s.set_value(value.unwrap_or_default(), window, cx);
                }),
                FieldInput::Choice(input) => input.update(cx, |s, cx| {
                    s.set_items(choice_items(field, value.as_deref()), window, cx);
                    s.set_selected_value(
                        &value.unwrap_or_else(|| tr!("config.use_default")).into(),
                        window,
                        cx,
                    );
                }),
            }
        }
        self.sync = false;
        self.refresh_validation();
    }

    fn refresh_validation(&mut self) {
        self.validation.error = self.validate().err();
        self.validation.unknown_paths.clear();
        if let Some(model) = &self.model
            && let Ok(ConfigDocument::WslcSettings(document)) = model.document()
        {
            match document.unknown_paths() {
                Ok(paths) => self.validation.unknown_paths = paths,
                Err(error) if self.validation.error.is_none() => {
                    self.validation.error = Some(error);
                }
                Err(_) => {}
            }
        }
        self.refresh_warnings();
        if self.has_advanced_error() {
            self.advanced = true;
        }
    }

    fn refresh_warnings(&mut self) {
        self.validation.soft_warnings.clear();
        self.validation.duplicates.clear();
        let Some(model) = &self.model else { return };
        self.network_mode = model
            .ini_value("wsl2", "networkingMode")
            .ok()
            .flatten()
            .unwrap_or_else(|| "nat".into());
        if self.target.format() != ConfigFormat::WslcSettings
            && let Ok(entries) = parse_ini_source(model.source())
        {
            let mut first = BTreeMap::new();
            for entry in entries {
                let key = entry.qualified_key();
                if let Some(line) = first.get(&key) {
                    if !self.validation.duplicates.contains(&key) {
                        self.validation.duplicates.push(key.clone());
                        let msg = tr!(
                            "config.duplicate_warning",
                            key = key,
                            line = line,
                            duplicate = entry.line()
                        );
                        self.validation.soft_warnings.push((key, msg));
                    }
                } else {
                    first.insert(key, entry.line());
                }
            }
        }
        let is_neg = |v: &str| parse_ini_integer(v).is_some_and(|n| n < 0);
        for field in fields(self.target.format()) {
            let Some(value) = field.value(model).ok().flatten() else {
                continue;
            };
            let warning = match field.id().as_str() {
                "wsl2.memory"
                    if self.memory_total > 0
                        && parse_ini_size(&value).is_some_and(|s| {
                            u128::from(s) * 5 > u128::from(self.memory_total) * 4
                        }) =>
                {
                    Some(tr!("config.high_memory_warning"))
                }
                "wsl2.vmIdleTimeout" if is_neg(&value) => Some(tr!("config.negative_idle_warning")),
                "general.instanceIdleTimeout" if is_neg(&value) => {
                    Some(tr!("config.negative_instance_idle_warning"))
                }
                "wsl2.networkingMode" if value == "bridged" => Some(tr!("config.bridged_warning")),
                "wsl2.safeMode" if parse_ini_bool(&value) == Some(true) => {
                    Some(tr!("config.safe_mode_warning"))
                }
                "session.defaultBindingAddress" if value == "0.0.0.0" => {
                    Some(tr!("config.exposure_warning"))
                }
                _ => None,
            };
            if let Some(warning) = warning {
                self.validation.soft_warnings.push((field.id(), warning));
            }
        }
        if let Ok(ConfigDocument::WslcSettings(document)) = model.document()
            && let ConfigDocument::WslcSettings(baseline) = model.baseline().document()
        {
            for (setting, message, fallback) in WSLC_SENSITIVE_SETTINGS {
                let old = wslc_effective_value(baseline, setting, fallback);
                let new = wslc_effective_value(document, setting, fallback);
                if old != new {
                    self.validation
                        .soft_warnings
                        .push((setting.path().into(), tr!(message, old = old, new = new)));
                }
            }
        }
    }

    fn deduplicate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.readonly() {
            self.update_model(window, cx, |model| model.deduplicate_ini().err());
        }
    }

    fn validate(&self) -> DomainResult<()> {
        let Some(model) = &self.model else {
            return Err(DomainError::new(ErrorKind::UnsupportedCapability));
        };
        model.document()?;
        let valid_mem =
            |s: u64| s >= 256 * 1024 * 1024 && (self.memory_total == 0 || s <= self.memory_total);
        let valid_cpu = |n: usize| self.logical_processors == 0 || n <= self.logical_processors;
        for field in fields(self.target.format()) {
            let Some(value) = field.value(model)? else {
                continue;
            };
            let valid = match field.key {
                FieldKey::Wslc(setting) => {
                    setting.validate(&value)?;
                    match setting {
                        WslcSetting::CpuCount => value.parse::<usize>().is_ok_and(valid_cpu),
                        WslcSetting::MemorySize | WslcSetting::MaxStorageSize => {
                            !value.contains('.')
                                && parse_wslc_size(value.trim_start()).is_some_and(|s| {
                                    setting != WslcSetting::MemorySize || valid_mem(s)
                                })
                        }
                        _ => true,
                    }
                }
                FieldKey::Ini(_, _) => match field.kind {
                    FieldKind::Boolean => parse_ini_bool(&value).is_some(),
                    FieldKind::Choice(values) => {
                        values.contains(&value.as_str())
                            || field.id() == "wsl2.networkingMode" && value == "bridged"
                    }
                    FieldKind::Size => parse_ini_size(&value).is_some_and(|s| {
                        (field.id() == "wsl2.swap" || s > 0)
                            && (field.id() != "wsl2.memory" || valid_mem(s))
                    }),
                    FieldKind::PositiveCount => {
                        parse_ini_integer(&value).is_some_and(|n| n > 0 && valid_cpu(n as usize))
                    }
                    FieldKind::NonNegativeNumber => {
                        parse_ini_integer(&value).is_some_and(|n| n >= 0)
                    }
                    FieldKind::SignedTimeout => parse_ini_integer(&value).is_some(),
                    FieldKind::WindowsPath => is_valid_windows_path(Path::new(&value)),
                    FieldKind::Ipv4 => value.parse::<Ipv4Addr>().is_ok(),
                    FieldKind::Ports => value
                        .split(',')
                        .all(|part| part.trim().parse::<u16>().is_ok_and(|port| port > 0)),
                    FieldKind::Text => !value.chars().any(|ch| ch.is_control() && ch != '\t'),
                },
            };
            if !valid {
                return Err(DomainError::new(ErrorKind::ValidationFailed {
                    field: field.id(),
                    code: ValidationCode::InvalidValue,
                }));
            }
        }
        Ok(())
    }

    fn draft_snapshot(&self, format: ConfigFormat) -> DomainResult<ConfigSnapshot> {
        self.model
            .as_ref()
            .unwrap()
            .bytes()
            .and_then(|bytes| ConfigSnapshot::from_bytes(format, Some(bytes.to_vec())))
    }

    fn abort_save(&mut self, error: DomainError, cx: &mut Context<Self>) {
        self.error = Some(error);
        self.pending_leave = None;
        cx.notify();
    }

    fn open_confirm_dialog(
        &mut self,
        spec: ConfirmDialogSpec,
        body: impl Fn(&App) -> AnyElement + 'static,
        on_confirm: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if spec.track_confirming {
            self.confirming = true;
            cx.notify();
        }
        let weak = cx.entity().downgrade();
        let on_confirm = Rc::new(on_confirm);
        window.open_alert_dialog(cx, move |dialog, _, cx| {
            let (cancel, confirm, enter, dismiss) =
                (weak.clone(), weak.clone(), weak.clone(), weak.clone());
            let (click_confirm, enter_confirm) = (on_confirm.clone(), on_confirm.clone());
            let cancel_btn = if spec.track_confirming {
                Button::new(spec.cancel_id)
                    .label(tr!("common.cancel"))
                    .on_click(move |_, window, cx| {
                        let _ = cancel.update(cx, |this, cx| this.cancel_confirmation(cx));
                        window.close_dialog(cx);
                    })
            } else {
                cancel_dialog_button(spec.cancel_id)
            };
            let confirm_btn = Button::new(spec.confirm_id)
                .primary()
                .when(spec.danger, |b| b.danger())
                .label(tr!(spec.confirm_label))
                .on_click(move |_, window, cx| {
                    let _ = confirm.update(cx, |this, cx| click_confirm(this, window, cx));
                    window.close_dialog(cx);
                });
            let dialog = dialog
                .title((spec.title)())
                .child(body(cx))
                .footer(h_flex().gap_2().child(cancel_btn).child(confirm_btn))
                .on_ok(move |_, window, cx| {
                    let _ = enter.update(cx, |this, cx| enter_confirm(this, window, cx));
                    true
                });
            if spec.track_confirming {
                dialog.on_cancel(move |_, _, cx| {
                    let _ = dismiss.update(cx, |this, cx| this.cancel_confirmation(cx));
                    true
                })
            } else {
                dialog
            }
        });
    }

    pub(crate) fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirming {
            return;
        }
        if !self.readonly()
            && self.is_dirty()
            && self.validation.error.is_none()
            && (!self.validation.unknown_paths.is_empty()
                || !self.validation.soft_warnings.is_empty())
        {
            self.confirm_warnings(window, cx);
            return;
        }
        self.save_with_approval(None, window, cx);
    }

    fn confirm_warnings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let unknown = !self.validation.unknown_paths.is_empty();
        let approval = if unknown {
            self.draft_snapshot(ConfigFormat::WslcSettings)
                .and_then(|s| ConfigSourceApproval::new(&s))
                .map(|a| Some(ConfigApproval::WslcSource(a)))
        } else {
            Ok(None)
        };
        let approval = match approval {
            Ok(approval) => approval,
            Err(error) => return self.abort_save(error, cx),
        };
        let danger = self
            .validation
            .soft_warnings
            .iter()
            .any(|(key, _)| matches!(key.as_str(), "session.storagePath" | "credentialStore"));
        let weak = cx.entity().downgrade();
        let (title_key, confirm_id) = if unknown {
            ("config.unknown_title", "config-unknown-save")
        } else {
            ("config.warnings_title", "config-warning-save")
        };
        self.open_confirm_dialog(
            ConfirmDialogSpec {
                title: Box::new(move || tr!(title_key)),
                cancel_id: "config-unknown-cancel",
                confirm_id,
                confirm_label: "common.save",
                danger,
                track_confirming: true,
            },
            move |cx| {
                let (summary, warnings) = weak
                    .upgrade()
                    .map(|editor| {
                        let v = &editor.read(cx).validation;
                        (
                            v.unknown_summary(),
                            v.soft_warnings
                                .iter()
                                .map(|(_, m)| m.clone())
                                .collect::<Vec<_>>(),
                        )
                    })
                    .unwrap_or_default();
                test_col("config-save-warnings")
                    .role(Role::Alert)
                    .aria_label(warnings.join("\n"))
                    .gap_2()
                    .children(warnings.iter().take(8).cloned())
                    .when(unknown, |view| {
                        view.child(aria_label_text(
                            "config-save-unknown",
                            Role::Label,
                            tr!("config.unknown_body", keys = summary),
                        ))
                    })
                    .into_any_element()
            },
            move |this, window, cx| this.accept_approval(approval.clone(), window, cx),
            window,
            cx,
        );
    }

    fn cancel_confirmation(&mut self, cx: &mut Context<Self>) {
        self.confirming = false;
        self.pending_leave = None;
        cx.notify();
    }

    fn confirm_default_user(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ConfigTarget::Distro(request) = &self.target else {
            self.pending_leave = None;
            return;
        };
        let name = request.distro().name.clone();
        let approval = match self
            .draft_snapshot(ConfigFormat::WslConf)
            .and_then(|s| DefaultUserApproval::new(request.distro(), &s))
        {
            Ok(approval) => approval,
            Err(error) => return self.abort_save(error, cx),
        };
        let user = approval.user().to_owned();
        let approval = Some(ConfigApproval::DefaultUser(Box::new(approval)));
        self.open_confirm_dialog(
            ConfirmDialogSpec {
                title: Box::new(|| tr!("config.default_user_title")),
                cancel_id: "config-default-user-cancel",
                confirm_id: "config-default-user-save",
                confirm_label: "config.save_anyway",
                danger: true,
                track_confirming: true,
            },
            move |_| tr!("config.default_user_risk", user = user, name = name).into_any_element(),
            move |this, window, cx| this.accept_approval(approval.clone(), window, cx),
            window,
            cx,
        );
    }

    fn accept_approval(
        &mut self,
        approval: Option<ConfigApproval>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.confirming = false;
        defer_update(cx.entity().downgrade(), window, cx, |editor, window, cx| {
            editor.save_with_approval(approval, window, cx)
        });
        cx.notify();
    }

    fn save_with_approval(
        &mut self,
        approval: Option<ConfigApproval>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.readonly() || !self.is_dirty() {
            self.pending_leave = None;
            return;
        }
        if let Err(error) = self.validate() {
            return self.abort_save(error, cx);
        }
        let model = self.model.as_ref().unwrap();
        let changes = match model.changes() {
            Ok(changes) => changes,
            Err(error) => return self.abort_save(error, cx),
        };
        let expected = model.baseline().clone();
        let bytes = model.bytes().unwrap().to_vec();
        let target = self.target.clone();
        let coordinator = cx.global::<AppRuntime>().coordinator().clone();
        let receiver = match coordinator.update(cx, |c, cx| {
            c.save_configuration(target.clone(), expected, bytes, changes, approval, cx)
        }) {
            Ok((_, receiver)) => receiver,
            Err(error) => return self.abort_save(error, cx),
        };
        self.saving = true;
        self.draft.set_saving(true);
        self.error = None;
        self.operation = Some(cx.spawn_in(window, async move |this, cx| {
            let result = recv_domain(receiver).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.saving = false;
                this.draft.set_saving(false);
                match result {
                    Ok(snapshot) => {
                        this.model.as_mut().unwrap().accept_saved(snapshot).unwrap();
                        this.draft.set_dirty(false);
                        this.sync_all(window, cx);
                        if let Some(notice) = this.saved_notice(changes, cx) {
                            window.push_notification(Notification::info(notice), cx);
                        }
                        if let Some(action) = this.pending_leave.take() {
                            window.defer(cx, move |window, cx| action(window, cx));
                        }
                    }
                    Err(error) => {
                        this.error = Some(error.clone());
                        if matches!(error.kind(), ErrorKind::DefaultUserUnverified { .. })
                            && !this.identity_changed
                        {
                            this.confirm_default_user(window, cx);
                        } else {
                            this.pending_leave = None;
                        }
                        if error.kind() == &ErrorKind::ConfigConflict && !this.identity_changed {
                            super::conflict::open_conflict(
                                cx.entity().downgrade(),
                                this.target.clone(),
                                this.model.as_ref().unwrap().source().to_owned(),
                                window,
                                cx,
                            );
                        }
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn switch_form(&mut self, form: bool, cx: &mut Context<Self>) {
        if form
            && let Some(model) = &self.model
            && let Err(error) = model.document()
        {
            self.error = Some(error);
            cx.notify();
            return;
        }
        self.form = form;
        cx.notify();
    }

    fn field_disabled(&self, field: &ConfigField, cx: &App) -> bool {
        self.readonly()
            || field.wsl2_only
                && matches!(
                    &self.target,
                    ConfigTarget::Distro(r) if r.distro().version == WslVersion::Wsl1
                )
            || field.minimum_wsl.is_some_and(|min| {
                !version_at_least(
                    self.stores.wsl().read(cx).snapshot().version.as_deref(),
                    min,
                )
            })
            || field
                .minimum_windows
                .is_some_and(|min| self.windows_build.is_none_or(|b| b < min))
            || match field.id().as_str() {
                "wsl2.localhostForwarding" | "wsl2.firewall" => self.network_mode == "mirrored",
                "wsl2.dnsProxy" => self.network_mode != "nat",
                _ => false,
            }
    }

    pub(super) fn request_backup_source(
        &mut self,
        source: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let weak = cx.entity().downgrade();
        self.request_leave(
            Rc::new(move |window, cx| {
                let _ = weak.update(cx, |this, cx| {
                    if this.target.format() == ConfigFormat::WslcSettings {
                        this.customizing = true;
                    }
                    if this.readonly() || this.model.is_none() {
                        return;
                    }
                    this.form = false;
                    this.update_model(window, cx, |model| {
                        model.set_source(source.clone());
                        None
                    });
                });
            }),
            window,
            cx,
        );
    }

    fn saved_notice(&self, changes: ConfigChanges, cx: &App) -> Option<String> {
        if self.identity_changed || !changes.has_semantic_changes() {
            return None;
        }
        let no_restart = || self.restart_scope(cx).is_none();
        match &self.target {
            ConfigTarget::Host(HostConfigKind::WslConfig)
                if changes.is_install_location_changed() && !changes.is_restart_required() =>
            {
                Some(tr!("config.next_install"))
            }
            ConfigTarget::Host(HostConfigKind::WslConfig)
                if changes.is_restart_required() && no_restart() =>
            {
                Some(tr!("config.next_wsl_start"))
            }
            ConfigTarget::Distro(r) if r.distro().state == DistroState::Stopped => Some(tr!(
                "config.next_distro_start",
                name = r.distro().name.clone()
            )),
            ConfigTarget::Host(HostConfigKind::WslcSettings)
                if changes.is_credential_store_changed() && !changes.is_restart_required() =>
            {
                Some(tr!("config.credentials_applied"))
            }
            ConfigTarget::Host(HostConfigKind::WslcSettings)
                if changes.is_restart_required() && no_restart() =>
            {
                Some(tr!("config.next_session_start"))
            }
            _ => None,
        }
    }

    fn restart_scope(&self, cx: &App) -> Option<ConfigRestartScope> {
        self.stores
            .settings()
            .read(cx)
            .config_restarts()
            .find(|scope| scope.matches_target(&self.target))
            .cloned()
    }

    fn confirm_restart(
        &mut self,
        scope: ConfigRestartScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_dirty()
            || self.readonly()
            || self.validation.error.is_some()
            || !scope.matches_target(&self.target)
        {
            return;
        }
        let coordinator = cx.global::<AppRuntime>().coordinator().clone();
        if scope.is_wslc() {
            let store = self.stores.wslc().read(cx);
            if matches!(scope, ConfigRestartScope::WslcUnknown) || store.error().is_some() {
                self.stores
                    .wslc()
                    .update(cx, |store, cx| store.request_refresh(cx));
            } else if let Some(session) = scope.running_session(store.snapshot()) {
                super::session_restart::open_session_restart(coordinator, session, window, cx);
            }
            return;
        }
        let wsl_snap = self.stores.wsl().read(cx).snapshot();
        if !scope.is_running(wsl_snap) {
            return;
        }
        let action = match &scope {
            ConfigRestartScope::Wsl => crate::features::wsl::dialog::DialogAction::Shutdown,
            ConfigRestartScope::Distro { .. } => {
                let Some(distro) = scope.running_distro(wsl_snap) else {
                    return;
                };
                crate::features::wsl::dialog::DialogAction::Distro(
                    Box::new(distro),
                    DistroCommand::Stop,
                )
            }
            ConfigRestartScope::WslcSession(_) | ConfigRestartScope::WslcUnknown => return,
        };
        crate::features::wsl::dialog::open_dialog(coordinator, action, window, cx);
    }

    fn render_restart_banner(
        &self,
        scope: ConfigRestartScope,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (body, mut label, locks, id) = match &scope {
            ConfigRestartScope::Wsl => (
                tr!("config.wsl_restart_body"),
                tr!("config.stop_wsl"),
                vec![ResourceLock::WslGlobalExclusive],
                "config-restart-apply".into(),
            ),
            ConfigRestartScope::Distro { name, .. } => (
                tr!("config.distro_restart_body", name = name),
                tr!("config.stop_distro"),
                vec![
                    ResourceLock::WslGlobalShared,
                    ResourceLock::WslDistroExclusive(name.clone()),
                ],
                "config-restart-apply".into(),
            ),
            ConfigRestartScope::WslcSession(session) => (
                tr!("config.session_restart_body", name = session.id.clone()),
                tr!("config.stop_session"),
                vec![ResourceLock::WslcSessionExclusive(session.id.clone())],
                format!("config-restart-apply-{}", session.id),
            ),
            ConfigRestartScope::WslcUnknown => (
                tr!("config.session_state_unknown"),
                tr!("config.refresh_session_state"),
                Vec::new(),
                "config-restart-apply".into(),
            ),
        };
        let is_wslc = scope.is_wslc();
        let (running, action_error) = if is_wslc {
            let store = self.stores.wslc().read(cx);
            let refresh =
                matches!(scope, ConfigRestartScope::WslcUnknown) || store.error().is_some();
            if refresh {
                label = tr!("config.refresh_session_state");
            }
            (
                refresh || scope.running_session(store.snapshot()).is_some(),
                store.action_error(),
            )
        } else {
            let store = self.stores.wsl().read(cx);
            (
                store.error().is_none() && scope.is_running(store.snapshot()),
                store.action_error(),
            )
        };
        let locked = cx.global::<AppServices>().locks().check(locks).err();
        let disabled = self.readonly()
            || self.is_dirty()
            || self.validation.error.is_some()
            || locked.is_some()
            || !running;
        let error_key = if is_wslc {
            "config.wslc_action_failed"
        } else {
            "config.wsl_action_failed"
        };
        let scope_key = scope.key();
        let button = Button::new(id)
            .outline()
            .label(label)
            .disabled(disabled)
            .when(self.is_dirty(), |b| {
                b.tooltip(tr!("config.save_before_apply"))
            })
            .when_some(locked, |b, err| {
                b.tooltip(wsldesktop_ui::error::render(&err))
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.confirm_restart(scope.clone(), window, cx)
            }));
        test_col(format!("config-restart-scope-{scope_key}"))
            .gap_2()
            .child(warning_text(body, cx))
            .when_some(action_error, |view, err| {
                view.child(
                    danger_text(
                        tr!(error_key, error = wsldesktop_ui::error::render(err)),
                        cx,
                    )
                    .id("config-restart-error")
                    .test_support(),
                )
            })
            .child(button)
    }

    fn confirm_reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.readonly() {
            return;
        }
        let baseline = self.model.as_ref().unwrap().baseline().clone();
        let file_name = self.target.file_name();
        self.open_confirm_dialog(
            ConfirmDialogSpec {
                title: Box::new(move || tr!("config.reset_title", file = file_name)),
                cancel_id: "config-reset-cancel",
                confirm_id: "config-reset-confirm",
                confirm_label: "config.reset_confirm",
                danger: true,
                track_confirming: true,
            },
            move |_| {
                v_flex()
                    .gap_2()
                    .child(tr!("config.reset_body"))
                    .children(reset_warnings(&baseline))
                    .into_any_element()
            },
            |this, window, cx| this.accept_reset(window, cx),
            window,
            cx,
        );
    }

    fn accept_reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirming = false;
        defer_update(cx.entity().downgrade(), window, cx, |this, window, cx| {
            if this.readonly() || this.model.is_none() {
                return;
            }
            let default_source = this.target.format().default_source();
            this.update_model(window, cx, |model| {
                model.set_source(default_source);
                None
            });
            this.save_with_approval(None, window, cx);
        });
        cx.notify();
    }

    fn pick_path(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let field = &fields(self.target.format())[ix];
        if self.field_disabled(field, cx) {
            return;
        }
        let current = self
            .model
            .as_ref()
            .and_then(|model| field.value(model).ok().flatten())
            .map(PathBuf::from);
        let fallback = std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("C:\\"));
        let id = field.id();
        let folder = matches!(
            id.as_str(),
            "general.distributionInstallPath" | "session.storagePath"
        );
        let directory = current
            .as_ref()
            .and_then(|p| {
                if folder {
                    Some(p.as_path())
                } else {
                    p.parent()
                }
            })
            .filter(|p| is_valid_windows_path(p))
            .map_or(fallback, Path::to_owned);
        let request = if folder {
            FilePickerRequest::Folder {
                title: tr!(field.label),
                directory,
            }
        } else {
            FilePickerRequest::ConfigFile {
                title: tr!(field.label),
                directory,
                file_name: current
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
                create: id == "wsl2.swapFile",
            }
        };
        self.confirming = true;
        self.operation = Some(pick_file_in(
            request,
            window,
            cx,
            move |this, result, window, cx| {
                this.confirming = false;
                match result {
                    Ok(Some(path)) if !this.identity_changed => {
                        this.update_model(window, cx, |m| {
                            field.set(m, Some(&path.to_string_lossy())).err()
                        });
                    }
                    Err(error) => {
                        this.error = Some(error);
                        cx.notify();
                    }
                    _ => cx.notify(),
                }
            },
        ));
        cx.notify();
    }

    fn default_hint(&self, field: &ConfigField) -> Option<String> {
        let FieldKey::Wslc(setting) = field.key else {
            return None;
        };
        if field.value(self.model.as_ref()?).ok().flatten().is_some() {
            return None;
        }
        let value = match setting {
            WslcSetting::CpuCount if self.logical_processors > 0 => {
                self.logical_processors.to_string()
            }
            WslcSetting::MemorySize => tr!("config.half_host_memory"),
            WslcSetting::StoragePath => std::env::var_os("LOCALAPPDATA").map_or_else(
                || "%LOCALAPPDATA%".into(),
                |path| path.to_string_lossy().into_owned(),
            ),
            _ => setting.default_value()?.to_owned(),
        };
        Some(tr!("config.default_value", value = value))
    }

    fn field_hint(&self, field: &ConfigField) -> Option<String> {
        match field.id().as_str() {
            "wsl2.localhostForwarding" if self.network_mode == "mirrored" => {
                Some(tr!("config.mirrored_ignored"))
            }
            "wsl2.firewall" if self.network_mode == "mirrored" => {
                Some(tr!("config.mirrored_firewall"))
            }
            "wsl2.dnsProxy" => Some(tr!("config.nat_only")),
            "wsl2.memory" if self.memory_total > 0 => Some(tr!(
                "config.memory_hint",
                total = self.memory_total / 1_048_576,
                default = self.memory_total / 2 / 1_048_576
            )),
            "wsl2.processors" | "session.cpuCount" => Some(tr!(
                "config.processors_hint",
                count = self.logical_processors
            )),
            "wsl2.swap" => Some(tr!("config.swap_hint")),
            "wsl2.vmIdleTimeout" => {
                let ms = match field.value(self.model.as_ref()?).ok()? {
                    Some(value) => parse_ini_integer(&value)?,
                    None => 60000,
                };
                (ms >= 0).then(|| tr!("config.vm_idle_seconds", seconds = f64::from(ms) / 1000.))
            }
            "wsl2.safeMode" => Some(tr!("config.safe_mode_warning")),
            "general.instanceIdleTimeout" => Some(tr!("config.instance_idle_hint")),
            "experimental.sparseVhd" => Some(tr!("config.sparse_hint")),
            "user.default" => Some(tr!("config.default_user_hint")),
            _ => None,
        }
    }

    fn has_advanced_error(&self) -> bool {
        let Some(error) = self.validation.error.as_ref().or(self.error.as_ref()) else {
            return false;
        };
        let ErrorKind::ValidationFailed { field: id, .. } = error.kind() else {
            return false;
        };
        fields(self.target.format())
            .iter()
            .any(|field| field.advanced && field.id() == id.as_str())
    }

    fn advanced_stats(&self) -> (usize, usize) {
        fields(self.target.format())
            .iter()
            .filter(|field| field.advanced)
            .fold((0, 0), |(total, customized), field| {
                (
                    total + 1,
                    customized + usize::from(self.field_is_customized(field)),
                )
            })
    }

    fn field_is_customized(&self, field: &ConfigField) -> bool {
        self.model
            .as_ref()
            .and_then(|model| field.value(model).ok().flatten())
            .is_some()
    }

    fn reset_field(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let field = &fields(self.target.format())[ix];
        if !self.sync && !self.field_disabled(field, cx) {
            self.update_model(window, cx, |model| field.set(model, None).err());
        }
    }

    fn clear_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter
            .update(cx, |state, cx| state.set_value("", window, cx));
        cx.notify();
    }

    fn toggle_advanced(&mut self, scroll_to_section: bool, cx: &mut Context<Self>) {
        self.advanced = !self.advanced;
        if self.advanced && scroll_to_section {
            self.scroll.scroll_to_top_of_item(1);
        }
        cx.notify();
    }

    fn field_error(&self, field: &ConfigField) -> Option<String> {
        [self.validation.error.as_ref(), self.error.as_ref()]
            .into_iter()
            .flatten()
            .find(|error| match error.kind() {
                ErrorKind::ValidationFailed { field: id, .. } => id.as_str() == field.id(),
                ErrorKind::DefaultUserUnverified { .. } => field.id() == "user.default",
                _ => false,
            })
            .map(wsldesktop_ui::error::render)
    }

    fn render_field(
        &self,
        ix: usize,
        field: &ConfigField,
        show_advanced_tag: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let field_id = field.id();
        let target_id = self.target.id();
        let id = format!("config-{target_id}-{field_id}-input");
        let disabled = self.field_disabled(field, cx);
        let customized = self.field_is_customized(field);
        let input = match &self.inputs[ix] {
            FieldInput::Text(input) => Input::new(input)
                .id(id)
                .aria_label(tr!(field.label))
                .disabled(disabled)
                .w_full()
                .into_any_element(),
            FieldInput::Choice(input) => Select::new(input)
                .id(id)
                .accessibility_label(tr!(field.label))
                .disabled(disabled)
                .w_full()
                .into_any_element(),
        };
        let header_left = h_flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap_1p5()
            .when(customized, |row| {
                row.child(
                    div()
                        .size_1p5()
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(cx.theme().primary),
                )
            })
            .child(
                div()
                    .text_sm()
                    .font_medium()
                    .text_color(cx.theme().foreground)
                    .truncate()
                    .child(tr!(field.label)),
            )
            .child(
                muted_xs(field_id.clone(), cx)
                    .font_family(cx.theme().mono_font_family.clone())
                    .truncate(),
            )
            .when(field.experimental, |row| {
                row.child(semantic_tag(
                    StatusTone::Warning,
                    tr!("config.experimental_badge"),
                    cx,
                ))
            })
            .when(
                show_advanced_tag && field.advanced && !field.experimental,
                |row| {
                    row.child(semantic_tag(
                        StatusTone::Muted,
                        tr!("config.advanced_options"),
                        cx,
                    ))
                },
            );
        let header =
            h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(header_left)
                .when(customized && !disabled, |row| {
                    row.child(
                        Button::new(format!("config-{target_id}-{field_id}-reset"))
                            .ghost()
                            .xsmall()
                            .icon(IconName::RotateCcw)
                            .accessibility_label(tr!("config.reset_field"))
                            .tooltip(tr!("config.reset_field"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.reset_field(ix, window, cx)
                            })),
                    )
                });
        let input_row = h_flex()
            .gap_2()
            .child(div().flex_1().min_w_0().child(input))
            .when(matches!(field.kind, FieldKind::WindowsPath), |view| {
                view.child(
                    Button::new(format!("config-{target_id}-{field_id}-browse"))
                        .outline()
                        .label(tr!("config.browse"))
                        .disabled(disabled)
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.pick_path(ix, window, cx)),
                        ),
                )
            });
        let pre_notes = [self.field_hint(field), self.default_hint(field)];
        let post_notes = [
            field.minimum_wsl.map(|v| {
                tr!(
                    "config.requires_wsl",
                    version = format!("{}.{}.{}", v[0], v[1], v[2])
                )
            }),
            field
                .minimum_windows
                .map(|b| tr!("config.requires_windows", build = b)),
        ];
        v_flex()
            .gap_1()
            .child(header)
            .child(input_row)
            .children(pre_notes.into_iter().flatten().map(|t| muted_xs(t, cx)))
            .children(
                self.validation
                    .soft_warnings
                    .iter()
                    .filter(|(id, _)| id.eq_ignore_ascii_case(&field_id))
                    .map(|(_, msg)| warning_text(msg.clone(), cx)),
            )
            .when_some(self.field_error(field), |view, error| {
                view.child(
                    danger_text(error, cx)
                        .id(format!("config-{target_id}-{field_id}-error"))
                        .test_support(),
                )
            })
            .children(post_notes.into_iter().flatten().map(|t| muted_xs(t, cx)))
            .into_any_element()
    }

    fn render_advanced_section(
        &self,
        total: usize,
        customized: usize,
        experimental: Vec<AnyElement>,
        regular: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let primary_badge = (customized > 0).then(|| {
            (
                StatusTone::Primary,
                tr!("config.customized_count", count = customized).into(),
            )
        });
        let toggle = disclosure_button(
            "config-advanced-section-toggle",
            tr!("config.advanced"),
            Some(tr!("config.advanced_description").into()),
            primary_badge,
            Some(tr!("config.options_count", count = total).into()),
            self.advanced,
            cx,
        )
        .on_click(cx.listener(|this, _, _, cx| this.toggle_advanced(false, cx)));
        let (has_exp, has_reg) = (!experimental.is_empty(), !regular.is_empty());
        test_col("config-advanced-section")
            .w_full()
            .min_w_0()
            .gap_3()
            .px_4()
            .pt_3()
            .pb_4()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(toggle)
            .when(self.advanced && has_exp, |s| {
                let header = v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                Icon::new(IconName::FlaskConical)
                                    .xsmall()
                                    .text_color(cx.theme().warning),
                            )
                            .child(heading_sm(tr!("config.experimental_section"), cx))
                            .child(semantic_tag(
                                StatusTone::Warning,
                                tr!("config.experimental_badge"),
                                cx,
                            )),
                    )
                    .child(muted_xs(tr!("config.experimental_notice"), cx));
                s.child(
                    accent_group(
                        "config-experimental-group",
                        cx.theme().warning.opacity(0.55),
                    )
                    .child(header)
                    .children(experimental),
                )
            })
            .when(self.advanced && has_reg, |s| {
                s.child(
                    accent_group("config-advanced-group", cx.theme().border)
                        .when(has_exp, |g| {
                            g.child(heading_sm(tr!("config.advanced_options"), cx))
                        })
                        .children(regular),
                )
            })
            .into_any_element()
    }

    fn render_form(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let raw_query = self.filter.read(cx).value().trim().to_owned();
        let query = raw_query.to_lowercase();
        let all_fields = fields(self.target.format());
        let mut children: Vec<AnyElement> = Vec::new();
        if !query.is_empty() {
            let mut matched = Vec::new();
            let mut group = "";
            for (ix, field) in all_fields.iter().enumerate() {
                if !tr!(field.label).to_lowercase().contains(&query)
                    && !field.id().to_lowercase().contains(&query)
                {
                    continue;
                }
                push_group_header(&mut matched, &mut group, field.group);
                matched.push(self.render_field(ix, field, true, cx));
            }
            let body = if matched.is_empty() {
                let clear = Button::new("config-filter-reset")
                    .outline()
                    .small()
                    .label(tr!("config.filter_clear"))
                    .on_click(cx.listener(|this, _, window, cx| this.clear_filter(window, cx)));
                test_col("config-filter-empty")
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .p_4()
                    .child(muted_sm(tr!("config.filter_empty", query = raw_query), cx))
                    .child(h_flex().child(clear))
                    .into_any_element()
            } else {
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_3()
                    .p_4()
                    .children(matched)
                    .into_any_element()
            };
            children.push(body);
        } else {
            let (mut standard, mut experimental, mut regular) =
                (Vec::new(), Vec::new(), Vec::new());
            let mut group = "";
            for (ix, field) in all_fields.iter().enumerate() {
                if field.advanced {
                    if self.advanced {
                        let rendered = self.render_field(ix, field, false, cx);
                        if field.experimental {
                            experimental.push(rendered);
                        } else {
                            regular.push(rendered);
                        }
                    }
                    continue;
                }
                push_group_header(&mut standard, &mut group, field.group);
                standard.push(self.render_field(ix, field, false, cx));
            }
            children.push(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_3()
                    .px_4()
                    .pt_4()
                    .pb_3()
                    .children(standard)
                    .into_any_element(),
            );
            let (total, customized) = self.advanced_stats();
            if total > 0 {
                children.push(self.render_advanced_section(
                    total,
                    customized,
                    experimental,
                    regular,
                    cx,
                ));
            }
        }
        v_flex()
            .id("config-form-scroll")
            .test_support()
            .size_full()
            .min_h_0()
            .bg(cx.theme().group_box)
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius_lg)
            .shadow(tactile_panel_shadows(cx))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .children(children)
            .vertical_scrollbar(&self.scroll)
    }

    fn ghost_btn(
        id: &'static str,
        icon: IconName,
        label: String,
        disabled: bool,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Button {
        Button::new(id)
            .ghost()
            .icon(icon)
            .label(label)
            .disabled(disabled)
            .on_click(cx.listener(move |this, _, window, cx| on_click(this, window, cx)))
    }

    fn render_toolbar(&self, wakeup: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let weak = cx.entity().downgrade();
        let reset_disabled = self.readonly();
        let mode_btn = |id: &'static str, key: &str, form, cx: &mut Context<Self>| {
            Button::new(id)
                .outline()
                .label(tr!(key))
                .selected(self.form == form)
                .disabled(self.saving)
                .on_click(cx.listener(move |this, _, _, cx| this.switch_form(form, cx)))
        };
        let form_btn = mode_btn("config-form", "config.form", true, cx);
        let source_btn = mode_btn("config-source", "config.source", false, cx);
        let reload = Self::ghost_btn(
            "config-reload",
            IconName::RefreshCw,
            tr!("config.reload"),
            self.loading || self.saving || self.confirming || wakeup || self.identity_changed,
            cx,
            |this, window, cx| this.request_reload(window, cx),
        );
        let more = Button::new("config-more")
            .ghost()
            .icon(IconName::Ellipsis)
            .accessibility_label(tr!("config.more"))
            .disabled(self.loading || self.saving || self.confirming || self.model.is_none())
            .dropdown_menu(move |menu, _, _| {
                let weak = weak.clone();
                menu.item(
                    PopupMenuItem::new(tr!("config.reset_defaults"))
                        .disabled(reset_disabled)
                        .on_click(move |_, window, cx| {
                            let _ = weak.update(cx, |this, cx| this.confirm_reset(window, cx));
                        }),
                )
            });
        let external_key = if matches!(self.target, ConfigTarget::Distro(_)) {
            "config.edit_copy"
        } else {
            "config.external_editor"
        };
        let external = Self::ghost_btn(
            "config-external",
            IconName::ExternalLink,
            tr!(external_key),
            self.external_disabled(),
            cx,
            |this, window, cx| this.open_external(window, cx),
        );
        let backups = Self::ghost_btn(
            "config-backups",
            IconName::Clock,
            tr!("config.backups"),
            self.loading || self.saving || wakeup || self.identity_changed || self.model.is_none(),
            cx,
            |this, window, cx| {
                if let Some(model) = &this.model {
                    super::backups::open_backups(
                        cx.entity().downgrade(),
                        this.target.clone(),
                        model.source().to_owned(),
                        window,
                        cx,
                    );
                }
            },
        );
        let save = Button::new("config-save")
            .primary()
            .icon(IconName::Check)
            .label(tr!("common.save"))
            .disabled(self.readonly() || !self.is_dirty() || self.validation.error.is_some())
            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx)));
        test_row("config-toolbar")
            .w_full()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(form_btn)
            .child(source_btn)
            .child(reload)
            .child(div().flex_1())
            .child(more)
            .child(external)
            .child(backups)
            .child(save)
    }

    fn render_form_controls(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let has_filter = !self.filter.read(cx).value().trim().is_empty();
        let (total, customized) = self.advanced_stats();
        let advanced_label = if customized > 0 {
            format!("{} ({customized}/{total})", tr!("config.advanced"))
        } else {
            format!("{} ({total})", tr!("config.advanced"))
        };
        let search = Input::new(&self.filter)
            .id("config-filter-input")
            .small()
            .prefix(
                Icon::new(IconName::Search)
                    .xsmall()
                    .text_color(cx.theme().muted_foreground),
            )
            .aria_label(tr!("config.filter_placeholder"));
        let clear = Button::new("config-filter-clear")
            .ghost()
            .xsmall()
            .icon(IconName::X)
            .accessibility_label(tr!("config.filter_clear"))
            .tooltip(tr!("config.filter_clear"))
            .on_click(cx.listener(|this, _, window, cx| this.clear_filter(window, cx)));
        let filter_row = h_flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap_1p5()
            .child(div().flex_1().min_w_0().child(search))
            .when(has_filter, |row| row.child(clear));
        let adv_btn = Button::new("config-advanced")
            .outline()
            .small()
            .icon(IconName::SlidersHorizontal)
            .label(advanced_label)
            .selected(self.advanced)
            .aria_expanded(self.advanced)
            .on_click(cx.listener(|this, _, _, cx| this.toggle_advanced(true, cx)));
        test_row("config-form-controls")
            .w_full()
            .items_center()
            .gap_2()
            .child(filter_row)
            .when(total > 0, |row| row.child(adv_btn))
    }
}

impl Render for ConfigEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _ = &self.subscriptions;
        let error = self
            .error
            .as_ref()
            .or(self.validation.error.as_ref())
            .filter(|_| self.model.is_some() || self.error.is_some())
            .map(wsldesktop_ui::error::render);
        let wakeup = self.needs_wakeup() && !self.identity_changed;
        let restart_scopes: Vec<_> = self
            .stores
            .settings()
            .read(cx)
            .config_restarts()
            .filter(|scope| scope.matches_target(&self.target))
            .cloned()
            .collect();
        let show_customize = self.model.is_some()
            && self.readonly()
            && !self.loading
            && !self.saving
            && self.target.format() == ConfigFormat::WslcSettings;
        let show_unlock = matches!(&self.target, ConfigTarget::Distro(r) if r.distro().is_managed)
            && !self.unlocked;
        test_col("config-editor")
            .size_full()
            .min_h_0()
            .gap_3()
            .child(self.render_toolbar(wakeup, cx))
            .children(self.render_environment_guidance(cx))
            .when_some(self.external_copy.as_ref(), |view, path| {
                let load = Button::new("config-load-copy")
                    .outline()
                    .label(tr!("config.load_copy"))
                    .disabled(self.readonly())
                    .on_click(
                        cx.listener(|this, _, window, cx| this.load_external_copy(window, cx)),
                    );
                view.child(
                    test_col("config-edit-copy")
                        .gap_1()
                        .child(muted_xs(tr!("config.copy_body", path = path.display()), cx))
                        .child(h_flex().child(load)),
                )
            })
            .when(!restart_scopes.is_empty(), |view| {
                let banners = restart_scopes
                    .into_iter()
                    .map(|scope| self.render_restart_banner(scope, cx).into_any_element());
                view.child(
                    div()
                        .id("config-restart-banner")
                        .test_support()
                        .max_h(rems(12.))
                        .flex_shrink_0()
                        .overflow_y_scroll()
                        .track_scroll(&self.restart_scroll)
                        .child(v_flex().gap_3().pr_4().children(banners))
                        .vertical_scrollbar(&self.restart_scroll),
                )
            })
            .when(wakeup, |view| {
                let btn = Button::new("config-wakeup")
                    .label(tr!("config.wakeup"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        if let ConfigTarget::Distro(request) = &this.target {
                            this.target = ConfigTarget::Distro(Box::new(
                                request.as_ref().clone().with_wakeup(),
                            ));
                        }
                        this.request_reload(window, cx);
                    }));
                view.child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(tr!("config.wakeup_body")),
                )
                .child(h_flex().child(btn))
            })
            .when(self.loading, |view| view.child(tr!("common.loading")))
            .when(show_customize, |view| {
                view.child(tr!("config.missing_defaults")).child(
                    h_flex().child(
                        Button::new("config-customize")
                            .label(tr!("config.customize"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.customizing = true;
                                cx.notify();
                            })),
                    ),
                )
            })
            .when(show_unlock, |view| {
                view.child(tr!("config.managed_readonly")).child(
                    h_flex().child(
                        Button::new("config-unlock")
                            .label(tr!("config.unlock"))
                            .disabled(self.loading || self.saving || self.identity_changed)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.request_unlock(window, cx)),
                            ),
                    ),
                )
            })
            .when_some(error, |view, error| {
                view.child(danger_text(error, cx).id("config-error").test_support())
            })
            .when(!self.validation.unknown_paths.is_empty(), |view| {
                let msg = tr!(
                    "config.unknown_keys",
                    keys = self.validation.unknown_summary()
                );
                view.child(
                    warning_text(msg, cx)
                        .id("config-unknown-keys")
                        .test_support(),
                )
            })
            .when(!self.validation.duplicates.is_empty(), |view| {
                let keys = join_first_n(&self.validation.duplicates, 8);
                let dedup = Button::new("config-deduplicate")
                    .outline()
                    .label(tr!("config.deduplicate"))
                    .disabled(self.readonly())
                    .on_click(cx.listener(|this, _, window, cx| this.deduplicate(window, cx)));
                view.child(
                    h_flex()
                        .gap_2()
                        .child(
                            warning_text(tr!("config.duplicate_summary", keys = keys), cx).flex_1(),
                        )
                        .child(dedup),
                )
            })
            .when(self.identity_changed, |view| {
                view.child(
                    div()
                        .id("config-identity-changed")
                        .test_support()
                        .child(tr!("config.identity_changed")),
                )
            })
            .when(self.model.is_some() && !wakeup, |view| {
                if self.form {
                    view.child(self.render_form_controls(cx)).child(
                        div()
                            .flex_1()
                            .w_full()
                            .min_h_0()
                            .child(self.render_form(cx)),
                    )
                } else {
                    view.child(
                        div()
                            .id("config-source-editor")
                            .test_support()
                            .flex_1()
                            .w_full()
                            .min_h_0()
                            .child(
                                Editor::new(&self.raw)
                                    .h(relative(1.))
                                    .readonly(self.readonly())
                                    .aria_label(tr!("config.source")),
                            ),
                    )
                }
            })
    }
}

fn accent_group(
    id: &'static str,
    color: Hsla,
) -> impl IntoElement + ParentElement + Styled + gpui_kit::StatefulInteractiveElement {
    test_col(id).gap_3().pl_3().border_l_2().border_color(color)
}

fn join_first_n(items: &[String], n: usize) -> String {
    items.iter().take(n).cloned().collect::<Vec<_>>().join(", ")
}

fn push_group_header(target: &mut Vec<AnyElement>, current: &mut &'static str, next: &'static str) {
    if *current != next {
        *current = next;
        target.push(
            div()
                .text_sm()
                .font_semibold()
                .pt_2()
                .child(tr!(next))
                .into_any_element(),
        );
    }
}

fn is_valid_windows_path(path: &Path) -> bool {
    WslConfigDocument::from_bytes(Vec::new())
        .is_ok_and(|document| document.with_install_location(path).is_ok())
}

fn wslc_effective_value(
    document: &WslcSettingsDocument,
    setting: WslcSetting,
    fallback: &str,
) -> String {
    document
        .value(setting)
        .ok()
        .flatten()
        .filter(|value| value != "default")
        .or_else(|| setting.default_value().map(str::to_owned))
        .unwrap_or_else(|| fallback.into())
}

fn choice_items(field: &ConfigField, current: Option<&str>) -> SearchableVec<SharedString> {
    let values: &[&str] = match field.kind {
        FieldKind::Boolean => &["true", "false"],
        FieldKind::Choice(values) => values,
        _ => &[],
    };
    let mut items: Vec<SharedString> = vec![tr!("config.use_default").into()];
    items.extend(values.iter().map(|value| (*value).into()));
    if let Some(value) = current
        && !items.iter().any(|item| item.as_ref() == value)
    {
        items.push(value.to_owned().into());
    }
    SearchableVec::new(items)
}

fn reset_warnings(snapshot: &ConfigSnapshot) -> Vec<String> {
    let ConfigDocument::WslcSettings(document) = snapshot.document() else {
        return Vec::new();
    };
    WSLC_SENSITIVE_SETTINGS
        .into_iter()
        .filter_map(|(setting, key, default)| {
            let old = wslc_effective_value(document, setting, default);
            (old != default).then(|| tr!(key, old = old, new = default))
        })
        .collect()
}

fn version_at_least(version: Option<&str>, minimum: [u32; 3]) -> bool {
    let Some(version) = version else {
        return false;
    };
    let Some(start) = version.find(|ch: char| ch.is_ascii_digit()) else {
        return false;
    };
    let numbers: Vec<_> = version[start..]
        .split('.')
        .take(3)
        .filter_map(|part| {
            part.split(|ch: char| !ch.is_ascii_digit())
                .next()?
                .parse::<u32>()
                .ok()
        })
        .collect();
    numbers.len() == 3 && numbers.as_slice() >= minimum.as_slice()
}
