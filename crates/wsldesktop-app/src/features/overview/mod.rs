use crate::{
    coordinator::{AppCoordinator, AppStores, CoordinatorEvent},
    navigation::Route,
    services::AppServices,
};
use gpui_kit::{Context, Entity, FocusHandle, Subscription, Task, Window, WindowVisibility};
mod view;

#[derive(Clone)]
pub(crate) enum OverviewAction {
    Install(crate::features::wsl::InstallRequested),
    Pull,
    Shutdown,
    Navigate(crate::navigation::NavigationSnapshot),
    OpenTask(wsldesktop_core::task::TaskId),
}
use std::{collections::BTreeSet, path::PathBuf, time::Duration};
use wsldesktop_core::{
    configuration::{ConfigDocument, HostConfigKind, HostConfigRequest, WslcSetting},
    error::{DomainError, DomainResult},
    ports::HostTelemetrySnapshot,
    resource_lock::WslcResourceKind,
    telemetry::{HostCpuSample, StorageEngine, StoragePath, TelemetryRequest},
};

type ResourceIdentity = (String, Option<u64>, Option<u32>, WslcResourceKind);

pub struct OverviewView {
    crash_export_focus: FocusHandle,
    coordinator: Entity<AppCoordinator>,
    stores: AppStores,
    snapshot: Option<HostTelemetrySnapshot>,
    baseline: Option<HostCpuSample>,
    error: Option<DomainError>,
    active: bool,
    tick: Option<Task<()>>,
    sample: Option<Task<()>>,
    attempted: BTreeSet<ResourceIdentity>,
    subscriptions: Vec<Subscription>,
    dismissed: BTreeSet<String>,
    status: wsldesktop_core::telemetry::OverviewStatus,
    scroll: gpui_kit::ScrollHandle,
}
impl gpui_kit::EventEmitter<OverviewAction> for OverviewView {}

impl OverviewView {
    pub fn new(
        coordinator: Entity<AppCoordinator>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let stores = coordinator.read(cx).stores().clone();
        let mut this = Self {
            crash_export_focus: cx.focus_handle().tab_stop(true),
            coordinator: coordinator.clone(),
            stores,
            snapshot: None,
            baseline: None,
            error: None,
            active: false,
            tick: None,
            sample: None,
            attempted: BTreeSet::new(),
            subscriptions: Vec::new(),
            dismissed: BTreeSet::new(),
            status: Default::default(),
            scroll: gpui_kit::ScrollHandle::default(),
        };
        this.subscriptions = vec![
            cx.observe_window_activation(window, |this, window, cx| this.synchronize(window, cx)),
            cx.observe_window_visibility(window, |this, _, window, cx| {
                this.synchronize(window, cx)
            }),
            cx.observe_in(this.stores.navigation(), window, |this, _, window, cx| {
                this.synchronize(window, cx)
            }),
            cx.observe_in(this.stores.wslc(), window, |this, _, window, cx| {
                this.synchronize(window, cx);
                cx.notify();
            }),
            cx.observe(this.stores.wsl(), |_, _, cx| cx.notify()),
            cx.observe(this.stores.tasks(), |_, _, cx| cx.notify()),
            cx.observe_in(this.stores.settings(), window, |this, _, window, cx| {
                this.synchronize(window, cx);
                cx.notify();
            }),
            cx.subscribe_in(&coordinator, window, |this, _, event, _, cx| {
                let change = match event {
                    CoordinatorEvent::WslcContainersChanged(session) => {
                        Some((session, WslcResourceKind::Container))
                    }
                    CoordinatorEvent::WslcOperationFinished(session) => {
                        Some((session, WslcResourceKind::Image))
                    }
                    CoordinatorEvent::WslcResourcesChanged(session, kind) => Some((session, *kind)),
                    _ => None,
                };
                if let Some((session, kind)) = change {
                    this.attempted
                        .retain(|identity| identity.0 != *session || identity.3 != kind);
                    if this.active {
                        this.sync_resources(cx);
                    }
                }
            }),
        ];
        let id = window.window_handle().window_id();
        let weak = cx.entity().downgrade();
        this.subscriptions
            .push(cx.on_window_closed(move |cx, closed| {
                if closed == id {
                    let _ = weak.update(cx, |this, _| {
                        this.stop();
                    });
                }
            }));
        this.synchronize(window, cx);
        this
    }
    fn stop(&mut self) {
        self.active = false;
        self.tick = None;
        self.sample = None;
        self.baseline = None;
        if let Some(snapshot) = &mut self.snapshot {
            snapshot.host_cpu_percent = None;
            snapshot.wsl_cpu_percent = None;
            snapshot.wslc_cpu_percent = None;
        }
    }
    fn synchronize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active = window.is_window_active()
            && window.visibility() == WindowVisibility::Visible
            && self.stores.navigation().read(cx).route() == Route::Overview;
        if !active {
            self.stop();
            return;
        }
        if !self.active {
            self.active = true;
            self.baseline = None;
            self.start_sample(window, cx);
            if !self.stores.settings().read(cx).preferences().hide_wslc_nav {
                self.stores
                    .wslc()
                    .update(cx, |store, cx| store.request_refresh(cx));
            }
            self.tick = Some(cx.spawn_in(window, async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(3)).await;
                    if this
                        .update_in(cx, |this, window, cx| {
                            if this.active {
                                this.start_sample(window, cx);
                                if !this.stores.settings().read(cx).preferences().hide_wslc_nav {
                                    this.stores
                                        .wslc()
                                        .update(cx, |store, cx| store.request_refresh(cx));
                                }
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }
        self.sync_resources(cx);
    }
    fn sync_resources(&mut self, cx: &mut Context<Self>) {
        if !self.active || self.stores.settings().read(cx).preferences().hide_wslc_nav {
            return;
        }
        let store = self.stores.wslc().read(cx);
        if store.error().is_some() {
            self.attempted.clear();
            return;
        }
        self.attempted.retain(|identity| {
            store.snapshot().sessions.iter().any(|session| {
                session.is_active
                    && session.is_accessible
                    && session.id == identity.0
                    && session.runtime_id == identity.1
                    && session.creator_pid == identity.2
            })
        });
        let mut requests = Vec::new();
        for session in store
            .snapshot()
            .sessions
            .iter()
            .filter(|session| session.is_active && session.is_accessible)
        {
            for kind in [WslcResourceKind::Container, WslcResourceKind::Image] {
                let identity = (
                    session.id.clone(),
                    session.runtime_id,
                    session.creator_pid,
                    kind,
                );
                if !store.has_cached_resources(&session.id, kind) && self.attempted.insert(identity)
                {
                    requests.push((session.id.clone(), kind));
                }
            }
        }
        for (session, kind) in requests {
            self.stores.wslc().update(cx, |store, cx| {
                store.request_resources(&session, Some(kind), cx);
            });
        }
    }
    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.active {
            return;
        }
        self.start_sample(window, cx);
        self.stores
            .wsl()
            .update(cx, |store, cx| store.request_refresh(cx));
        if !self.stores.settings().read(cx).preferences().hide_wslc_nav {
            let sessions: Vec<_> = self
                .stores
                .wslc()
                .read(cx)
                .snapshot()
                .sessions
                .iter()
                .filter(|session| session.is_active && session.is_accessible)
                .map(|session| session.id.clone())
                .collect();
            self.attempted.clear();
            self.stores.wslc().update(cx, |store, cx| {
                for session in sessions {
                    for kind in [WslcResourceKind::Container, WslcResourceKind::Image] {
                        store.invalidate_resources(&session, kind, cx);
                    }
                }
                store.request_refresh(cx);
            });
            self.sync_resources(cx);
        }
    }
    fn start_sample(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sample.is_some() {
            return;
        }
        let services = cx.global::<AppServices>();
        let telemetry = services.telemetry().clone();
        let host = services.host().clone();
        let config = HostConfigRequest::new(
            HostConfigKind::WslcSettings,
            services.data_dir().path().join("config-backups"),
        );
        let logs_directory = services.data_dir().path().join("logs");
        let settings = self.stores.settings().read(cx).preferences();
        let hidden = settings.hide_wslc_nav;
        let roots: Vec<_> = settings
            .default_install_location
            .clone()
            .into_iter()
            .collect();
        let storage: Vec<_> = self
            .stores
            .wsl()
            .read(cx)
            .snapshot()
            .distros
            .iter()
            .filter_map(|distro| distro.disk_path.clone())
            .map(|path| StoragePath::new(StorageEngine::Wsl, path))
            .collect();
        let sessions = self
            .stores
            .wslc()
            .read(cx)
            .snapshot()
            .sessions
            .iter()
            .filter(|session| session.is_active && session.is_accessible)
            .map(|session| session.id.clone())
            .collect::<Vec<_>>();
        let settings_file = self.stores.wslc().read(cx).snapshot().settings_file.clone();
        let request = TelemetryRequest::default()
            .with_disk_roots(roots)
            .with_storage_paths(storage)
            .with_active_wslc_sessions(if hidden { Vec::new() } else { sessions });
        self.sample = Some(crate::io::run_in_domain(
            window,
            cx,
            move || {
                let mut request = request;
                if !hidden {
                    let default = settings_file
                        .as_ref()
                        .and_then(|path| path.parent())
                        .and_then(|path| path.parent())
                        .map(PathBuf::from);
                    let configured = host.load_host_config(&config).ok().and_then(|snapshot| {
                        match snapshot.document() {
                            ConfigDocument::WslcSettings(document) => document
                                .value(WslcSetting::StoragePath)
                                .ok()
                                .flatten()
                                .filter(|path| path != "default")
                                .map(PathBuf::from),
                            _ => None,
                        }
                    });
                    if let Some(root) = configured.or(default) {
                        let mut roots = request.disk_roots().to_vec();
                        roots.push(root.clone());
                        let mut storage = request.storage_paths().to_vec();
                        storage.push(StoragePath::wslc_sessions(
                            root.join("wslc").join("sessions"),
                        ));
                        request = request.with_disk_roots(roots).with_storage_paths(storage);
                    }
                }
                let snapshot = telemetry.sample_for(&request)?;
                let status = host.overview_status(&logs_directory).unwrap_or_default();
                Ok((snapshot, status))
            },
            |this, result, _, cx| {
                this.sample = None;
                match result {
                    Ok((snapshot, status)) => {
                        this.status = status;
                        this.apply_sample(Ok(snapshot));
                    }
                    Err(error) => this.apply_sample(Err(error)),
                }
                cx.notify();
            },
        ));
    }
    fn apply_sample(&mut self, result: DomainResult<HostTelemetrySnapshot>) {
        match result {
            Ok(mut snapshot) => {
                if let Some(sample) = &snapshot.cpu_sample {
                    let cpu = sample.percentages_since(self.baseline.as_ref());
                    snapshot.host_cpu_percent = cpu.host_percent();
                    snapshot.wsl_cpu_percent = cpu.wsl_percent();
                    snapshot.wslc_cpu_percent = cpu.wslc_percent();
                } else if self.baseline.is_none() {
                    snapshot.host_cpu_percent = None;
                    snapshot.wsl_cpu_percent = None;
                    snapshot.wslc_cpu_percent = None;
                }
                self.baseline = snapshot.cpu_sample.clone();
                self.snapshot = Some(snapshot);
                self.error = None;
            }
            Err(error) => {
                self.error = Some(error);
                self.baseline = None;
            }
        }
    }
}
