use crate::{
    coordinator::AppStores,
    events::StoreEvent,
    refresh::{RefreshEpoch, RefreshState},
};
use gpui_kit::{
    App, Context, Div, ElementId, Entity, EventEmitter, Pixels, SharedString, Subscription,
    TestSupportExt, Window,
    assets::IconName,
    component::{
        ActiveTheme, Disableable, Sizable, WindowExt,
        button::{Button, ButtonVariants},
        checkbox::Checkbox,
        form::{Field, Form},
        input::{Input, InputState},
        v_flex,
    },
    div,
    prelude::*,
};
use std::collections::{BTreeMap, BTreeSet};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind, ValidationCode},
    ports::{WslcEnvironment, WslcResource, WslcSession, WslcSnapshot},
    resource_lock::WslcResourceKind,
    wslc::{WslcEvent, credentials::RegistryCredential},
};
use wsldesktop_ui::{primitives::muted_xs, tr};

pub mod commands;
pub mod inspector;
pub mod resource_commands;
mod resource_confirmation;
mod resource_dialog;
mod resources_view;
mod run_dialog;
pub(crate) mod session;
pub mod sync;
mod view;
mod workflow;

pub(crate) use resource_dialog::open_resource_dialog;
pub(crate) use resources_view::{ResourceDialogAction, ResourceRequested};
pub(crate) use run_dialog::open_run_dialog;
pub use view::WslcView;
pub(crate) use view::{RunRequested, init};
pub use workflow::transfer_wslc_image;

const SESSION_RESOURCE_KINDS: [WslcResourceKind; 4] = [
    WslcResourceKind::Container,
    WslcResourceKind::Image,
    WslcResourceKind::Volume,
    WslcResourceKind::Network,
];

pub(crate) fn resource_selection_id(resource: &WslcResource) -> &str {
    if resource.kind == WslcResourceKind::Image {
        &resource.name
    } else {
        &resource.id
    }
}
pub(super) fn is_session_ready(session: &WslcSession) -> bool {
    session.is_active && session.is_accessible
}
pub(super) fn same_session_identity(a: &WslcSession, b: &WslcSession) -> bool {
    a.id == b.id && a.runtime_id == b.runtime_id && a.creator_pid == b.creator_pid
}
pub(super) fn prop_str<'a>(resource: &'a WslcResource, key: &str) -> Option<&'a str> {
    resource.properties().get(key).and_then(|v| v.as_str())
}
pub(super) fn json_str<'a>(value: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(|v| v.as_str())
}
pub(super) fn map_str<'a>(
    value: &'a serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Option<&'a str> {
    value.get(key).and_then(|v| v.as_str())
}
pub(super) fn is_vhd_volume(resource: &WslcResource) -> bool {
    resource.kind == WslcResourceKind::Volume && prop_str(resource, "Driver") == Some("vhd")
}
pub(super) fn inspect_id_key(kind: WslcResourceKind) -> &'static str {
    if kind == WslcResourceKind::Volume {
        "Name"
    } else {
        "Id"
    }
}
pub(super) fn invalid_field(field: &str, code: ValidationCode) -> DomainError {
    DomainError::new(ErrorKind::ValidationFailed {
        field: field.into(),
        code,
    })
}
pub(super) fn fill_col(id: &'static str) -> impl IntoElement + ParentElement + Styled {
    v_flex().id(id).test_support().size_full().min_h_0()
}
pub(super) fn flex_fill() -> Div {
    div().flex_1().min_h_0().w_full()
}
pub(super) fn dialog_frame(
    id: &'static str,
    window: &Window,
) -> impl IntoElement + ParentElement + Styled {
    v_flex()
        .id(id)
        .test_support()
        .w_full()
        .h(gpui_kit::rems(24.))
        .max_h(window.viewport_size().height * 0.65)
        .gap_3()
}
pub(super) fn bordered_bg(el: Div, cx: &App) -> Div {
    el.bg(cx.theme().background)
        .border_1()
        .border_color(cx.theme().border)
        .rounded(cx.theme().radius)
}
pub(super) fn bordered_group(el: Div, cx: &App) -> Div {
    el.bg(cx.theme().group_box)
        .border_1()
        .border_color(cx.theme().border)
        .rounded(cx.theme().radius)
}
pub(super) fn mono_xs(text: impl Into<SharedString>, cx: &App) -> Div {
    muted_xs(text, cx)
        .font_family(cx.theme().mono_font_family.clone())
        .truncate()
}
pub(super) fn small_icon_btn(
    id: impl Into<ElementId>,
    icon: IconName,
    label: &'static str,
) -> Button {
    Button::new(id).small().icon(icon).label(tr!(label))
}
pub(super) fn ellipsis_menu_btn(
    id: impl Into<ElementId>,
    label: &'static str,
    disabled: bool,
) -> Button {
    Button::new(id)
        .ghost()
        .small()
        .icon(IconName::Ellipsis)
        .disabled(disabled)
        .accessibility_label(tr!(label))
}
pub(super) fn input_field(
    id: impl Into<ElementId>,
    state: &Entity<InputState>,
    label: &'static str,
    disabled: bool,
) -> Field {
    Field::new().label(tr!(label)).child(
        Input::new(state)
            .id(id)
            .small()
            .disabled(disabled)
            .aria_label(tr!(label)),
    )
}
pub(super) fn form_grid(cols: usize, fields: impl IntoIterator<Item = Field>) -> Form {
    fields
        .into_iter()
        .fold(Form::new().columns(cols), |form, field| form.child(field))
}
pub(super) fn search_bar_input(id: &'static str, state: &Entity<InputState>) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .child(Input::new(state).id(id).small())
}
pub(super) fn check_box<E: 'static>(
    id: impl Into<ElementId>,
    label: &'static str,
    checked: bool,
    on_change: impl Fn(&mut E, bool, &mut Window, &mut Context<E>) + 'static,
    cx: &mut Context<E>,
) -> Checkbox {
    Checkbox::new(id)
        .label(tr!(label))
        .checked(checked)
        .on_change(
            cx.listener(move |this, value: &bool, window, cx| on_change(this, *value, window, cx)),
        )
}

pub(super) fn observe_wslc_lifecycle<E: 'static>(
    stores: &AppStores,
    window: &mut Window,
    on_sync: fn(&mut E, &mut Window, &mut Context<E>),
    on_close: fn(&mut E, &mut Context<E>),
    cx: &mut Context<E>,
) -> Vec<Subscription> {
    let window_id = window.window_handle().window_id();
    let weak = cx.entity().downgrade();
    vec![
        cx.observe_window_activation(window, on_sync),
        cx.observe_window_visibility(window, move |t, _, w, cx| on_sync(t, w, cx)),
        cx.observe_in(stores.navigation(), window, move |t, _, w, cx| {
            on_sync(t, w, cx)
        }),
        cx.observe_in(stores.wslc(), window, move |t, _, w, cx| on_sync(t, w, cx)),
        cx.on_window_closed(move |cx, closed| {
            if closed == window_id {
                let _ = weak.update(cx, on_close);
            }
        }),
    ]
}

pub(super) fn open_centered_dialog<V: Render + 'static>(
    view: Entity<V>,
    (title, width): (fn(&V) -> String, Pixels),
    picking: fn(&V) -> bool,
    on_ok: fn(&mut V, &mut Window, &mut Context<V>),
    window: &mut Window,
    cx: &mut App,
) {
    window.open_dialog(cx, move |dialog, _, cx| {
        let (submit, cancel) = (view.downgrade(), view.downgrade());
        dialog
            .title(title(view.read(cx)))
            .w(width)
            .centered()
            .close_button(!picking(view.read(cx)))
            .child(view.clone())
            .on_ok(move |_, window, cx| {
                let _ = submit.update(cx, |this, cx| on_ok(this, window, cx));
                false
            })
            .on_cancel(move |_, _, cx| cancel.upgrade().is_none_or(|v| !picking(v.read(cx))))
    });
}

#[derive(Default)]
struct ResourceRefresh {
    in_flight: Option<(RefreshEpoch, Option<WslcResourceKind>)>,
    pending: Option<Option<WslcResourceKind>>,
    container_events: BTreeMap<String, WslcEvent>,
    loaded: BTreeSet<WslcResourceKind>,
}

#[derive(Default)]
pub struct WslcStore {
    refresh: RefreshState<WslcSnapshot>,
    tray_refresh_requested: bool,
    resources: BTreeMap<String, Vec<WslcResource>>,
    resource_refresh: BTreeMap<String, ResourceRefresh>,
    resource_errors: BTreeMap<String, DomainError>,
    registries: RefreshState<Vec<RegistryCredential>>,
    issued_resources: u64,
    action_count: usize,
    action_error: Option<DomainError>,
}
impl EventEmitter<StoreEvent> for WslcStore {}

impl WslcStore {
    pub fn is_acting(&self) -> bool {
        self.action_count > 0
    }
    pub fn action_error(&self) -> Option<&DomainError> {
        self.action_error.as_ref()
    }
    pub fn registries(&self) -> &[RegistryCredential] {
        self.registries.snapshot()
    }
    pub fn registry_error(&self) -> Option<&DomainError> {
        self.registries.error()
    }
    pub fn snapshot(&self) -> &WslcSnapshot {
        self.refresh.snapshot()
    }
    pub fn is_refreshing(&self) -> bool {
        self.refresh.is_in_flight()
    }
    pub fn error(&self) -> Option<&DomainError> {
        self.refresh.error().or(self.snapshot().diagnostic.as_ref())
    }
    pub fn resources(&self, session: &str) -> Option<&[WslcResource]> {
        self.resources.get(session).map(Vec::as_slice)
    }
    pub fn has_cached_resources(&self, session: &str, kind: WslcResourceKind) -> bool {
        self.resource_refresh
            .get(session)
            .is_some_and(|r| r.loaded.contains(&kind))
    }
    pub fn is_refreshing_resources(&self, session: &str) -> bool {
        self.resource_refresh
            .get(session)
            .is_some_and(|r| r.in_flight.is_some())
    }
    pub fn resource_error(&self, session: &str) -> Option<&DomainError> {
        self.resource_errors.get(session)
    }
    pub(crate) fn begin_action(&mut self, cx: &mut Context<Self>) {
        self.action_count += 1;
        self.action_error = None;
        cx.notify();
    }
    pub(crate) fn finish_action(&mut self, result: DomainResult<()>, cx: &mut Context<Self>) {
        self.action_count = self.action_count.saturating_sub(1);
        if let Err(error) = result {
            self.action_error = Some(error);
        }
        cx.notify();
    }
    pub fn request_registries(&mut self, cx: &mut Context<Self>) {
        if let Some(epoch) = self.registries.request() {
            cx.emit(StoreEvent::RefreshWslcRegistries {
                epoch,
                settings_file: self.snapshot().settings_file.clone(),
            });
        }
    }
    pub(crate) fn refresh_registry_source(&mut self, cx: &mut Context<Self>) {
        self.registries.invalidate();
        self.request_registries(cx);
        cx.notify();
    }
    pub(crate) fn apply_registries(
        &mut self,
        epoch: RefreshEpoch,
        result: DomainResult<Vec<RegistryCredential>>,
        cx: &mut Context<Self>,
    ) {
        if self.registries.apply(epoch, result) {
            cx.notify();
        }
        if self.registries.complete(epoch) {
            self.request_registries(cx);
        }
    }
    fn ready_sessions(&self) -> impl Iterator<Item = &WslcSession> {
        self.snapshot()
            .sessions
            .iter()
            .filter(|s| is_session_ready(s))
    }
    pub(crate) fn pull_request(&self, selected: Option<&str>) -> Option<ResourceRequested> {
        matches!(
            self.snapshot().environment,
            WslcEnvironment::Ready | WslcEnvironment::Standby
        )
        .then(|| {
            let session = self
                .ready_sessions()
                .find(|s| selected == Some(s.id.as_str()))
                .or_else(|| self.ready_sessions().next())
                .cloned();
            ResourceRequested {
                session,
                action: ResourceDialogAction::Pull,
            }
        })
    }
    pub(crate) fn invalidate_resources(
        &mut self,
        session: &str,
        kind: WslcResourceKind,
        cx: &mut Context<Self>,
    ) {
        if self
            .resource_refresh
            .get_mut(session)
            .is_some_and(|r| r.loaded.remove(&kind))
        {
            cx.notify();
        }
    }
    pub(crate) fn cancel_pending_resources(&mut self, session: &str) {
        if let Some(refresh) = self.resource_refresh.get_mut(session) {
            refresh.pending = None;
        }
    }
    pub fn request_resources(
        &mut self,
        session: &str,
        kind: Option<WslcResourceKind>,
        cx: &mut Context<Self>,
    ) -> Option<RefreshEpoch> {
        if self.error().is_some() {
            return None;
        }
        let session = self
            .ready_sessions()
            .find(|e| e.id.eq_ignore_ascii_case(session))?
            .id
            .clone();
        let refresh = self.resource_refresh.entry(session.clone()).or_default();
        if refresh.in_flight.is_some() {
            refresh.pending = Some(match refresh.pending {
                Some(prev) if prev != kind => None,
                Some(prev) => prev,
                None => kind,
            });
            return None;
        }
        self.issued_resources = self
            .issued_resources
            .checked_add(1)
            .expect("WSLC resource epochs exhausted");
        let epoch = RefreshEpoch::new(self.issued_resources);
        refresh.in_flight = Some((epoch, kind));
        refresh.container_events.clear();
        cx.notify();
        cx.emit(StoreEvent::RefreshWslcResources {
            session,
            epoch,
            kind,
        });
        Some(epoch)
    }
    pub fn apply_resources(
        &mut self,
        session: &str,
        epoch: RefreshEpoch,
        kind: Option<WslcResourceKind>,
        result: DomainResult<Vec<WslcResource>>,
        cx: &mut Context<Self>,
    ) {
        let Some(refresh) = self.resource_refresh.get_mut(session) else {
            return;
        };
        if refresh.in_flight != Some((epoch, kind)) {
            return;
        }
        refresh.in_flight = None;
        let pending = refresh.pending.take();
        let events = std::mem::take(&mut refresh.container_events);
        match result {
            Ok(mut resources) => {
                self.resource_errors.remove(session);
                if kind.is_none() || kind == Some(WslcResourceKind::Container) {
                    for event in events.values() {
                        apply_container_event(&mut resources, session, event);
                    }
                }
                if let Some(kind) = kind {
                    let mut prev = self.resources.remove(session).unwrap_or_default();
                    prev.retain(|r| r.kind != kind);
                    prev.append(&mut resources);
                    resources = prev;
                }
                let loaded = &mut self.resource_refresh.get_mut(session).unwrap().loaded;
                if let Some(kind) = kind {
                    loaded.insert(kind);
                } else {
                    loaded.extend(SESSION_RESOURCE_KINDS);
                }
                self.replace_resources(session.to_owned(), resources, cx);
            }
            Err(error) => {
                self.resource_errors.insert(session.to_owned(), error);
            }
        }
        cx.notify();
        if let Some(kind) = pending {
            self.request_resources(session, kind, cx);
        }
    }
    pub fn set_resources(
        &mut self,
        session: String,
        resources: Vec<WslcResource>,
        cx: &mut Context<Self>,
    ) {
        self.resource_refresh
            .entry(session.clone())
            .or_default()
            .loaded
            .extend(SESSION_RESOURCE_KINDS);
        self.replace_resources(session, resources, cx);
    }
    fn replace_resources(
        &mut self,
        session: String,
        resources: Vec<WslcResource>,
        cx: &mut Context<Self>,
    ) {
        if self.resources.get(&session) != Some(&resources) {
            self.resources.insert(session, resources);
            cx.notify();
            cx.emit(StoreEvent::WslcResourcesUpdated);
        }
    }
    pub(crate) fn apply_event(&mut self, session: &str, event: &WslcEvent, cx: &mut Context<Self>) {
        if event.kind() != WslcResourceKind::Container
            || !matches!(
                event.action(),
                "create" | "start" | "die" | "stop" | "destroy"
            )
            || !self.ready_sessions().any(|e| e.id == session)
        {
            return;
        }
        if let Some(refresh) = self.resource_refresh.get_mut(session)
            && refresh
                .in_flight
                .is_some_and(|(_, k)| k.is_none() || k == Some(WslcResourceKind::Container))
        {
            refresh
                .container_events
                .insert(event.id().to_owned(), event.clone());
        }
        let resources = self.resources.entry(session.to_owned()).or_default();
        if apply_container_event(resources, session, event) {
            cx.emit(StoreEvent::WslcResourcesUpdated);
        }
    }
    pub fn request_refresh(&mut self, cx: &mut Context<Self>) {
        if let Some(epoch) = self.refresh.request() {
            cx.emit(StoreEvent::RefreshWslc(epoch));
        }
    }
    pub(crate) fn request_tray_refresh(&mut self, cx: &mut Context<Self>) {
        if !self.tray_refresh_requested {
            self.tray_refresh_requested = true;
            if let Some(epoch) = self.refresh.request_fresh() {
                cx.emit(StoreEvent::RefreshWslc(epoch));
            }
        }
    }
    pub(crate) fn finish_tray_refresh(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.refresh.is_in_flight() || !self.tray_refresh_requested {
            return;
        }
        self.tray_refresh_requested = false;
        if !enabled || self.error().is_some() {
            return;
        }
        let sessions: Vec<_> = self.ready_sessions().map(|s| s.id.clone()).collect();
        for session in sessions {
            self.request_resources(&session, Some(WslcResourceKind::Container), cx);
        }
    }
    pub fn apply_snapshot(
        &mut self,
        epoch: RefreshEpoch,
        result: DomainResult<WslcSnapshot>,
        cx: &mut Context<Self>,
    ) {
        let previous = self.snapshot().sessions.clone();
        if self.refresh.apply(epoch, result) {
            let sessions = self.snapshot().sessions.clone();
            let healthy = self.error().is_none();
            let accessible = |name: &String| {
                healthy
                    && sessions.iter().any(|s| {
                        &s.id == name
                            && is_session_ready(s)
                            && previous.iter().any(|old| same_session_identity(old, s))
                    })
            };
            self.resources.retain(|n, _| accessible(n));
            self.resource_refresh.retain(|n, _| accessible(n));
            self.resource_errors.retain(|n, _| accessible(n));
            cx.notify();
            cx.emit(StoreEvent::WslcSnapshotChanged);
        }
    }
    pub(crate) fn apply_configuration_snapshot(
        &mut self,
        result: DomainResult<WslcSnapshot>,
        cx: &mut Context<Self>,
    ) {
        let epoch = self.refresh.supersede();
        self.apply_snapshot(epoch, result, cx);
        let _ = self.refresh.complete(epoch);
    }
    pub(crate) fn complete_refresh(&mut self, epoch: RefreshEpoch) -> bool {
        self.refresh.complete(epoch)
    }
}

fn apply_container_event(
    resources: &mut Vec<WslcResource>,
    session: &str,
    event: &WslcEvent,
) -> bool {
    let ix = resources
        .iter()
        .position(|r| r.kind == WslcResourceKind::Container && r.id == event.id());
    if event.action() == "destroy" {
        return ix.is_some_and(|ix| {
            resources.remove(ix);
            true
        });
    }
    let state = match event.action() {
        "start" => "running",
        "die" => "exited",
        "stop" => "stopped",
        "create" => "created",
        _ => return false,
    };
    let ix = match ix {
        Some(ix) => ix,
        None if matches!(event.action(), "start" | "create") => {
            let name = event
                .attributes()
                .get("name")
                .map_or(event.id(), String::as_str);
            resources.push(WslcResource::new(
                session,
                WslcResourceKind::Container,
                event.id(),
                name,
            ));
            resources.len() - 1
        }
        None => return false,
    };
    let resource = &mut resources[ix];
    if prop_str(resource, "State") == Some(state) {
        return false;
    }
    let mut properties = resource.properties().clone();
    properties.insert("State".to_owned(), state.into());
    *resource = resource.clone().with_properties(properties);
    true
}
