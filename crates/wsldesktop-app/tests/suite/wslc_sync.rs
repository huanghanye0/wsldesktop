use crate::support::{OtherWindow, ServiceSetup, TestDir, install_coordinator, wait_until};
use gpui_kit::{
    AnyWindowHandle, AppContext, Entity, TestAppContext, WindowOptions, WindowVisibility,
};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use wsldesktop_app::{
    coordinator::AppCoordinator,
    features::{
        tasks::worker::TaskJob,
        wslc::{WslcStore, sync::WslcSynchronization},
    },
    navigation::{Route, WslcPage},
    services::AppServices,
};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    ports::{
        CancellationToken, WslcAction, WslcEnvironment, WslcGateway, WslcResource, WslcSession,
        WslcSnapshot,
    },
    resource_lock::WslcResourceKind,
    task::{TaskKind, TaskTarget},
    task_engine::TaskRequest,
    wslc::{
        WslcFailure, WslcStreamMessage, WslcStreamRequest, WslcStreamSink,
        credentials::RegistryCredential,
    },
};

struct Gateway {
    snapshot: WslcSnapshot,
    discovery: AtomicUsize,
    full: AtomicUsize,
    images: AtomicUsize,
    registries: AtomicUsize,
    events: Arc<AtomicUsize>,
    logs: Arc<AtomicUsize>,
    running: AtomicBool,
    resource_gate: Mutex<Option<mpsc::Receiver<()>>>,
    event_sinks: Mutex<Vec<(Arc<dyn WslcStreamSink>, CancellationToken)>>,
}

impl Gateway {
    fn ready() -> Arc<Self> {
        let mut snap = WslcSnapshot::new(WslcEnvironment::Ready);
        let mut session = WslcSession::new("sandbox");
        session.is_active = true;
        snap.sessions.push(session);
        Self::with_snapshot(snap)
    }

    fn with_snapshot(snapshot: WslcSnapshot) -> Arc<Self> {
        Arc::new(Self {
            snapshot,
            discovery: AtomicUsize::new(0),
            full: AtomicUsize::new(0),
            images: AtomicUsize::new(0),
            registries: AtomicUsize::new(0),
            events: Arc::default(),
            logs: Arc::default(),
            running: AtomicBool::new(false),
            resource_gate: Mutex::new(None),
            event_sinks: Mutex::new(Vec::new()),
        })
    }

    fn emit_container(&self, action: &str) {
        let bytes = serde_json::to_vec(&serde_json::json!({
            "Type": "container", "Action": action,
            "Actor": {"ID": "worker", "Attributes": {"name": "worker"}}, "timeNano": 1,
        }))
        .unwrap();
        let event = wsldesktop_core::wslc::parse_events(&bytes)
            .unwrap()
            .remove(0);
        let (sink, cancel) = self.event_sinks.lock().unwrap().last().unwrap().clone();
        sink.publish(WslcStreamMessage::Event(event), &cancel)
            .unwrap();
    }

    fn streams_closed(&self) -> bool {
        self.events.load(Ordering::SeqCst) == 0 && self.logs.load(Ordering::SeqCst) == 0
    }
}

struct WindowOwner {
    sync: Entity<WslcSynchronization>,
}
impl gpui_kit::Render for WindowOwner {
    fn render(
        &mut self,
        _: &mut gpui_kit::Window,
        _: &mut gpui_kit::Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        gpui_kit::div()
    }
}

fn open_sync_window(
    cx: &mut TestAppContext,
    coordinator: Entity<AppCoordinator>,
) -> (AnyWindowHandle, Entity<WindowOwner>) {
    cx.update(|cx| {
        gpui_kit::open_window(WindowOptions::default(), cx, |w, cx| {
            let sync = cx.new(|cx| WslcSynchronization::new(coordinator, w, cx));
            cx.new(|_| WindowOwner { sync })
        })
        .unwrap()
    })
}

fn open_other_window(cx: &mut TestAppContext) -> AnyWindowHandle {
    let (other, _) = cx.update(|cx| {
        gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
            cx.new(|_| OtherWindow)
        })
        .unwrap()
    });
    cx.update_window(other, |_, w, _| w.activate_window())
        .unwrap();
    cx.run_until_parked();
    other
}

fn remove_window(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.update_window(handle, |_, w, _| w.remove_window())
        .unwrap();
}

struct SyncHarness {
    handle: AnyWindowHandle,
    owner: Entity<WindowOwner>,
    coordinator: Entity<AppCoordinator>,
    _dir: TestDir,
}

impl SyncHarness {
    fn new(cx: &mut TestAppContext, gateway: Arc<Gateway>) -> Self {
        cx.executor().allow_parking();
        cx.update(gpui_kit::init);
        let dir = TestDir::new();
        let coordinator = install_coordinator(
            cx,
            &dir,
            ServiceSetup {
                wslc: gateway.clone(),
                ..Default::default()
            },
        );
        let (handle, owner) = open_sync_window(cx, coordinator.clone());
        cx.update_window(handle, |_, w, _| w.activate_window())
            .unwrap();
        wait_until(cx, "discovery", |_| {
            gateway.discovery.load(Ordering::SeqCst) > 0
        });
        let stores = coordinator.read_with(cx, |c, _| c.stores().clone());
        wait_until(cx, "wslc snapshot applied", |cx| {
            stores
                .wslc()
                .read_with(cx, |s, _| s.snapshot() == &gateway.snapshot)
        });
        stores
            .navigation()
            .update(cx, |nav, cx| nav.set_route(Route::Wslc, cx));
        cx.run_until_parked();
        if gateway.snapshot.environment == WslcEnvironment::Ready {
            wait_until(cx, "wslc ready sync", |cx| {
                gateway.events.load(Ordering::SeqCst) == 1
                    && gateway.full.load(Ordering::SeqCst) > 0
                    && !stores
                        .wslc()
                        .read_with(cx, |s, _| s.is_refreshing_resources("sandbox"))
            });
        }
        Self {
            handle,
            owner,
            coordinator,
            _dir: dir,
        }
    }

    fn wslc(&self, cx: &TestAppContext) -> Entity<WslcStore> {
        self.coordinator
            .read_with(cx, |c, _| c.stores().wslc().clone())
    }

    fn route(&self, cx: &mut TestAppContext, route: Route) {
        let nav = self
            .coordinator
            .read_with(cx, |c, _| c.stores().navigation().clone());
        nav.update(cx, |nav, cx| nav.set_route(route, cx));
        cx.run_until_parked();
    }

    fn set_page(&self, cx: &mut TestAppContext, page: WslcPage) {
        let nav = self
            .coordinator
            .read_with(cx, |c, _| c.stores().navigation().clone());
        nav.update(cx, |nav, cx| {
            let mut snap = nav.snapshot().clone();
            snap.wslc_page = page;
            nav.set_snapshot(snap, cx);
        });
        cx.run_until_parked();
    }

    fn follow_logs(&self, cx: &mut TestAppContext, gateway: &Gateway) {
        let sync = self.owner.read_with(cx, |o, _| o.sync.clone());
        cx.update_window(self.handle, |_, w, cx| {
            sync.update(cx, |s, cx| s.follow_logs("worker", 100, w, cx))
        })
        .unwrap()
        .unwrap();
        wait_until(cx, "logs started", |_| {
            gateway.logs.load(Ordering::SeqCst) == 1
        });
    }

    fn close(self, cx: &mut TestAppContext) {
        remove_window(cx, self.handle);
        drop(self.owner);
        cx.run_until_parked();
    }
}

struct Lease(Arc<AtomicUsize>, CancellationToken);
impl Drop for Lease {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
        self.1.cancel();
    }
}

impl WslcGateway for Gateway {
    fn registry_credentials(
        &self,
        _: Option<&std::path::Path>,
    ) -> DomainResult<Vec<RegistryCredential>> {
        self.registries.fetch_add(1, Ordering::SeqCst);
        Ok(vec![RegistryCredential::new(
            "registry.example.test",
            "developer",
        )])
    }
    fn discover(&self) -> DomainResult<WslcSnapshot> {
        self.discovery.fetch_add(1, Ordering::SeqCst);
        Ok(self.snapshot.clone())
    }
    fn list_resources(&self, _: &str) -> DomainResult<Vec<WslcResource>> {
        let resources = if self.running.load(Ordering::SeqCst) {
            vec![
                WslcResource::new("sandbox", WslcResourceKind::Container, "worker", "worker")
                    .with_properties(
                        serde_json::json!({"State":"running"})
                            .as_object()
                            .unwrap()
                            .clone(),
                    ),
            ]
        } else {
            vec![]
        };
        self.full.fetch_add(1, Ordering::SeqCst);
        if let Some(gate) = self.resource_gate.lock().unwrap().take() {
            gate.recv_timeout(Duration::from_secs(3)).unwrap();
        }
        Ok(resources)
    }
    fn list_resource_kind(
        &self,
        _: &str,
        kind: WslcResourceKind,
    ) -> DomainResult<Vec<WslcResource>> {
        if kind == WslcResourceKind::Image {
            self.images.fetch_add(1, Ordering::SeqCst);
        }
        Ok(vec![])
    }
    fn execute(&self, _: &WslcAction, _: &CancellationToken) -> DomainResult<()> {
        panic!("passive synchronization must not execute workload actions")
    }
    fn subscribe(
        &self,
        _: &str,
        request: &WslcStreamRequest,
        cancellation: &CancellationToken,
        sink: Arc<dyn WslcStreamSink>,
    ) -> DomainResult<Box<dyn Send>> {
        if cancellation.is_cancelled() {
            return Err(DomainError::new(ErrorKind::Cancelled));
        }
        let count = match request {
            WslcStreamRequest::Events => {
                self.event_sinks
                    .lock()
                    .unwrap()
                    .push((sink, cancellation.clone()));
                self.events.clone()
            }
            WslcStreamRequest::Logs { .. } => self.logs.clone(),
        };
        count.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(Lease(count, cancellation.clone())))
    }
}

#[gpui_kit::test]
fn leaving_wslc_releases_the_subscription_after_ten_seconds(cx: &mut TestAppContext) {
    let gw = Gateway::ready();
    let h = SyncHarness::new(cx, gw.clone());
    h.follow_logs(cx, &gw);
    h.route(cx, Route::Settings);
    cx.executor().advance_clock(Duration::from_secs(9));
    cx.run_until_parked();
    assert_eq!(gw.events.load(Ordering::SeqCst), 1);
    cx.executor().advance_clock(Duration::from_secs(1));
    wait_until(cx, "streams released", |_| gw.streams_closed());
    h.close(cx);
}

#[gpui_kit::test]
fn unfocused_idle_sessions_release_after_sixty_seconds(cx: &mut TestAppContext) {
    let gw = Gateway::ready();
    let h = SyncHarness::new(cx, gw.clone());
    h.follow_logs(cx, &gw);
    let other = open_other_window(cx);
    cx.executor().advance_clock(Duration::from_secs(59));
    cx.run_until_parked();
    assert_eq!(gw.events.load(Ordering::SeqCst), 1);
    cx.executor().advance_clock(Duration::from_secs(1));
    wait_until(cx, "unfocused streams released", |_| gw.streams_closed());
    remove_window(cx, other);
    h.close(cx);
}

#[gpui_kit::test]
fn lost_events_trigger_a_full_calibration_and_a_delayed_reconnect(cx: &mut TestAppContext) {
    let gw = Gateway::ready();
    let h = SyncHarness::new(cx, gw.clone());
    h.follow_logs(cx, &gw);
    let before = gw.full.load(Ordering::SeqCst);
    let (sink, cancel) = gw.event_sinks.lock().unwrap().last().unwrap().clone();
    sink.publish(
        WslcStreamMessage::Finished {
            result: Err(DomainError::new(ErrorKind::CommandFailed)),
            failure: Some(WslcFailure::EventsLost),
        },
        &cancel,
    )
    .unwrap();
    // Wait without advancing simulated clock so the 999ms backoff check stays exact.
    let deadline = Instant::now() + Duration::from_secs(3);
    while !gw.streams_closed() {
        cx.run_until_parked();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    cx.run_until_parked();
    assert_eq!(gw.full.load(Ordering::SeqCst), before);
    cx.executor().advance_clock(Duration::from_millis(999));
    cx.run_until_parked();
    assert_eq!(gw.event_sinks.lock().unwrap().len(), 1);
    cx.executor().advance_clock(Duration::from_millis(1001));
    wait_until(cx, "reconnected", |_| {
        gw.event_sinks.lock().unwrap().len() == 2
            && gw.events.load(Ordering::SeqCst) == 1
            && gw.full.load(Ordering::SeqCst) > before
    });
    assert_eq!(gw.full.load(Ordering::SeqCst), before + 1);
    h.close(cx);
    wait_until(cx, "events closed", |_| {
        gw.events.load(Ordering::SeqCst) == 0
    });
}

#[gpui_kit::test]
fn standby_foreground_probes_never_query_resources_or_start_a_subscription(
    cx: &mut TestAppContext,
) {
    let gw = Gateway::with_snapshot(WslcSnapshot::new(WslcEnvironment::Standby));
    let h = SyncHarness::new(cx, gw.clone());
    cx.executor().advance_clock(Duration::from_secs(30));
    cx.run_until_parked();
    assert_eq!(gw.events.load(Ordering::SeqCst), 0);
    assert_eq!(gw.full.load(Ordering::SeqCst), 0);
    assert_eq!(gw.images.load(Ordering::SeqCst), 0);
    h.close(cx);
}

#[gpui_kit::test]
fn entering_images_and_refocusing_refresh_images_without_waiting_for_an_image_event(
    cx: &mut TestAppContext,
) {
    let gw = Gateway::ready();
    let h = SyncHarness::new(cx, gw.clone());
    let images = gw.images.load(Ordering::SeqCst);
    h.set_page(cx, WslcPage::Images);
    wait_until(cx, "images on enter", |_| {
        gw.images.load(Ordering::SeqCst) > images
    });
    let images = gw.images.load(Ordering::SeqCst);
    let other = open_other_window(cx);
    cx.update_window(h.handle, |_, w, _| w.activate_window())
        .unwrap();
    wait_until(cx, "images on refocus", |_| {
        gw.images.load(Ordering::SeqCst) > images
    });
    remove_window(cx, other);
    h.close(cx);
}

#[gpui_kit::test]
fn completed_in_app_image_operations_refresh_the_active_image_list(cx: &mut TestAppContext) {
    let gw = Gateway::ready();
    let h = SyncHarness::new(cx, gw.clone());
    let images = gw.images.load(Ordering::SeqCst);
    h.coordinator
        .update(cx, |c, cx| {
            c.submit(
                TaskRequest::new(
                    TaskKind::WslcLoad,
                    TaskTarget::WslcSession("sandbox".into()),
                ),
                TaskJob::new(|_| Ok(())),
                cx,
            )
        })
        .unwrap();
    wait_until(cx, "images after task", |_| {
        gw.images.load(Ordering::SeqCst) > images
    });
    h.close(cx);
}

#[gpui_kit::test]
fn running_containers_keep_an_unfocused_subscription_until_they_stop(cx: &mut TestAppContext) {
    let gw = Gateway::ready();
    gw.running.store(true, Ordering::SeqCst);
    let h = SyncHarness::new(cx, gw.clone());
    h.follow_logs(cx, &gw);
    let other = open_other_window(cx);
    cx.executor().advance_clock(Duration::from_secs(61));
    cx.run_until_parked();
    assert_eq!(gw.events.load(Ordering::SeqCst), 1);
    gw.running.store(false, Ordering::SeqCst);
    let queries = gw.full.load(Ordering::SeqCst);
    gw.emit_container("die");
    wait_until(cx, "streams released after stop", |_| gw.streams_closed());
    assert_eq!(gw.full.load(Ordering::SeqCst), queries);
    remove_window(cx, other);
    h.close(cx);
}

#[gpui_kit::test]
fn a_late_snapshot_cannot_restore_running_state_after_an_exit_event(cx: &mut TestAppContext) {
    let gw = Gateway::ready();
    gw.running.store(true, Ordering::SeqCst);
    let h = SyncHarness::new(cx, gw.clone());
    let wslc = h.wslc(cx);
    let (release, gate) = mpsc::channel();
    *gw.resource_gate.lock().unwrap() = Some(gate);
    let queries = gw.full.load(Ordering::SeqCst);
    wslc.update(cx, |s, cx| s.request_resources("sandbox", None, cx));
    wait_until(cx, "gated query started", |_| {
        gw.full.load(Ordering::SeqCst) > queries
    });
    h.route(cx, Route::Settings);
    gw.emit_container("die");
    wait_until(cx, "container stopped", |cx| {
        wslc.read_with(cx, |s, _| {
            s.resources("sandbox")
                .unwrap()
                .iter()
                .all(|r| !r.is_running())
        })
    });
    release.send(()).unwrap();
    wait_until(cx, "refresh done", |cx| {
        !wslc.read_with(cx, |s, _| s.is_refreshing_resources("sandbox"))
    });
    assert!(wslc.read_with(
        cx,
        |s, _| s.resources("sandbox").unwrap()[0].properties()["State"] == "exited"
    ));
    h.close(cx);
}

#[gpui_kit::test]
fn destroying_and_recreating_the_window_keeps_stores_and_releases_old_subscriptions(
    cx: &mut TestAppContext,
) {
    let gw = Gateway::ready();
    let h = SyncHarness::new(cx, gw.clone());
    let coordinator = h.coordinator.clone();
    let wslc = h.wslc(cx);
    remove_window(cx, h.handle);
    wait_until(cx, "old events closed", |_| {
        gw.events.load(Ordering::SeqCst) == 0
    });
    assert!(wslc.read_with(cx, |s, _| s.resources("sandbox").is_some()));
    let (rebuilt, owner) = open_sync_window(cx, coordinator);
    cx.update_window(rebuilt, |_, w, _| w.activate_window())
        .unwrap();
    wait_until(cx, "rebuilt events started", |_| {
        gw.events.load(Ordering::SeqCst) == 1 && gw.event_sinks.lock().unwrap().len() == 2
    });
    remove_window(cx, rebuilt);
    drop(owner);
    wait_until(cx, "rebuilt events closed", |_| {
        gw.events.load(Ordering::SeqCst) == 0
    });
}

#[gpui_kit::test]
fn external_container_events_update_tray_shortcuts_before_an_equal_refresh(
    cx: &mut TestAppContext,
) {
    let gw = Gateway::ready();
    gw.running.store(true, Ordering::SeqCst);
    let h = SyncHarness::new(cx, gw.clone());
    let wslc = h.wslc(cx);
    let snapshots = cx.read(|cx| cx.global::<AppServices>().tray_snapshots());
    assert_eq!(snapshots.try_recv().unwrap().wslc_entries.len(), 1);
    h.route(cx, Route::Settings);
    let queries = gw.full.load(Ordering::SeqCst);
    gw.running.store(false, Ordering::SeqCst);
    gw.emit_container("destroy");
    wait_until(cx, "container destroyed", |cx| {
        wslc.read_with(cx, |s, _| s.resources("sandbox").unwrap().is_empty())
    });
    assert!(snapshots.try_recv().unwrap().wslc_entries.is_empty());
    assert_eq!(gw.full.load(Ordering::SeqCst), queries);
    wslc.update(cx, |s, cx| s.request_resources("sandbox", None, cx));
    wait_until(cx, "equal refresh done", |cx| {
        !wslc.read_with(cx, |s, _| s.is_refreshing_resources("sandbox"))
    });
    assert!(snapshots.is_empty());
    let queries = gw.full.load(Ordering::SeqCst);
    gw.running.store(true, Ordering::SeqCst);
    gw.emit_container("start");
    wait_until(cx, "container started", |cx| {
        wslc.read_with(cx, |s, _| {
            s.resources("sandbox")
                .unwrap()
                .iter()
                .any(WslcResource::is_running)
        })
    });
    assert_eq!(snapshots.try_recv().unwrap().wslc_entries.len(), 1);
    gw.emit_container("stop");
    wait_until(cx, "container stopped", |cx| {
        wslc.read_with(cx, |s, _| {
            s.resources("sandbox")
                .unwrap()
                .iter()
                .all(|r| !r.is_running())
        })
    });
    assert!(snapshots.try_recv().unwrap().wslc_entries.is_empty());
    assert_eq!(gw.full.load(Ordering::SeqCst), queries);
    h.close(cx);
}

#[gpui_kit::test]
fn registry_index_refreshes_in_standby_without_resource_queries(cx: &mut TestAppContext) {
    let gw = Gateway::with_snapshot(WslcSnapshot::new(WslcEnvironment::Standby));
    let h = SyncHarness::new(cx, gw.clone());
    let wslc = h.wslc(cx);
    h.set_page(cx, WslcPage::Registries);
    wait_until(cx, "registries refreshed", |cx| {
        wslc.read_with(cx, |s, _| s.registries().len() == 1)
    });
    assert_eq!(gw.registries.load(Ordering::SeqCst), 1);
    assert_eq!(gw.full.load(Ordering::SeqCst), 0);
    assert_eq!(gw.images.load(Ordering::SeqCst), 0);
    assert_eq!(gw.events.load(Ordering::SeqCst), 0);
    h.close(cx);
}

#[gpui_kit::test]
fn cold_non_wslc_browsing_does_not_subscribe_and_hiding_releases_events_and_logs(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(gpui_kit::init);
    let dir = TestDir::new();
    let gw = Gateway::ready();
    let coordinator = install_coordinator(
        cx,
        &dir,
        ServiceSetup {
            wslc: gw.clone(),
            ..Default::default()
        },
    );
    let (handle, owner) = open_sync_window(cx, coordinator.clone());
    let sync = owner.read_with(cx, |o, _| o.sync.clone());
    cx.update_window(handle, |_, w, _| w.activate_window())
        .unwrap();
    wait_until(cx, "discovery", |_| {
        gw.discovery.load(Ordering::SeqCst) >= 1
    });
    for _ in 0..3 {
        cx.executor().advance_clock(Duration::from_millis(150));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(gw.full.load(Ordering::SeqCst), 0);
    assert_eq!(gw.events.load(Ordering::SeqCst), 0);
    coordinator
        .read_with(cx, |c, _| c.stores().navigation().clone())
        .update(cx, |nav, cx| nav.set_route(Route::Wslc, cx));
    wait_until(cx, "events started", |_| {
        gw.events.load(Ordering::SeqCst) == 1
    });
    cx.update_window(handle, |_, w, cx| {
        sync.update(cx, |s, cx| s.follow_logs("worker", 100, w, cx))
    })
    .unwrap()
    .unwrap();
    wait_until(cx, "logs started", |_| gw.logs.load(Ordering::SeqCst) == 1);
    cx.simulate_window_visibility_change(handle, WindowVisibility::Hidden);
    wait_until(cx, "hidden releases streams", |_| gw.streams_closed());
    let queries = gw.full.load(Ordering::SeqCst);
    cx.executor().advance_clock(Duration::from_secs(70));
    cx.run_until_parked();
    assert_eq!(gw.full.load(Ordering::SeqCst), queries);
    assert_eq!(gw.events.load(Ordering::SeqCst), 0);
    remove_window(cx, handle);
    drop(owner);
    drop(sync);
}
