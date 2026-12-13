use super::{is_session_ready, observe_wslc_lifecycle};
use crate::{
    coordinator::{AppCoordinator, AppStores, CoordinatorEvent},
    navigation::{Route, WslcPage},
    services::AppServices,
};
use async_channel::{Receiver, Sender, TrySendError};
use gpui_kit::{Context, Entity, Subscription, Task, Window, WindowVisibility};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    ports::{CancellationToken, WslcGateway},
    resource_lock::WslcResourceKind,
    wslc::{
        WslcStreamMessage, WslcStreamRequest, WslcStreamSink,
        activity::{ReconnectBackoff, WslcForeground, WslcSubscriptionPolicy},
    },
};

#[derive(Clone, PartialEq, Eq)]
struct Foreground {
    visible: bool,
    focused: bool,
    in_view: bool,
    page: WslcPage,
    session: Option<String>,
    runtime_id: Option<u64>,
    creator_pid: Option<u32>,
}

impl Foreground {
    fn is_front(&self) -> bool {
        self.visible && self.focused && self.in_view
    }
}

struct StreamLease {
    session: String,
    stop: CancellationToken,
}

impl Drop for StreamLease {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

#[derive(Default)]
struct SyncState {
    policy: WslcSubscriptionPolicy,
    foreground: Option<Foreground>,
    events: Option<StreamLease>,
    event_task: Option<Task<()>>,
    logs: BTreeMap<String, StreamLease>,
    tick: Option<Task<()>>,
    batch: Option<Task<()>>,
    pending_kinds: BTreeSet<WslcResourceKind>,
    retry_at: Duration,
    started_at: Option<Duration>,
    last_probe: Duration,
    backoff: ReconnectBackoff,
    error: Option<DomainError>,
}

pub struct WslcSynchronization {
    stores: AppStores,
    origin: Instant,
    state: SyncState,
    subscriptions: Vec<Subscription>,
}

impl WslcSynchronization {
    pub fn new(
        coordinator: Entity<AppCoordinator>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let stores = coordinator.read(cx).stores().clone();
        let mut subscriptions =
            observe_wslc_lifecycle(&stores, window, Self::synchronize, Self::on_close, cx);
        subscriptions.push(cx.subscribe_in(
            &coordinator,
            window,
            |this, _, event, _, cx| match event {
                CoordinatorEvent::WslcContainersChanged(session)
                    if this.is_front_session(session) =>
                {
                    this.request_resources(session, Some(WslcResourceKind::Container), cx);
                }
                CoordinatorEvent::WslcOperationFinished(session)
                    if this.is_front_session(session) =>
                {
                    this.request_resources(session, Some(WslcResourceKind::Image), cx);
                    this.stores
                        .wslc()
                        .update(cx, |store, cx| store.request_refresh(cx));
                }
                CoordinatorEvent::WslcResourcesChanged(session, kind)
                    if *kind != WslcResourceKind::Registry && this.is_front_session(session) =>
                {
                    this.request_resources(session, Some(*kind), cx);
                }
                _ => {}
            },
        ));
        let mut this = Self {
            stores,
            origin: cx.background_executor().now(),
            state: SyncState::default(),
            subscriptions,
        };
        this.stores
            .wslc()
            .update(cx, |store, cx| store.request_refresh(cx));
        this.synchronize(window, cx);
        this
    }
    pub fn error(&self) -> Option<&DomainError> {
        self.state.error.as_ref()
    }
    fn on_close(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = self
            .state
            .foreground
            .as_ref()
            .and_then(|fg| fg.session.as_deref())
        {
            self.stores
                .wslc()
                .update(cx, |store, _| store.cancel_pending_resources(session));
        }
        self.stop_streams();
        self.state.tick = None;
    }
    fn now(&self, cx: &Context<Self>) -> Duration {
        cx.background_executor()
            .now()
            .saturating_duration_since(self.origin)
    }
    fn is_front(&self) -> bool {
        self.state
            .foreground
            .as_ref()
            .is_some_and(Foreground::is_front)
    }
    fn is_front_session(&self, session: &str) -> bool {
        self.state
            .foreground
            .as_ref()
            .is_some_and(|fg| fg.is_front() && fg.session.as_deref() == Some(session))
    }
    fn entered_page(&self, next: &Foreground, page: WslcPage) -> bool {
        next.is_front()
            && next.page == page
            && self
                .state
                .foreground
                .as_ref()
                .is_none_or(|prev| prev.page != page)
    }
    fn clear_batch(&mut self) {
        self.state.batch = None;
        self.state.pending_kinds.clear();
    }
    fn stop_streams(&mut self) {
        self.state.events = None;
        self.state.event_task = None;
        self.state.logs.clear();
        self.clear_batch();
    }
    fn synchronize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = &self.subscriptions;
        self.state
            .logs
            .retain(|_, lease| !lease.stop.is_cancelled());
        let navigation = self.stores.navigation().read(cx).snapshot();
        let overview = navigation.route == Route::Overview;
        let store = self.stores.wslc().read(cx);
        let identity = navigation
            .session
            .as_deref()
            .filter(|_| store.error().is_none())
            .and_then(|name| {
                store
                    .snapshot()
                    .sessions
                    .iter()
                    .find(|e| e.id == name && is_session_ready(e))
            });
        let session = identity.map(|e| e.id.clone());
        let running = session
            .as_deref()
            .and_then(|name| store.resources(name))
            .is_some_and(|resources| resources.iter().any(|r| r.is_running()));
        let foreground = Foreground {
            visible: window.visibility() == WindowVisibility::Visible,
            focused: window.is_window_active(),
            in_view: navigation.route == Route::Wslc,
            page: navigation.wslc_page,
            runtime_id: identity.and_then(|e| e.runtime_id),
            creator_pid: identity.and_then(|e| e.creator_pid),
            session,
        };
        let context = WslcForeground::new(
            foreground.visible,
            foreground.focused,
            foreground.in_view,
            foreground.session.clone(),
            running,
        );
        let now = self.now(cx);
        let desired = self.state.policy.update(&context, now).map(str::to_owned);
        let desired = if overview { None } else { desired };
        let became_front = foreground.is_front() && !self.is_front();
        let session_changed = self.state.foreground.as_ref().is_some_and(|prev| {
            prev.session != foreground.session
                || prev.runtime_id != foreground.runtime_id
                || prev.creator_pid != foreground.creator_pid
        });
        let entered_images = self.entered_page(&foreground, WslcPage::Images);
        let entered_registries = self.entered_page(&foreground, WslcPage::Registries);
        self.state.foreground = Some(foreground.clone());
        if entered_registries || (became_front && foreground.page == WslcPage::Registries) {
            self.stores
                .wslc()
                .update(cx, |store, cx| store.request_registries(cx));
        }
        if !foreground.is_front() {
            self.clear_batch();
            if !overview && let Some(session) = &foreground.session {
                self.stores
                    .wslc()
                    .update(cx, |store, _| store.cancel_pending_resources(session));
            }
        }
        if session_changed {
            self.state.retry_at = Duration::ZERO;
            self.state.backoff.reset();
        }
        if self
            .state
            .events
            .as_ref()
            .is_some_and(|l| Some(&l.session) != desired.as_ref())
            || desired.is_none()
            || session_changed
        {
            self.stop_streams();
        }
        if became_front
            || (foreground.is_front()
                && now.saturating_sub(self.state.last_probe) >= Duration::from_secs(5))
        {
            self.state.last_probe = now;
            self.stores
                .wslc()
                .update(cx, |store, cx| store.request_refresh(cx));
        }
        if context.is_subscription_start_allowed()
            && self.state.events.is_none()
            && now >= self.state.retry_at
            && let Some(session) = desired
        {
            self.start_events(session, window, cx);
        } else if became_front && let Some(session) = &foreground.session {
            self.request_resources(session, None, cx);
        }
        if (became_front || entered_images)
            && let Some(session) = &foreground.session
        {
            self.request_resources(session, Some(WslcResourceKind::Image), cx);
        }
        if self.state.started_at.is_some_and(|started| {
            self.state.events.is_some() && now.saturating_sub(started) >= Duration::from_secs(30)
        }) {
            self.state.backoff.reset();
        }
        if foreground.is_front() || self.state.events.is_some() || !self.state.logs.is_empty() {
            if self.state.tick.is_none() {
                self.state.tick = Some(cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.state.tick = None;
                        this.synchronize(window, cx);
                    });
                }));
            }
        } else {
            self.state.tick = None;
        }
    }
    fn request_resources(
        &self,
        session: &str,
        kind: Option<WslcResourceKind>,
        cx: &mut Context<Self>,
    ) {
        self.stores.wslc().update(cx, |store, cx| {
            store.request_resources(session, kind, cx);
        });
    }
    fn start_events(&mut self, session: String, window: &mut Window, cx: &mut Context<Self>) {
        let gateway = cx.global::<AppServices>().wslc().clone();
        let (lease, receiver, ready) =
            start_subscription(gateway, session.clone(), WslcStreamRequest::Events);
        let stop = lease.stop.clone();
        self.state.events = Some(lease);
        self.state.started_at = Some(self.now(cx));
        self.state.event_task = Some(cx.spawn_in(window, async move |this, cx| {
            if ready.recv().await.is_ok() {
                let _ = this.update_in(cx, |this, _, cx| {
                    if !stop.is_cancelled() && this.is_front() {
                        if this.state.error.take().is_some() {
                            cx.notify();
                        }
                        this.request_resources(&session, None, cx);
                    }
                });
            }
            while let Ok(message) = receiver.recv().await {
                let finished = matches!(&message, WslcStreamMessage::Finished { .. });
                if stop.is_cancelled() && !finished {
                    break;
                }
                if this
                    .update_in(cx, |this, window, cx| {
                        this.on_stream(&session, message, window, cx)
                    })
                    .is_err()
                    || finished
                {
                    break;
                }
            }
        }));
    }
    fn on_stream(
        &mut self,
        session: &str,
        message: WslcStreamMessage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match message {
            WslcStreamMessage::Event(event) => {
                self.stores
                    .wslc()
                    .update(cx, |store, cx| store.apply_event(session, &event, cx));
                if !self.is_front() {
                    self.synchronize(window, cx);
                    return;
                }
                self.state.pending_kinds.insert(event.kind());
                if self.state.batch.is_none() {
                    self.state.batch = Some(cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor()
                            .timer(AppCoordinator::EVENT_FRAME)
                            .await;
                        let _ = this.update_in(cx, |this, _, cx| {
                            this.state.batch = None;
                            let kinds = std::mem::take(&mut this.state.pending_kinds);
                            if let Some(fg) = &this.state.foreground
                                && fg.is_front()
                                && let Some(session) = &fg.session
                            {
                                this.stores.wslc().update(cx, |_, cx| cx.notify());
                                let kind = if kinds.len() == 1 {
                                    kinds.first().copied()
                                } else {
                                    None
                                };
                                this.request_resources(session, kind, cx);
                            }
                        });
                    }));
                }
            }
            WslcStreamMessage::Line { .. } => {}
            WslcStreamMessage::Finished { result, .. } => {
                self.state.events = None;
                self.state.logs.clear();
                self.clear_batch();
                self.state.started_at = None;
                self.state.retry_at = self.now(cx).saturating_add(self.state.backoff.failed());
                self.state.error = Some(
                    result
                        .err()
                        .unwrap_or_else(|| DomainError::new(ErrorKind::CommandFailed)),
                );
                cx.notify();
                if self.is_front() {
                    self.stores
                        .wslc()
                        .update(cx, |store, cx| store.request_refresh(cx));
                }
                self.synchronize(window, cx);
            }
        }
    }
    pub fn follow_logs(
        &mut self,
        container: &str,
        tail: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> DomainResult<Receiver<WslcStreamMessage>> {
        self.synchronize(window, cx);
        let session = self
            .state
            .foreground
            .as_ref()
            .filter(|fg| fg.is_front())
            .and_then(|fg| fg.session.clone())
            .ok_or_else(|| DomainError::new(ErrorKind::UnsupportedCapability))?;
        let gateway = cx.global::<AppServices>().wslc().clone();
        let (lease, receiver, _) = start_subscription(
            gateway,
            session,
            WslcStreamRequest::Logs {
                container: container.to_owned(),
                tail,
            },
        );
        self.state.logs.insert(container.to_owned(), lease);
        Ok(receiver)
    }
    pub fn stop_logs(&mut self, container: &str) {
        self.state.logs.remove(container);
    }
}

struct ChannelSink {
    sender: Sender<WslcStreamMessage>,
    finished: Arc<AtomicBool>,
}

impl WslcStreamSink for ChannelSink {
    fn publish(
        &self,
        mut message: WslcStreamMessage,
        cancellation: &CancellationToken,
    ) -> DomainResult<()> {
        let finished = matches!(&message, WslcStreamMessage::Finished { .. });
        loop {
            if cancellation.is_cancelled() {
                return Err(DomainError::new(ErrorKind::Cancelled));
            }
            match self.sender.try_send(message) {
                Ok(()) => {
                    if finished {
                        self.finished.store(true, Ordering::Release);
                    }
                    return Ok(());
                }
                Err(TrySendError::Full(returned)) => message = returned,
                Err(TrySendError::Closed(_)) => {
                    cancellation.cancel();
                    return Err(DomainError::new(ErrorKind::Cancelled));
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn start_subscription(
    gateway: Arc<dyn WslcGateway>,
    session: String,
    request: WslcStreamRequest,
) -> (StreamLease, Receiver<WslcStreamMessage>, Receiver<()>) {
    let (sender, receiver) = async_channel::bounded(64);
    let (ready_sender, ready) = async_channel::bounded(1);
    let stop = CancellationToken::default();
    let worker_stop = stop.clone();
    let finished = Arc::new(AtomicBool::new(false));
    let sink = Arc::new(ChannelSink {
        sender: sender.clone(),
        finished: finished.clone(),
    });
    let worker_session = session.clone();
    let spawn = std::thread::Builder::new()
        .name("wslc-subscription".into())
        .spawn(move || {
            match gateway.subscribe(&worker_session, &request, &worker_stop, sink.clone()) {
                Ok(handle) => {
                    let _ = ready_sender.try_send(());
                    while !worker_stop.is_cancelled() && !finished.load(Ordering::Acquire) {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    drop(handle);
                }
                Err(error) => {
                    let _ = sink.publish(
                        WslcStreamMessage::Finished {
                            result: Err(error),
                            failure: None,
                        },
                        &worker_stop,
                    );
                }
            }
        });
    if spawn.is_err() {
        let _ = sender.try_send(WslcStreamMessage::Finished {
            result: Err(DomainError::new(ErrorKind::CommandFailed)),
            failure: None,
        });
    }
    (StreamLease { session, stop }, receiver, ready)
}
