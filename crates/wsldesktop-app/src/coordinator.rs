use crate::{
    events::StoreEvent,
    features::{
        settings::AppSettingsStore,
        tasks::{TaskCenterStore, worker::TaskJob},
        wsl::WslStore,
        wslc::WslcStore,
    },
    navigation::{NavigationStore, Route},
    refresh::RefreshEpoch,
    services::{AppServices, EffectiveLocale, TrayAction, TraySnapshot},
};
use async_channel::{Receiver, Sender};
use gpui_kit::{App, AppContext, Context, Entity, EventEmitter, Global, Subscription, Task};
use std::{
    collections::BTreeMap,
    sync::mpsc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use wsldesktop_core::{
    error::{DomainResult, ErrorKind},
    log_ring::TaskLogRing,
    persistence::JsonStore,
    ports::{CancellationToken, WslSnapshot, WslcSnapshot},
    settings::{AppSettings, LocalePreference},
    task::{TaskHistory, TaskId, TaskProgress, TaskState},
    task_engine::{TaskEngine, TaskRequest},
};

#[derive(Clone)]
pub struct AppStores {
    settings: Entity<AppSettingsStore>,
    navigation: Entity<NavigationStore>,
    wsl: Entity<WslStore>,
    wslc: Entity<WslcStore>,
    tasks: Entity<TaskCenterStore>,
}
impl AppStores {
    pub fn settings(&self) -> &Entity<AppSettingsStore> {
        &self.settings
    }
    pub fn navigation(&self) -> &Entity<NavigationStore> {
        &self.navigation
    }
    pub fn wsl(&self) -> &Entity<WslStore> {
        &self.wsl
    }
    pub fn wslc(&self) -> &Entity<WslcStore> {
        &self.wslc
    }
    pub fn tasks(&self) -> &Entity<TaskCenterStore> {
        &self.tasks
    }
}

pub struct AppRuntime {
    coordinator: Entity<AppCoordinator>,
}
impl Global for AppRuntime {}
impl AppRuntime {
    pub fn coordinator(&self) -> &Entity<AppCoordinator> {
        &self.coordinator
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CoordinatorEvent {
    OperationFailed {
        error: wsldesktop_core::error::DomainError,
        task: Option<TaskId>,
    },
    ShowErrorDetails {
        error: wsldesktop_core::error::DomainError,
        task: Option<TaskId>,
    },
    EnvironmentError(wsldesktop_core::error::DomainError),
    ShowCommandLog(wsldesktop_core::diagnostic::CommandId),
    ShowTask(TaskId),
    OpenStorageSettings,
    OpenWslDisks,
    OpenWslcSettings,
    HideWslc,
    UpdateWsl,
    EnableWsl,
    WorkloadAutoStartFinished(TaskId),
    ShowMainWindow,
    RequestQuit,
    RestartForUpdate,
    ShowUpdateDialog(Box<wsldesktop_core::ports::ReleaseInfo>),
    QuitBlocked,
    TrayActionRequested(TrayAction),
    WslcOperationFinished(String),
    WslcContainersChanged(String),
    WslcResourcesChanged(String, wsldesktop_core::resource_lock::WslcResourceKind),
    OpenIntegratedTerminal(wsldesktop_core::ports::TerminalTarget),
}

pub(crate) enum WorkerMessage {
    UpdateChecked {
        revision: u64,
        request: wsldesktop_core::ports::UpdateRequest,
        manual: bool,
        result: DomainResult<Option<wsldesktop_core::ports::ReleaseInfo>>,
    },
    UpdateDownloadProgress {
        revision: u64,
        transferred_bytes: u64,
        total_bytes: Option<u64>,
    },
    UpdateDownloadFinished {
        revision: u64,
        version: String,
        result: DomainResult<wsldesktop_core::ports::UpdateDownloadOutcome>,
    },
    DataDirectoryOpened(DomainResult<()>),
    WorkloadAutoStart(
        crate::features::tasks::worker::TaskReporter,
        AppSettings,
        Option<DomainResult<String>>,
        Sender<DomainResult<()>>,
    ),
    WorkloadKeepalive(
        String,
        Box<dyn Send>,
        CancellationToken,
        Sender<DomainResult<()>>,
    ),
    AppAutostart(DomainResult<wsldesktop_core::telemetry::AppAutostartRegistration>),
    LogLevel(DomainResult<wsldesktop_core::diagnostic::LogLevel>),
    InstallLocationResult(
        TaskId,
        std::path::PathBuf,
        DomainResult<()>,
        Sender<DomainResult<()>>,
    ),
    ConfigurationSaved(
        TaskId,
        crate::features::settings::configuration::ConfigSaved,
        Sender<DomainResult<wsldesktop_core::configuration::ConfigSnapshot>>,
    ),
    ConfigurationResult(
        TaskId,
        DomainResult<wsldesktop_core::configuration::ConfigSnapshot>,
        Sender<DomainResult<wsldesktop_core::configuration::ConfigSnapshot>>,
    ),
    MigrationArchived(wsldesktop_core::migration::MigrationId),
    MigrationJournal(DomainResult<wsldesktop_core::persistence::MigrationJournal>),
    WslSnapshot(RefreshEpoch, DomainResult<WslSnapshot>),
    WslcSnapshot(RefreshEpoch, DomainResult<WslcSnapshot>),
    WslcRegistries(
        RefreshEpoch,
        DomainResult<Vec<wsldesktop_core::wslc::credentials::RegistryCredential>>,
    ),
    WslcResources {
        session: String,
        epoch: RefreshEpoch,
        kind: Option<wsldesktop_core::resource_lock::WslcResourceKind>,
        result: DomainResult<Vec<wsldesktop_core::ports::WslcResource>>,
    },
    WslcContainersChanged(String),
    TaskProgress(TaskId, TaskProgress),
    TaskOutcome(TaskId, wsldesktop_core::task::TaskOutcome),
    WslInstantFinished(
        Option<String>,
        DomainResult<Option<Box<dyn Send>>>,
        wsldesktop_core::resource_lock::ResourceLockGuard,
    ),
    WslcInstantFinished(
        Option<String>,
        DomainResult<()>,
        wsldesktop_core::resource_lock::ResourceLockGuard,
    ),
    WslcResourceFinished(
        Option<String>,
        wsldesktop_core::resource_lock::WslcResourceKind,
        DomainResult<()>,
        wsldesktop_core::resource_lock::ResourceLockGuard,
    ),
    OpenIntegratedTerminal(wsldesktop_core::ports::TerminalTarget),
    TaskLog(TaskId, TaskLogRing),
    EnterNonInterruptible(TaskId, mpsc::SyncSender<DomainResult<()>>),
    InstallMigration(
        TaskId,
        wsldesktop_core::migration::MigrationTransaction,
        mpsc::SyncSender<DomainResult<()>>,
    ),
    TaskFinished(TaskId, DomainResult<()>),
    LocksChanged,
    Persisted(PersistRequest, DomainResult<()>),
}

pub(crate) enum PersistRequest {
    Tasks(TaskHistory),
    Settings(AppSettings),
    Flush(AppSettings, TaskHistory, Sender<DomainResult<()>>),
}

pub struct AppCoordinator {
    pub(crate) update_checks: crate::features::settings::update::UpdateChecks,
    pub(crate) workload_autostart: crate::features::tasks::autostart::WorkloadAutoStart,
    stores: AppStores,
    sender: Sender<WorkerMessage>,
    jobs: BTreeMap<TaskId, TaskJob>,
    config_replies: BTreeMap<TaskId, ConfigReply>,
    install_location_replies: BTreeMap<TaskId, (DomainResult<()>, Sender<DomainResult<()>>)>,
    persist_sender: mpsc::SyncSender<PersistRequest>,
    pending_history: Option<TaskHistory>,
    last_history: Option<TaskHistory>,
    pending_settings: Option<AppSettings>,
    pending_flush: Option<PersistRequest>,
    pending_wsl: Option<(RefreshEpoch, DomainResult<WslSnapshot>)>,
    pending_wslc: Option<(RefreshEpoch, DomainResult<WslcSnapshot>)>,
    pending_progress: BTreeMap<TaskId, TaskProgress>,
    pending_logs: BTreeMap<TaskId, TaskLogRing>,
    event_frame: Option<Task<()>>,
    log_frame: Option<Task<()>>,
    subscriptions: Vec<Subscription>,
    message_task: Option<Task<()>>,
    tray_task: Option<Task<()>>,
    bridge_stop: CancellationToken,
    system_locale: EffectiveLocale,
}
type ConfigReply = (
    DomainResult<wsldesktop_core::configuration::ConfigSnapshot>,
    Sender<DomainResult<wsldesktop_core::configuration::ConfigSnapshot>>,
);
impl EventEmitter<CoordinatorEvent> for AppCoordinator {}

impl Drop for AppCoordinator {
    fn drop(&mut self) {
        self.bridge_stop.cancel();
    }
}

impl AppCoordinator {
    pub const EVENT_FRAME: Duration = Duration::from_millis(150);
    pub const LOG_FRAME: Duration = Duration::from_millis(100);

    pub fn install(
        services: AppServices,
        preferences: AppSettings,
        history: TaskHistory,
        cx: &mut App,
    ) -> Entity<Self> {
        wsldesktop_ui::i18n::init();
        let system_locale = EffectiveLocale::resolve(
            LocalePreference::FollowSystem,
            wsldesktop_adapters::locale::user_preferred_ui_languages(),
        );
        let initial_locale = match preferences.locale_preference {
            LocalePreference::FollowSystem => system_locale,
            LocalePreference::ZhCn => EffectiveLocale::ZhCn,
            LocalePreference::En => EffectiveLocale::En,
        };
        cx.set_global(services);
        let locks = cx.global::<AppServices>().locks().clone();
        let persistence = cx.global::<AppServices>().persistence().clone();
        let log_level = cx.global::<AppServices>().host().log_level();
        cx.global::<AppServices>()
            .command_log()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .set_include_background_probes(false);
        let initial_font = preferences.ui_font_family.clone();
        wsldesktop_ui::theme::apply_font_family(cx, initial_font.as_deref());
        let stores = AppStores {
            settings: cx.new(|_| AppSettingsStore::new(preferences).with_log_level(log_level)),
            navigation: cx.new(|_| NavigationStore::default()),
            wsl: cx.new(|_| WslStore::default()),
            wslc: cx.new(|_| WslcStore::default()),
            tasks: cx.new(|_| {
                TaskCenterStore::new(TaskEngine::restore(locks.clone(), history, timestamp()))
            }),
        };
        let (sender, receiver) = async_channel::bounded(64);
        let (persist_sender, persist_receiver) = mpsc::sync_channel(2);
        let bridge_stop = CancellationToken::default();
        start_lock_bridge(locks.subscribe(), sender.clone(), bridge_stop.clone());
        start_persistence_bridge(persistence, persist_receiver, sender.clone());
        let coordinator = cx.new(|cx| {
            let mut coordinator = Self {
                update_checks: Default::default(),
                workload_autostart: Default::default(),
                stores,
                sender,
                jobs: BTreeMap::new(),
                config_replies: BTreeMap::new(),
                install_location_replies: BTreeMap::new(),
                persist_sender,
                pending_history: None,
                last_history: None,
                pending_settings: None,
                pending_flush: None,
                pending_wsl: None,
                pending_wslc: None,
                pending_progress: BTreeMap::new(),
                pending_logs: BTreeMap::new(),
                event_frame: None,
                log_frame: None,
                subscriptions: Vec::new(),
                message_task: None,
                tray_task: None,
                bridge_stop,
                system_locale,
            };
            coordinator.subscribe(cx);
            coordinator.apply_locale(initial_locale, cx);
            coordinator.receive_messages(receiver, cx);
            coordinator.schedule_update_check(cx);
            let migration_store = cx.global::<AppServices>().persistence().clone();
            if crate::io::send_named_io("migration-journal", &coordinator.sender, move || {
                WorkerMessage::MigrationJournal(migration_store.load_migrations())
            })
            .is_err()
            {
                coordinator.stores.wsl.update(cx, |store, cx| {
                    store.apply_migration_journal(
                        Err(wsldesktop_core::error::DomainError::new(
                            ErrorKind::CommandFailed,
                        )),
                        cx,
                    );
                });
            }
            let tray = cx.global::<AppServices>().tray_actions();
            coordinator.tray_task = Some(cx.spawn(async move |this, cx| {
                while let Ok(action) = tray.recv().await {
                    if this
                        .update(cx, |coordinator, cx| match action {
                            TrayAction::ShowMainWindow => cx.emit(CoordinatorEvent::ShowMainWindow),
                            TrayAction::RequestQuit => {
                                let blocked = coordinator.stores.tasks.read(cx).is_quit_blocked();
                                cx.emit(if blocked {
                                    CoordinatorEvent::QuitBlocked
                                } else {
                                    CoordinatorEvent::RequestQuit
                                });
                            }
                            action => cx.emit(CoordinatorEvent::TrayActionRequested(action)),
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }));
            coordinator.persist_history(cx);
            coordinator
        });
        cx.set_global(AppRuntime {
            coordinator: coordinator.clone(),
        });
        coordinator
    }

    pub fn stores(&self) -> &AppStores {
        &self.stores
    }
    pub fn apply_app_autostart_registration(
        &mut self,
        registration: DomainResult<wsldesktop_core::telemetry::AppAutostartRegistration>,
        cx: &mut Context<Self>,
    ) {
        self.stores
            .settings
            .update(cx, |store, cx| store.apply_autostart(registration, cx));
    }
    pub(crate) fn worker_sender(&self) -> Sender<WorkerMessage> {
        self.sender.clone()
    }

    fn subscribe(&mut self, cx: &mut Context<Self>) {
        self.subscriptions.push(
            cx.subscribe(&self.stores.settings, |this, _, event: &StoreEvent, cx| {
                this.on_store_event(event.clone(), cx)
            }),
        );
        self.subscriptions.push(cx.subscribe(
            &self.stores.navigation,
            |this, _, event: &StoreEvent, cx| this.on_store_event(event.clone(), cx),
        ));
        self.subscriptions.push(
            cx.subscribe(&self.stores.wsl, |this, _, event: &StoreEvent, cx| {
                this.on_store_event(event.clone(), cx)
            }),
        );
        self.subscriptions.push(
            cx.subscribe(&self.stores.wslc, |this, _, event: &StoreEvent, cx| {
                this.on_store_event(event.clone(), cx)
            }),
        );
        self.subscriptions.push(
            cx.subscribe(&self.stores.tasks, |this, _, event: &StoreEvent, cx| {
                this.on_store_event(event.clone(), cx)
            }),
        );
    }

    fn on_store_event(&mut self, event: StoreEvent, cx: &mut Context<Self>) {
        match event {
            StoreEvent::LogLevelRequested(level) => {
                let host = cx.global::<AppServices>().host().clone();
                crate::io::send_io(&self.sender, move || {
                    WorkerMessage::LogLevel(host.set_log_level(level).map(|_| host.log_level()))
                });
            }
            StoreEvent::BackgroundProbesChanged(include) => {
                cx.global::<AppServices>()
                    .command_log()
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .set_include_background_probes(include);
            }
            StoreEvent::AppAutostartRequested(enabled) => {
                let host = cx.global::<AppServices>().host().clone();
                crate::io::send_io(&self.sender, move || {
                    let result = enabled
                        .map_or(Ok(()), |enabled| host.set_app_autostart(enabled))
                        .and_then(|_| host.app_autostart_registration());
                    WorkerMessage::AppAutostart(result)
                });
            }
            StoreEvent::PreferencesChanged(preferences) => {
                self.apply_update_preferences(&preferences, cx);
                if preferences.hide_wslc_nav
                    && self.stores.navigation.read(cx).route() == Route::Wslc
                {
                    self.stores.navigation.update(cx, |navigation, cx| {
                        navigation.set_route(Route::Overview, cx)
                    });
                }
                match preferences.locale_preference {
                    LocalePreference::ZhCn => self.apply_locale(EffectiveLocale::ZhCn, cx),
                    LocalePreference::En => self.apply_locale(EffectiveLocale::En, cx),
                    LocalePreference::FollowSystem => self.apply_locale(self.system_locale, cx),
                }
                if cx.try_global::<gpui_kit::component::Theme>().is_some() {
                    use gpui_kit::component::{Theme, ThemeMode};
                    use wsldesktop_core::settings::ThemePreference;
                    match preferences.theme_preference {
                        ThemePreference::Light => {
                            Theme::change(ThemeMode::Light, None, cx);
                            cx.refresh_windows();
                        }
                        ThemePreference::Dark => {
                            Theme::change(ThemeMode::Dark, None, cx);
                            cx.refresh_windows();
                        }
                        ThemePreference::FollowSystem => {}
                    }
                    wsldesktop_ui::theme::apply_font_family(
                        cx,
                        preferences.ui_font_family.as_deref(),
                    );
                }
                self.pending_settings = Some(preferences);
                self.flush_persistence();
            }
            StoreEvent::NavigationChanged(navigation) => match navigation.route {
                Route::Wsl => self
                    .stores
                    .wsl
                    .update(cx, |store, cx| store.request_refresh(cx)),
                Route::Wslc => self
                    .stores
                    .wslc
                    .update(cx, |store, cx| store.request_refresh(cx)),
                _ => {}
            },
            StoreEvent::RefreshWsl(epoch, origin) => {
                let gateway = cx.global::<AppServices>().wsl().clone();
                crate::io::send_io(&self.sender, move || {
                    WorkerMessage::WslSnapshot(
                        epoch,
                        wsldesktop_adapters::command::with_command_origin(origin, || {
                            gateway.discover()
                        }),
                    )
                });
            }
            StoreEvent::RefreshWslc(epoch) => {
                let gateway = cx.global::<AppServices>().wslc().clone();
                crate::io::send_io(&self.sender, move || {
                    WorkerMessage::WslcSnapshot(
                        epoch,
                        wsldesktop_adapters::command::with_command_origin(
                            wsldesktop_core::diagnostic::CommandOrigin::UserOperation,
                            || gateway.discover(),
                        ),
                    )
                });
            }
            StoreEvent::RefreshWslcRegistries {
                epoch,
                settings_file,
            } => {
                let gateway = cx.global::<AppServices>().wslc().clone();
                crate::io::send_io(&self.sender, move || {
                    WorkerMessage::WslcRegistries(
                        epoch,
                        gateway.registry_credentials(settings_file.as_deref()),
                    )
                });
            }
            StoreEvent::RefreshWslcResources {
                session,
                epoch,
                kind,
            } => {
                let gateway = cx.global::<AppServices>().wslc().clone();
                crate::io::send_io(&self.sender, move || {
                    let result = match kind {
                        Some(kind) => gateway.list_resource_kind(&session, kind),
                        None => gateway.list_resources(&session),
                    };
                    WorkerMessage::WslcResources {
                        session,
                        epoch,
                        kind,
                        result,
                    }
                });
            }
            StoreEvent::WslSnapshotChanged => {
                self.reconcile_wsl_keepalive(cx);
                self.reconcile_wsl_config_restarts(cx);
                let names: Vec<_> = self
                    .stores
                    .wsl
                    .read(cx)
                    .snapshot()
                    .distros
                    .iter()
                    .map(|distro| distro.name.clone())
                    .collect();
                let mut navigation = self.stores.navigation.read(cx).snapshot().clone();
                if navigation
                    .distro
                    .as_ref()
                    .is_some_and(|name| !names.contains(name))
                {
                    navigation.distro = None;
                    self.stores
                        .navigation
                        .update(cx, |store, cx| store.set_snapshot(navigation, cx));
                }
                self.publish_tray(cx);
            }
            StoreEvent::WslcSnapshotChanged => {
                self.reconcile_wslc_config_restarts(cx);
                let sessions: Vec<_> = self
                    .stores
                    .wslc
                    .read(cx)
                    .snapshot()
                    .sessions
                    .iter()
                    .filter(|session| session.is_active && session.is_accessible)
                    .map(|session| session.id.clone())
                    .collect();
                let mut navigation = self.stores.navigation.read(cx).snapshot().clone();
                if navigation
                    .session
                    .as_ref()
                    .is_some_and(|session| !sessions.contains(session))
                    || navigation.session.is_none() && !sessions.is_empty()
                {
                    navigation.session = sessions.first().cloned();
                    navigation.container = None;
                    self.stores
                        .navigation
                        .update(cx, |store, cx| store.set_snapshot(navigation, cx));
                }
                self.publish_tray(cx);
            }
            StoreEvent::TasksChanged | StoreEvent::WslcResourcesUpdated => self.publish_tray(cx),
            StoreEvent::CancelTask(id) => {
                let error = self.cancel(id, cx).err();
                self.stores
                    .tasks
                    .update(cx, |store, cx| store.set_action_error(error, cx));
            }
        }
    }

    pub fn apply_locale(&mut self, locale: EffectiveLocale, cx: &mut Context<Self>) {
        gpui_kit::component::set_locale(locale.tag());
        let snapshot = self.tray_snapshot_for(locale, cx);
        cx.global::<AppServices>().publish_tray(snapshot);
        self.stores
            .settings
            .update(cx, |store, cx| store.apply_locale(locale, cx));
        cx.refresh_windows();
    }

    fn tray_snapshot(&self, cx: &App) -> TraySnapshot {
        self.tray_snapshot_for(self.stores.settings.read(cx).locale(), cx)
    }
    fn tray_snapshot_for(&self, locale: EffectiveLocale, cx: &App) -> TraySnapshot {
        let tasks = self.stores.tasks.read(cx);
        let active_tasks = tasks
            .records()
            .iter()
            .filter(|record| wsldesktop_ui::task::is_active(record.state))
            .count();
        let mut snapshot = TraySnapshot::default();
        snapshot.locale = locale;
        snapshot.active_tasks = active_tasks;
        snapshot.quit_blocked = tasks.is_quit_blocked();
        snapshot.show_label = wsldesktop_ui::tr!("shell.tray_show", locale = locale.tag());
        snapshot.quit_label = wsldesktop_ui::tr!("shell.tray_quit", locale = locale.tag());
        snapshot.tooltip =
            wsldesktop_ui::tr_count!("shell.tray_tooltip", active_tasks, locale = locale.tag());
        snapshot.refresh_label = wsldesktop_ui::tr!("desktop.tray_refresh", locale = locale.tag());
        snapshot.shutdown_label =
            wsldesktop_ui::tr!("desktop.tray_shutdown", locale = locale.tag());
        snapshot.wsl_label = wsldesktop_ui::tr!("shell.wsl", locale = locale.tag());
        let services = cx.global::<AppServices>();
        let wsl = self.stores.wsl.read(cx).snapshot();
        snapshot.shutdown_disabled = wsl.environment
            != wsldesktop_core::ports::WslEnvironment::Ready
            || services
                .locks()
                .check([wsldesktop_core::resource_lock::ResourceLock::WslGlobalExclusive])
                .is_err();
        snapshot.wsl_entries = wsl
            .distros
            .iter()
            .take(10)
            .map(|distro| {
                wsldesktop_core::tray::TrayEntry::new(
                    &distro.name,
                    TrayAction::OpenDistro(distro.name.clone()),
                )
                .disabled(
                    wsl.environment != wsldesktop_core::ports::WslEnvironment::Ready
                        || !wsldesktop_core::wsl_lifecycle::command_available(
                            distro,
                            wsldesktop_core::wsl_lifecycle::DistroCommand::Terminal,
                        )
                        || services
                            .locks()
                            .check([
                                wsldesktop_core::resource_lock::ResourceLock::WslDistroExclusive(
                                    distro.name.clone(),
                                ),
                            ])
                            .is_err(),
                )
            })
            .collect();
        if !self.stores.settings.read(cx).preferences().hide_wslc_nav {
            snapshot.wslc_label = wsldesktop_ui::tr!("desktop.tray_wslc", locale = locale.tag());
            let wslc = self.stores.wslc.read(cx);
            snapshot.wslc_entries = wslc
                .snapshot()
                .sessions
                .iter()
                .filter(|session| session.is_active && session.is_accessible)
                .flat_map(|session| wslc.resources(&session.id).unwrap_or_default().iter())
                .filter(|resource| resource.is_running())
                .take(10)
                .map(|resource| {
                    wsldesktop_core::tray::TrayEntry::new(
                        &resource.name,
                        TrayAction::OpenContainer(
                            wsldesktop_core::settings::WslcContainerRef::new(
                                &resource.session,
                                &resource.id,
                            ),
                        ),
                    )
                    .disabled(
                        services
                            .locks()
                            .check([
                                wsldesktop_core::resource_lock::ResourceLock::WslcResourceExclusive(
                                    resource.session.clone(),
                                    wsldesktop_core::resource_lock::WslcResourceKind::Container,
                                    resource.id.clone(),
                                ),
                            ])
                            .is_err(),
                    )
                })
                .collect();
        }
        snapshot
    }
    fn publish_tray(&self, cx: &App) {
        cx.global::<AppServices>()
            .publish_tray(self.tray_snapshot(cx));
    }

    pub fn submit(
        &mut self,
        request: TaskRequest,
        job: TaskJob,
        cx: &mut Context<Self>,
    ) -> DomainResult<TaskId> {
        let id = self
            .stores
            .tasks
            .update(cx, |tasks, _| tasks.engine.submit(request, timestamp()))?;
        self.jobs.insert(id, job);
        self.pump(cx);
        Ok(id)
    }

    pub fn cancel(&mut self, id: TaskId, cx: &mut Context<Self>) -> DomainResult<()> {
        self.stores
            .tasks
            .update(cx, |tasks, _| tasks.engine.cancel(id, timestamp()))?;
        self.pump(cx);
        Ok(())
    }

    fn pump(&mut self, cx: &mut Context<Self>) {
        let launches = self
            .stores
            .tasks
            .update(cx, |tasks, _| tasks.engine.schedule(timestamp()));
        for launch in launches {
            let mut keepalive = Vec::new();
            if let Some(record) = self
                .stores
                .tasks
                .read(cx)
                .engine
                .record(launch.id())
                .cloned()
            {
                use wsldesktop_core::task::{TaskKind, TaskTarget};
                match (record.kind, record.target) {
                    (TaskKind::WslUpdate | TaskKind::OptimizeVhdCompact, _) => {
                        keepalive = cx.global_mut::<AppServices>().take_all_keepalive();
                    }
                    (
                        TaskKind::WslExport
                        | TaskKind::WslClone
                        | TaskKind::DiskCompaction
                        | TaskKind::DistroMigration,
                        TaskTarget::WslDistro(name),
                    ) => keepalive.extend(cx.global_mut::<AppServices>().take_keepalive(&name)),
                    _ => {}
                }
            }
            if let Some(job) = self.jobs.remove(&launch.id())
                && let Err(error) = job.start(
                    launch.id(),
                    launch.cancellation().clone(),
                    self.sender.clone(),
                    keepalive,
                )
            {
                self.stores
                    .tasks
                    .update(cx, |tasks, _| {
                        tasks
                            .engine
                            .finish(launch.id(), Err(error.clone()), timestamp())
                    })
                    .expect("launched task exists");
                cx.emit(CoordinatorEvent::OperationFailed {
                    error,
                    task: Some(launch.id()),
                });
            }
        }
        self.jobs.retain(|id, _| {
            self.stores
                .tasks
                .read(cx)
                .engine
                .record(*id)
                .is_some_and(|record| record.state == TaskState::Queued)
        });
        self.stores.tasks.update(cx, |tasks, cx| tasks.publish(cx));
        self.persist_history(cx);
        self.reconcile_workload_autostart(cx);
    }

    fn receive_messages(&mut self, receiver: Receiver<WorkerMessage>, cx: &mut Context<Self>) {
        self.message_task = Some(cx.spawn(async move |this, cx| {
            while let Ok(message) = receiver.recv().await {
                if this
                    .update(cx, |coordinator, cx| {
                        coordinator.on_worker_message(message, cx)
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    fn on_worker_message(&mut self, message: WorkerMessage, cx: &mut Context<Self>) {
        match message {
            WorkerMessage::UpdateChecked {
                revision,
                request,
                manual,
                result,
            } => {
                self.apply_update_check(revision, request, manual, result, cx);
            }
            WorkerMessage::UpdateDownloadProgress {
                revision,
                transferred_bytes,
                total_bytes,
            } => {
                self.apply_update_download_progress(revision, transferred_bytes, total_bytes, cx);
            }
            WorkerMessage::UpdateDownloadFinished {
                revision,
                version,
                result,
            } => {
                self.apply_update_download_finished(revision, version, result, cx);
            }
            WorkerMessage::DataDirectoryOpened(result) => {
                if let Err(error) = result {
                    cx.emit(CoordinatorEvent::OperationFailed { error, task: None });
                }
            }
            WorkerMessage::WorkloadAutoStart(reporter, settings, session, reply) => {
                self.begin_workload_autostart(reporter, settings, session, reply, cx);
            }
            WorkerMessage::WorkloadKeepalive(name, handle, cancellation, reply) => {
                let result = if cancellation.is_cancelled() {
                    std::thread::spawn(move || drop(handle));
                    Err(wsldesktop_core::error::DomainError::new(
                        ErrorKind::Cancelled,
                    ))
                } else {
                    self.register_wsl_keepalive(&name, handle, cx);
                    Ok(())
                };
                let _ = reply.try_send(result);
            }
            WorkerMessage::LogLevel(result) => self
                .stores
                .settings
                .update(cx, |store, cx| store.apply_log_level(result, cx)),
            WorkerMessage::AppAutostart(result) => self
                .stores
                .settings
                .update(cx, |store, cx| store.apply_autostart(result, cx)),
            WorkerMessage::InstallLocationResult(id, root, result, reply) => {
                if result.is_ok() {
                    self.stores.settings.update(cx, |store, cx| {
                        let mut preferences = store.preferences().clone();
                        preferences.default_install_location = Some(root);
                        store.set_preferences(preferences, cx);
                    });
                }
                self.install_location_replies.insert(id, (result, reply));
            }
            WorkerMessage::ConfigurationSaved(id, event, reply) => {
                self.configuration_saved(&event, cx);
                self.config_replies
                    .insert(id, (Ok(event.snapshot().clone()), reply));
            }
            WorkerMessage::ConfigurationResult(id, result, reply) => {
                self.config_replies.insert(id, (result, reply));
            }
            WorkerMessage::WslcResourceFinished(session, kind, result, guard) => {
                let notice = result.as_ref().err().cloned();
                self.stores.wslc.update(cx, |store, cx| {
                    store.finish_action(result, cx);
                    if kind == wsldesktop_core::resource_lock::WslcResourceKind::Registry {
                        store.request_registries(cx);
                        if session.is_some() {
                            store.request_refresh(cx);
                        }
                    } else {
                        store.request_refresh(cx);
                    }
                });
                drop(guard);
                if let Some(session) = session {
                    self.stores.wslc.update(cx, |store, cx| {
                        store.invalidate_resources(&session, kind, cx)
                    });
                    cx.emit(CoordinatorEvent::WslcResourcesChanged(session, kind));
                }
                if let Some(error) = notice {
                    cx.emit(CoordinatorEvent::OperationFailed { error, task: None });
                }
            }
            WorkerMessage::WslcContainersChanged(session) => {
                self.stores.wslc.update(cx, |store, cx| {
                    store.invalidate_resources(
                        &session,
                        wsldesktop_core::resource_lock::WslcResourceKind::Container,
                        cx,
                    )
                });
                cx.emit(CoordinatorEvent::WslcContainersChanged(session))
            }
            WorkerMessage::WslcInstantFinished(session, result, guard) => {
                let notice = result.as_ref().err().cloned();
                self.stores.wslc.update(cx, |store, cx| {
                    store.finish_action(result, cx);
                    store.request_refresh(cx);
                });
                drop(guard);
                if let Some(session) = session {
                    self.stores.wslc.update(cx, |store, cx| {
                        store.invalidate_resources(
                            &session,
                            wsldesktop_core::resource_lock::WslcResourceKind::Container,
                            cx,
                        )
                    });
                    cx.emit(CoordinatorEvent::WslcContainersChanged(session));
                }
                if let Some(error) = notice {
                    cx.emit(CoordinatorEvent::OperationFailed { error, task: None });
                }
            }
            WorkerMessage::OpenIntegratedTerminal(target) => {
                cx.emit(CoordinatorEvent::OpenIntegratedTerminal(target));
            }
            WorkerMessage::WslcRegistries(epoch, result) => self
                .stores
                .wslc
                .update(cx, |store, cx| store.apply_registries(epoch, result, cx)),
            WorkerMessage::WslcResources {
                session,
                epoch,
                kind,
                result,
            } => {
                self.stores.wslc.update(cx, |store, cx| {
                    store.apply_resources(&session, epoch, kind, result, cx)
                });
            }
            WorkerMessage::MigrationArchived(id) => self
                .stores
                .wsl
                .update(cx, |store, cx| store.archive_migration(&id, cx)),
            WorkerMessage::MigrationJournal(result) => self.stores.wsl.update(cx, |store, cx| {
                store.apply_migration_journal(result, cx);
            }),
            WorkerMessage::WslSnapshot(epoch, result) => {
                if self
                    .pending_wsl
                    .as_ref()
                    .is_none_or(|(current, _)| epoch >= *current)
                {
                    self.pending_wsl = Some((epoch, result));
                }
                self.schedule_event_frame(cx);
            }
            WorkerMessage::WslcSnapshot(epoch, result) => {
                if self
                    .pending_wslc
                    .as_ref()
                    .is_none_or(|(current, _)| epoch >= *current)
                {
                    self.pending_wslc = Some((epoch, result));
                }
                self.schedule_event_frame(cx);
            }
            WorkerMessage::TaskProgress(id, progress) => {
                self.pending_progress.insert(id, progress);
                self.schedule_event_frame(cx);
            }
            WorkerMessage::TaskOutcome(id, outcome) => {
                let _ = self
                    .stores
                    .tasks
                    .update(cx, |tasks, _| tasks.engine.set_outcome(id, outcome));
                self.stores.tasks.update(cx, |tasks, cx| tasks.publish(cx));
            }
            WorkerMessage::WslInstantFinished(name, result, guard) => {
                let started = matches!(&result, Ok(Some(_)));
                let error = match result {
                    Ok(Some(handle)) => {
                        if let Some(name) = &name {
                            self.register_wsl_keepalive(name, handle, cx);
                        }
                        None
                    }
                    Ok(None) => None,
                    Err(error) => Some(error),
                };
                let notice = error.clone();
                self.stores.wsl.update(cx, |store, cx| {
                    store.finish_action(name.as_deref(), error, cx);
                    if !started {
                        store.request_refresh(cx);
                    }
                });
                drop(guard);
                if let Some(error) = notice {
                    cx.emit(CoordinatorEvent::OperationFailed { error, task: None });
                }
            }
            WorkerMessage::TaskLog(id, ring) => {
                let destination = self.pending_logs.entry(id).or_default();
                for line in ring.lines() {
                    destination.append(line);
                }
                if self.log_frame.is_none() {
                    let timer = cx.background_executor().timer(Self::LOG_FRAME);
                    self.log_frame = Some(cx.spawn(async move |this, cx| {
                        timer.await;
                        let _ = this.update(cx, |coordinator, cx| {
                            coordinator.log_frame = None;
                            let logs = std::mem::take(&mut coordinator.pending_logs);
                            coordinator
                                .stores
                                .tasks
                                .update(cx, |tasks, cx| tasks.append_logs(logs, cx));
                        });
                    }));
                }
            }
            WorkerMessage::EnterNonInterruptible(id, reply) => {
                let result = self
                    .stores
                    .tasks
                    .update(cx, |tasks, _| tasks.engine.enter_non_interruptible(id));
                self.stores.tasks.update(cx, |tasks, cx| tasks.publish(cx));
                self.persist_history(cx);
                let _ = reply.send(result);
            }
            WorkerMessage::InstallMigration(id, transaction, reply) => {
                let result = self.stores.tasks.update(cx, |tasks, _| {
                    tasks
                        .engine
                        .set_install_migration(id, transaction.id.clone())
                });
                if result.is_ok() {
                    self.stores.wsl.update(cx, |store, cx| {
                        let mut migrations = store.migrations().to_vec();
                        migrations.retain(|existing| existing.id != transaction.id);
                        migrations.push(transaction);
                        store.set_migrations(migrations, cx);
                    });
                    self.stores.tasks.update(cx, |tasks, cx| tasks.publish(cx));
                    self.persist_history(cx);
                }
                let _ = reply.send(result);
            }
            WorkerMessage::TaskFinished(id, result) => {
                let notice = result.as_ref().err().cloned();
                let announce = self
                    .stores
                    .tasks
                    .read(cx)
                    .engine
                    .record(id)
                    .is_some_and(|record| {
                        record.parent_id.is_none()
                            && !matches!(
                                record.kind,
                                wsldesktop_core::task::TaskKind::WorkloadAutoStart
                            )
                    });
                let wslc_session =
                    self.stores
                        .tasks
                        .read(cx)
                        .engine
                        .record(id)
                        .and_then(|record| match &record.target {
                            wsldesktop_core::task::TaskTarget::WslcSession(session)
                            | wsldesktop_core::task::TaskTarget::WslcResource { session, .. } => {
                                Some(session.clone())
                            }
                            _ => None,
                        });
                let wsl_kind = self
                    .stores
                    .tasks
                    .read(cx)
                    .engine
                    .record(id)
                    .map(|record| record.kind);
                let is_wsl = matches!(
                    wsl_kind,
                    Some(
                        wsldesktop_core::task::TaskKind::WslStart
                            | wsldesktop_core::task::TaskKind::WslInstall
                            | wsldesktop_core::task::TaskKind::WslImport
                            | wsldesktop_core::task::TaskKind::WslExport
                            | wsldesktop_core::task::TaskKind::WslClone
                            | wsldesktop_core::task::TaskKind::DistroMigration
                            | wsldesktop_core::task::TaskKind::DiskCompaction
                            | wsldesktop_core::task::TaskKind::OptimizeVhdCompact
                            | wsldesktop_core::task::TaskKind::WslUpdate
                            | wsldesktop_core::task::TaskKind::EnableWslFeatures
                    )
                );
                let warning = result
                    .as_ref()
                    .err()
                    .filter(|error| matches!(error.kind(), ErrorKind::SparseRestoreFailed { .. }))
                    .cloned();
                if let Some(progress) = self.pending_progress.remove(&id) {
                    let _ = self
                        .stores
                        .tasks
                        .update(cx, |tasks, _| tasks.engine.set_progress(id, progress));
                }
                let _ = self
                    .stores
                    .tasks
                    .update(cx, |tasks, _| tasks.engine.finish(id, result, timestamp()));
                self.pump(cx);
                if let Some((result, reply)) = self.config_replies.remove(&id) {
                    let _ = reply.try_send(result);
                }
                if let Some((result, reply)) = self.install_location_replies.remove(&id) {
                    let _ = reply.try_send(result);
                }
                if is_wsl {
                    self.stores.wsl.update(cx, |store, cx| {
                        if let Some(warning) = warning {
                            store.record_warning(warning, cx);
                        }
                        if wsl_kind == Some(wsldesktop_core::task::TaskKind::WslStart) {
                            store.refresh_after_start(cx);
                        } else {
                            store.request_refresh(cx);
                        }
                    });
                }
                if let Some(session) = wslc_session {
                    self.stores.wslc.update(cx, |store, cx| {
                        store.invalidate_resources(
                            &session,
                            wsldesktop_core::resource_lock::WslcResourceKind::Image,
                            cx,
                        )
                    });
                    cx.emit(CoordinatorEvent::WslcOperationFinished(session));
                }
                if announce
                    && let Some(error) = notice.filter(|error| {
                        !matches!(
                            error.kind(),
                            ErrorKind::Cancelled
                                | ErrorKind::ConfigConflict
                                | ErrorKind::ConfigSyntaxError { .. }
                                | ErrorKind::ValidationFailed { .. }
                                | ErrorKind::ConfirmationRequired
                                | ErrorKind::DefaultUserUnverified { .. }
                        )
                    })
                {
                    cx.emit(CoordinatorEvent::OperationFailed {
                        error,
                        task: Some(id),
                    });
                }
            }
            WorkerMessage::LocksChanged => {
                self.pump(cx);
                self.publish_tray(cx);
            }
            WorkerMessage::Persisted(request, result) => {
                match request {
                    PersistRequest::Tasks(_) => self.stores.tasks.update(cx, |store, cx| {
                        store.set_persistence_error(result.err(), cx)
                    }),
                    PersistRequest::Settings(_) => self.stores.settings.update(cx, |store, cx| {
                        store.set_persistence_error(result.err(), cx)
                    }),
                    PersistRequest::Flush(_, _, _) => unreachable!(),
                }
                self.flush_persistence();
            }
        }
    }

    fn register_wsl_keepalive(&self, name: &str, handle: Box<dyn Send>, cx: &mut Context<Self>) {
        let old = cx.global_mut::<AppServices>().take_keepalive(name);
        cx.global_mut::<AppServices>()
            .register_keepalive(name, handle);
        self.stores
            .wsl
            .update(cx, |store, cx| store.refresh_after_start(cx));
        if old.is_some() {
            std::thread::spawn(move || drop(old));
        }
    }

    fn schedule_event_frame(&mut self, cx: &mut Context<Self>) {
        if self.event_frame.is_some() {
            return;
        }
        let timer = cx.background_executor().timer(Self::EVENT_FRAME);
        self.event_frame = Some(cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |coordinator, cx| coordinator.flush_events(cx));
        }));
    }

    fn flush_events(&mut self, cx: &mut Context<Self>) {
        self.event_frame = None;
        if let Some((epoch, result)) = self.pending_wsl.take() {
            self.stores.wsl.update(cx, |store, cx| {
                store.apply_snapshot(epoch, result, cx);
                if store.complete_refresh(epoch) {
                    store.request_refresh(cx);
                }
            });
        }
        if let Some((epoch, result)) = self.pending_wslc.take() {
            let enabled = !self.stores.settings.read(cx).preferences().hide_wslc_nav;
            self.stores.wslc.update(cx, |store, cx| {
                store.apply_snapshot(epoch, result, cx);
                if store.complete_refresh(epoch) {
                    store.request_refresh(cx);
                } else {
                    store.finish_tray_refresh(enabled, cx);
                }
            });
        }
        let progress = std::mem::take(&mut self.pending_progress);
        if !progress.is_empty() {
            self.stores.tasks.update(cx, |tasks, cx| {
                for (id, progress) in progress {
                    let _ = tasks.engine.set_progress(id, progress);
                }
                tasks.publish(cx);
            });
            self.persist_history(cx);
        }
    }

    fn persist_history(&mut self, cx: &App) {
        let history = self.stores.tasks.read(cx).engine.history();
        if self.last_history.as_ref() == Some(&history) {
            return;
        }
        self.last_history = Some(history.clone());
        self.pending_history = Some(history);
        self.flush_persistence();
    }
    pub fn retry_persistence(&mut self, cx: &mut Context<Self>) {
        self.last_history = None;
        self.pending_settings = Some(self.stores.settings.read(cx).preferences().clone());
        self.persist_history(cx);
    }
    pub(crate) fn flush_for_exit(&mut self, cx: &App) -> Receiver<DomainResult<()>> {
        let (sender, receiver) = async_channel::bounded(1);
        self.pending_flush = Some(PersistRequest::Flush(
            self.stores.settings.read(cx).preferences().clone(),
            self.stores.tasks.read(cx).engine.history(),
            sender,
        ));
        self.flush_persistence();
        receiver
    }
    fn flush_persistence(&mut self) {
        if let Some(history) = self.pending_history.take()
            && let Err(mpsc::TrySendError::Full(PersistRequest::Tasks(history))) =
                self.persist_sender.try_send(PersistRequest::Tasks(history))
        {
            self.pending_history = Some(history);
        }
        if let Some(settings) = self.pending_settings.take()
            && let Err(mpsc::TrySendError::Full(PersistRequest::Settings(settings))) = self
                .persist_sender
                .try_send(PersistRequest::Settings(settings))
        {
            self.pending_settings = Some(settings);
        }
        if let Some(request) = self.pending_flush.take() {
            match self.persist_sender.try_send(request) {
                Ok(()) => {}
                Err(mpsc::TrySendError::Full(request)) => self.pending_flush = Some(request),
                Err(mpsc::TrySendError::Disconnected(PersistRequest::Flush(_, _, reply))) => {
                    let _ = reply.try_send(Err(wsldesktop_core::error::DomainError::new(
                        ErrorKind::CommandFailed,
                    )));
                }
                Err(mpsc::TrySendError::Disconnected(_)) => unreachable!(),
            }
        }
    }
}

pub(crate) fn timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

fn start_lock_bridge(
    receiver: mpsc::Receiver<wsldesktop_core::resource_lock::LocksChanged>,
    sender: Sender<WorkerMessage>,
    stop: CancellationToken,
) {
    std::thread::spawn(move || {
        while !stop.is_cancelled() {
            match receiver.recv_timeout(Duration::from_millis(50)) {
                Ok(_) => {
                    if sender.send_blocking(WorkerMessage::LocksChanged).is_err() {
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    });
}

fn start_persistence_bridge(
    store: JsonStore,
    receiver: mpsc::Receiver<PersistRequest>,
    sender: Sender<WorkerMessage>,
) {
    std::thread::spawn(move || {
        while let Ok(request) = receiver.recv() {
            if let PersistRequest::Flush(settings, history, reply) = request {
                let result = store
                    .save_settings(&settings)
                    .and_then(|_| store.save_task_history(&history));
                let _ = reply.send_blocking(result);
                continue;
            }
            let result = match &request {
                PersistRequest::Tasks(history) => store.save_task_history(history),
                PersistRequest::Settings(settings) => store.save_settings(settings),
                PersistRequest::Flush(_, _, _) => unreachable!(),
            };
            if sender
                .send_blocking(WorkerMessage::Persisted(request, result))
                .is_err()
            {
                break;
            }
        }
    });
}
