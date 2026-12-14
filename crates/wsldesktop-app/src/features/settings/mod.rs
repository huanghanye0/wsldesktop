use crate::{events::StoreEvent, services::EffectiveLocale};
use configuration::ConfigRestartScope;
use gpui_kit::{
    App, Context, Div, ElementId, EventEmitter, InteractiveElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, TestSupportExt, WeakEntity, Window,
    component::{
        Disableable, WindowExt,
        button::{Button, ButtonVariants},
        h_flex, v_flex,
    },
    div,
};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    rc::Rc,
};
use wsldesktop_core::{
    diagnostic::LogLevel,
    error::{DomainError, DomainResult, ErrorKind},
    ports::ReleaseInfo,
    settings::AppSettings,
    telemetry::{AppAutostartRegistration, AppAutostartStatus},
};
use wsldesktop_ui::{primitives::cancel_dialog_button, tr};

pub(crate) mod about;
pub(crate) mod configuration;
pub(crate) mod desktop_preferences;
mod diagnostic_export;
pub(crate) mod diagnostics_preferences;
pub(crate) mod install_location;
pub(crate) mod update;
mod update_view;
mod workload_autostart;
mod workload_preferences;

pub(crate) use diagnostic_export::open_export_dialog;
pub(crate) use update_view::{init as init_update_view, open_release_notes};
pub use workload_autostart::WorkloadAutostartChange;

pub(in crate::features::settings) type LeaveAction = Rc<dyn Fn(&mut Window, &mut App)>;

pub(in crate::features::settings) struct LeaveDialogSpec {
    pub saving: bool,
    pub dirty: bool,
    pub save_disabled: bool,
    pub cancel_id: &'static str,
    pub discard_id: &'static str,
    pub save_id: &'static str,
}

pub(in crate::features::settings) async fn recv_domain<T>(
    receiver: async_channel::Receiver<DomainResult<T>>,
) -> DomainResult<T> {
    receiver
        .recv()
        .await
        .unwrap_or_else(|_| Err(DomainError::new(ErrorKind::CommandFailed)))
}

pub(in crate::features::settings) fn defer_update<E: 'static>(
    weak: WeakEntity<E>,
    window: &mut Window,
    cx: &mut App,
    f: impl FnOnce(&mut E, &mut Window, &mut Context<E>) + 'static,
) {
    window.defer(cx, move |window, cx| {
        let _ = weak.update(cx, |this, cx| f(this, window, cx));
    });
}

pub(in crate::features::settings) fn open_unsaved_leave_dialog(
    spec: LeaveDialogSpec,
    action: LeaveAction,
    on_discard: impl Fn(&mut Window, &mut App) -> bool + 'static,
    on_save: impl Fn(LeaveAction, &mut Window, &mut App) -> bool + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    if spec.saving {
        window.open_dialog(cx, |dialog, _, _| {
            dialog
                .title(tr!("config.saving_title"))
                .child(tr!("config.saving_body"))
        });
        return;
    }
    if !spec.dirty {
        window.defer(cx, move |window, cx| action(window, cx));
        return;
    }
    let (on_discard, on_save) = (Rc::new(on_discard), Rc::new(on_save));
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let (discard_fn, save_fn, enter_fn) =
            (on_discard.clone(), on_save.clone(), on_save.clone());
        let (discard_act, save_act, enter_act) = (action.clone(), action.clone(), action.clone());
        let discard = Button::new(spec.discard_id)
            .label(tr!("common.discard"))
            .on_click(move |_, window, cx| {
                if discard_fn(window, cx) {
                    let act = discard_act.clone();
                    window.close_dialog(cx);
                    window.defer(cx, move |window, cx| act(window, cx));
                }
            });
        let save = Button::new(spec.save_id)
            .primary()
            .label(tr!("common.save"))
            .disabled(spec.save_disabled)
            .on_click(move |_, window, cx| {
                if save_fn(save_act.clone(), window, cx) {
                    window.close_dialog(cx);
                }
            });
        dialog
            .title(tr!("shell.unsaved_title"))
            .child(tr!("shell.unsaved_body"))
            .footer(
                gpui_kit::Styled::gap_2(h_flex())
                    .child(cancel_dialog_button(spec.cancel_id))
                    .child(discard)
                    .child(save),
            )
            .on_ok(move |_, window, cx| enter_fn(enter_act.clone(), window, cx))
    });
}

pub(in crate::features::settings) fn aria_label_text(
    id: impl Into<ElementId>,
    role: Role,
    text: impl Into<SharedString>,
) -> impl gpui_kit::IntoElement + ParentElement + gpui_kit::Styled + StatefulInteractiveElement {
    let text: SharedString = text.into();
    div()
        .id(id)
        .role(role)
        .test_support()
        .aria_label(text.clone())
        .child(text)
}

pub(in crate::features::settings) fn test_col(
    id: impl Into<ElementId>,
) -> impl gpui_kit::IntoElement + ParentElement + gpui_kit::Styled + StatefulInteractiveElement {
    v_flex().id(id).test_support()
}

pub(in crate::features::settings) fn test_row(
    id: impl Into<ElementId>,
) -> impl gpui_kit::IntoElement + ParentElement + gpui_kit::Styled + StatefulInteractiveElement {
    h_flex().id(id).test_support()
}

pub(in crate::features::settings) fn settings_col() -> Div {
    use gpui_kit::Styled;
    v_flex().w_full().min_w_0().gap_2()
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum AutostartActivity {
    #[default]
    Idle,
    Reading,
    Writing,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateCheckState {
    #[default]
    Idle,
    Checking,
    Available(Box<ReleaseInfo>),
    UpToDate,
    Failed(DomainError),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateInstallState {
    #[default]
    Idle,
    Downloading {
        version: String,
        transferred_bytes: u64,
        total_bytes: Option<u64>,
    },
    Launched {
        version: String,
    },
    Restarting {
        version: String,
    },
    Failed(DomainError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocaleChanged {
    epoch: u64,
    locale: EffectiveLocale,
}

impl LocaleChanged {
    pub fn epoch(self) -> u64 {
        self.epoch
    }
    pub fn locale(self) -> EffectiveLocale {
        self.locale
    }
}

pub struct AppSettingsStore {
    log_level: LogLevel,
    log_level_pending: bool,
    log_level_error: Option<DomainError>,
    include_background_probes: bool,
    preferences: AppSettings,
    locale: EffectiveLocale,
    locale_epoch: u64,
    update_check: UpdateCheckState,
    update_install: UpdateInstallState,
    autostart: AppAutostartStatus,
    autostart_other_executable: Option<PathBuf>,
    autostart_activity: AutostartActivity,
    autostart_error: Option<DomainError>,
    pending_workload_change: Option<WorkloadAutostartChange>,
    persistence_error: Option<DomainError>,
    config_restarts: BTreeMap<String, ConfigRestartScope>,
}

impl EventEmitter<StoreEvent> for AppSettingsStore {}
impl EventEmitter<LocaleChanged> for AppSettingsStore {}

impl AppSettingsStore {
    pub fn new(preferences: AppSettings) -> Self {
        Self {
            log_level: LogLevel::Info,
            log_level_pending: false,
            log_level_error: None,
            include_background_probes: false,
            preferences,
            locale: EffectiveLocale::En,
            locale_epoch: 0,
            update_check: UpdateCheckState::Idle,
            update_install: UpdateInstallState::Idle,
            autostart: AppAutostartStatus::Unknown,
            autostart_other_executable: None,
            autostart_activity: AutostartActivity::Idle,
            autostart_error: None,
            pending_workload_change: None,
            persistence_error: None,
            config_restarts: BTreeMap::new(),
        }
    }
    pub fn preferences(&self) -> &AppSettings {
        &self.preferences
    }
    pub(crate) fn with_log_level(mut self, level: LogLevel) -> Self {
        self.log_level = level;
        self
    }
    pub fn log_level(&self) -> LogLevel {
        self.log_level
    }
    pub fn is_log_level_pending(&self) -> bool {
        self.log_level_pending
    }
    pub fn log_level_error(&self) -> Option<&DomainError> {
        self.log_level_error.as_ref()
    }
    pub fn is_background_probe_logging_enabled(&self) -> bool {
        self.include_background_probes
    }
    pub fn request_log_level(&mut self, level: LogLevel, cx: &mut Context<Self>) {
        if self.log_level_pending || self.log_level == level {
            return;
        }
        self.log_level_pending = true;
        self.log_level_error = None;
        cx.notify();
        cx.emit(StoreEvent::LogLevelRequested(level));
    }
    pub(crate) fn apply_log_level(
        &mut self,
        result: DomainResult<LogLevel>,
        cx: &mut Context<Self>,
    ) {
        self.log_level_pending = false;
        match result {
            Ok(level) => self.log_level = level,
            Err(error) => self.log_level_error = Some(error),
        }
        cx.notify();
    }
    pub fn set_include_background_probes(&mut self, include: bool, cx: &mut Context<Self>) {
        if self.include_background_probes == include {
            return;
        }
        self.include_background_probes = include;
        cx.notify();
        cx.emit(StoreEvent::BackgroundProbesChanged(include));
    }
    pub fn autostart(&self) -> AppAutostartStatus {
        if self.autostart_other_executable.is_some() {
            AppAutostartStatus::Unknown
        } else {
            self.autostart
        }
    }
    pub fn autostart_other_executable(&self) -> Option<&Path> {
        self.autostart_other_executable.as_deref()
    }
    pub fn is_autostart_pending(&self) -> bool {
        self.autostart_activity != AutostartActivity::Idle
    }
    pub fn is_autostart_writing(&self) -> bool {
        self.autostart_activity == AutostartActivity::Writing
    }
    pub fn autostart_error(&self) -> Option<&DomainError> {
        self.autostart_error.as_ref()
    }
    pub fn request_autostart(&mut self, enabled: Option<bool>, cx: &mut Context<Self>) {
        if self.is_autostart_pending() {
            return;
        }
        self.autostart_activity = if enabled.is_some() {
            AutostartActivity::Writing
        } else {
            AutostartActivity::Reading
        };
        self.autostart_error = None;
        cx.notify();
        cx.emit(StoreEvent::AppAutostartRequested(enabled));
    }
    pub(crate) fn apply_autostart(
        &mut self,
        result: DomainResult<AppAutostartRegistration>,
        cx: &mut Context<Self>,
    ) {
        self.autostart_activity = AutostartActivity::Idle;
        match result {
            Ok(registration) => {
                self.autostart = registration.status();
                self.autostart_other_executable =
                    registration.other_executable().map(Path::to_owned);
                self.autostart_error = None;
            }
            Err(error) => {
                self.autostart = AppAutostartStatus::Unknown;
                self.autostart_other_executable = None;
                self.autostart_error = Some(error);
            }
        }
        if let Some(change) = self.pending_workload_change.take()
            && self.autostart() == AppAutostartStatus::Enabled
        {
            self.apply_workload_autostart(change, cx);
        }
        cx.notify();
    }
    pub(crate) fn config_restarts(&self) -> impl Iterator<Item = &ConfigRestartScope> {
        self.config_restarts.values()
    }
    pub(crate) fn require_config_restart(
        &mut self,
        scope: ConfigRestartScope,
        cx: &mut Context<Self>,
    ) {
        self.config_restarts.insert(scope.key(), scope);
        cx.notify();
    }
    pub(crate) fn retain_config_restarts(
        &mut self,
        keep: impl Fn(&ConfigRestartScope) -> bool,
        cx: &mut Context<Self>,
    ) {
        let count = self.config_restarts.len();
        self.config_restarts.retain(|_, scope| keep(scope));
        if count != self.config_restarts.len() {
            cx.notify();
        }
    }
    pub fn locale_epoch(&self) -> u64 {
        self.locale_epoch
    }
    pub fn locale(&self) -> EffectiveLocale {
        self.locale
    }
    pub fn update_check(&self) -> &UpdateCheckState {
        &self.update_check
    }
    pub fn update_install(&self) -> &UpdateInstallState {
        &self.update_install
    }
    pub fn persistence_error(&self) -> Option<&DomainError> {
        self.persistence_error.as_ref()
    }
    pub(crate) fn set_persistence_error(
        &mut self,
        error: Option<DomainError>,
        cx: &mut Context<Self>,
    ) {
        if self.persistence_error != error {
            self.persistence_error = error;
            cx.notify();
        }
    }
    pub fn has_update_badge(&self) -> bool {
        self.preferences.update_check_enabled
            && matches!(
                &self.update_check,
                UpdateCheckState::Available(release)
                    if (!release.is_prerelease || self.preferences.include_prerelease)
                        && self.preferences.skipped_version.as_deref() != Some(&release.version)
            )
    }
    pub fn set_preferences(&mut self, preferences: AppSettings, cx: &mut Context<Self>) {
        if self.preferences == preferences {
            return;
        }
        self.preferences = preferences;
        cx.notify();
        cx.emit(StoreEvent::PreferencesChanged(self.preferences.clone()));
    }
    pub(in crate::features::settings) fn update_preferences(
        &mut self,
        update: impl FnOnce(&mut AppSettings),
        cx: &mut Context<Self>,
    ) {
        let mut preferences = self.preferences.clone();
        update(&mut preferences);
        self.set_preferences(preferences, cx);
    }
    pub fn set_update_check(&mut self, state: UpdateCheckState, cx: &mut Context<Self>) {
        if self.update_check != state {
            self.update_check = state;
            if !matches!(self.update_install, UpdateInstallState::Downloading { .. }) {
                self.update_install = UpdateInstallState::Idle;
            }
            cx.notify();
        }
    }
    pub fn set_update_install(&mut self, state: UpdateInstallState, cx: &mut Context<Self>) {
        if self.update_install != state {
            self.update_install = state;
            cx.notify();
        }
    }
    pub(crate) fn apply_locale(&mut self, locale: EffectiveLocale, cx: &mut Context<Self>) {
        if self.locale == locale && self.locale_epoch != 0 {
            return;
        }
        self.locale = locale;
        self.locale_epoch = self
            .locale_epoch
            .checked_add(1)
            .expect("locale epochs exhausted");
        cx.notify();
        cx.emit(LocaleChanged {
            epoch: self.locale_epoch,
            locale,
        });
    }
}
