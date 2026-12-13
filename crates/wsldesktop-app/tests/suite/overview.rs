use crate::support::{OtherWindow, UiFixture, UiFixtureOptions, lock_ui, wait_until};
use gpui_kit::{
    AppContext, ScrollDelta, TestAppContext, WindowOptions, point, px, size, test::TestWindowExt,
};
use std::{
    io::Read,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use wsldesktop_app::{features::tasks::worker::TaskJob, navigation::Route, services::AppServices};
use wsldesktop_core::{
    diagnostic::{CommandEngine, DiagnosticContext, LocalPrivacy},
    error::DomainResult,
    migration::WslVersion,
    ports::{
        DiskTelemetry, HostTelemetryPort, HostTelemetrySnapshot, TerminalTarget, WslDistro,
        WslEnvironment, WslSnapshot, WslcEnvironment, WslcResource, WslcSession, WslcSnapshot,
    },
    resource_lock::WslcResourceKind,
    settings::{AppSettings, LocalePreference},
    task::{TaskKind, TaskTarget},
    task_engine::TaskRequest,
    telemetry::{AppAutostartStatus, HostCpuSample, OverviewStatus, TelemetryRequest},
    test_support::FakeWslcGateway,
    wslc::WslcStreamRequest,
};

const WIN_SIZES: [(f32, f32); 2] = [(960., 620.), (1280., 800.)];
const LOCALES: [LocalePreference; 2] = [LocalePreference::En, LocalePreference::ZhCn];

#[derive(Default)]
struct Telemetry {
    samples: AtomicUsize,
    disks: Mutex<Vec<DiskTelemetry>>,
    requests: Mutex<Vec<TelemetryRequest>>,
}
impl HostTelemetryPort for Telemetry {
    fn sample(&self) -> DomainResult<HostTelemetrySnapshot> {
        self.snapshot(self.samples.load(Ordering::SeqCst) as u64)
    }
    fn sample_for(&self, request: &TelemetryRequest) -> DomainResult<HostTelemetrySnapshot> {
        self.requests.lock().unwrap().push(request.clone());
        self.snapshot(self.samples.fetch_add(1, Ordering::SeqCst) as u64)
    }
}
impl Telemetry {
    fn snapshot(&self, count: u64) -> DomainResult<HostTelemetrySnapshot> {
        let mut snap = HostTelemetrySnapshot::default();
        snap.memory_total_bytes = 16 * 1024 * 1024 * 1024;
        snap.memory_available_bytes = 8 * 1024 * 1024 * 1024;
        snap.disks = self.disks.lock().unwrap().clone();
        snap.cpu_sample = Some(HostCpuSample::new(
            1000 + count * 1000,
            500 + count * 500,
            Vec::new(),
        ));
        Ok(snap)
    }
}

struct OverviewHarness {
    ui: UiFixture,
    telemetry: Arc<Telemetry>,
    _guard: crate::support::UiGuard,
}

impl OverviewHarness {
    fn new(cx: &mut TestAppContext) -> Self {
        Self::with_window(
            cx,
            WslcSnapshot::default(),
            LocalePreference::En,
            (960., 620.),
        )
    }

    fn with_window(
        cx: &mut TestAppContext,
        snapshot: WslcSnapshot,
        locale: LocalePreference,
        (w, h): (f32, f32),
    ) -> Self {
        let guard = lock_ui();
        let telemetry = Arc::new(Telemetry::default());
        let wslc = Arc::new(FakeWslcGateway::default().with_snapshot(snapshot));
        let mut settings = AppSettings::default();
        settings.locale_preference = locale;
        let ui = UiFixture::open(
            cx,
            UiFixtureOptions {
                dimensions: size(w, h),
                settings,
                wslc,
                telemetry: telemetry.clone(),
                ..Default::default()
            },
        );
        cx.update_window(ui.handle, |_, win, _| win.activate_window())
            .unwrap();
        Self {
            ui,
            telemetry,
            _guard: guard,
        }
    }

    fn route(&self, cx: &mut TestAppContext, route: Route) {
        let nav = self
            .ui
            .coordinator
            .read_with(cx, |c, _| c.stores().navigation().clone());
        nav.update(cx, |nav, cx| nav.set_route(route, cx));
        cx.run_until_parked();
    }

    fn count(&self) -> usize {
        self.telemetry.samples.load(Ordering::SeqCst)
    }

    fn wait_next_sample(&self, cx: &mut TestAppContext) {
        let prev = self.count();
        cx.executor().advance_clock(Duration::from_secs(3));
        wait_until(cx, "next telemetry sample", |_| self.count() > prev);
    }

    fn wait_elem(&self, cx: &mut TestAppContext, id: &'static str, present: bool) {
        wait_until(cx, id, |cx| {
            let mut found = false;
            self.ui.inspect(cx, |w, _| found = w.try_find(id).is_some());
            found == present
        });
    }

    fn wait_label(&self, cx: &mut TestAppContext, id: &'static str, expected: &'static str) {
        wait_until(cx, id, |cx| {
            let mut ok = false;
            self.ui
                .inspect(cx, |w, _| ok = w.find(id).label() == Some(expected));
            ok
        });
    }

    fn ack_contains(&self, cx: &TestAppContext, name: &str) -> bool {
        self.ui.coordinator.read_with(cx, |c, cx| {
            c.stores()
                .settings()
                .read(cx)
                .preferences()
                .acknowledged_crash_logs
                .contains(name)
        })
    }
}

fn ready_sandbox() -> WslcSnapshot {
    let mut snap = WslcSnapshot::new(WslcEnvironment::Ready);
    let mut session = WslcSession::new("sandbox");
    session.is_active = true;
    snap.sessions.push(session);
    snap
}

#[gpui_kit::test]
fn overview_queries_active_resources_once_and_refreshes_only_on_request_or_app_changes(
    cx: &mut TestAppContext,
) {
    let h = OverviewHarness::with_window(cx, ready_sandbox(), LocalePreference::En, (960., 620.));
    wait_until(cx, "initial overview resources", |cx| {
        let wslc =
            h.ui.coordinator
                .read_with(cx, |c, _| c.stores().wslc().clone());
        h.ui.wslc.resources().calls().len() == 2
            && !wslc.read_with(cx, |s, _| s.is_refreshing_resources("sandbox"))
    });
    for _ in 0..10 {
        cx.executor().advance_clock(Duration::from_secs(3));
        cx.run_until_parked();
    }
    wait_until(cx, "periodic overview refreshes settled", |cx| {
        let (wsl, wslc) = h.ui.coordinator.read_with(cx, |c, _| {
            (c.stores().wsl().clone(), c.stores().wslc().clone())
        });
        !wsl.read_with(cx, |s, _| s.is_refreshing())
            && !wslc.read_with(cx, |s, _| s.is_refreshing_resources("sandbox"))
    });
    assert_eq!(h.ui.wslc.resources().calls().len(), 2);
    assert!(h.ui.wslc.stats().calls().is_empty());
    assert!(h.ui.wslc.streams().calls().is_empty());
    h.ui.wait_for_button(cx, "refresh");
    h.ui.click(cx, "refresh");
    wait_until(cx, "manual refresh", |_| {
        h.ui.wslc.resources().calls().len() == 4
    });
    h.ui.coordinator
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
    wait_until(cx, "task refresh", |_| {
        h.ui.wslc.resources().calls().len() > 4
    });
    assert!(h.ui.wslc.stats().calls().is_empty());
    assert!(h.ui.wslc.streams().calls().is_empty());
    h.ui.close(cx);
}

#[gpui_kit::test]
fn overview_limits_p1_banners_and_hides_all_wslc_elements_without_overlapping_cards(
    cx: &mut TestAppContext,
) {
    for locale in LOCALES {
        for dims in WIN_SIZES {
            let h = OverviewHarness::with_window(cx, WslcSnapshot::default(), locale, dims);
            wait_until(cx, "first sample", |_| h.count() > 0);
            *h.telemetry.disks.lock().unwrap() = ["C:\\", "D:\\", "E:\\"]
                .into_iter()
                .map(|root| {
                    let mut d = DiskTelemetry::default();
                    d.root = root.into();
                    d.free_bytes = 1024 * 1024 * 1024;
                    d.total_bytes = 100 * 1024 * 1024 * 1024;
                    d
                })
                .collect();
            h.wait_next_sample(cx);
            h.wait_elem(cx, "overview-p1-disk-C:\\", true);
            h.ui.inspect(cx, |w, cx| {
                assert!(
                    w.find("overview-p1-disk-C:\\").bounds().bottom()
                        <= w.find("overview-p1-disk-D:\\").bounds().top()
                );
                assert!(w.try_find("overview-p1-disk-E:\\").is_none());
                assert!(w.try_find("overview-more-warnings").is_some());
                let (host, wsl) = (
                    w.find("overview-host-card").bounds(),
                    w.find("overview-wsl-card").bounds(),
                );
                assert!(host.right() <= wsl.left());
                assert!(
                    host.size.width > px(0.) && (host.size.width - wsl.size.width).abs() < px(1.)
                );
                assert!(w.try_find("overview-wslc-promo").is_some());
                w.click("overview-more-warnings", cx);
                w.render_frame(cx);
                assert!(
                    w.try_find("overview-warning-dismiss-expanded-disk-E:\\")
                        .is_some()
                );
                w.click("overview-warning-dismiss-expanded-disk-E:\\", cx);
            });
            cx.run_until_parked();
            h.ui.inspect(cx, |w, _| {
                assert!(w.try_find("overview-more-warnings").is_none())
            });
            let settings =
                h.ui.coordinator
                    .read_with(cx, |c, _| c.stores().settings().clone());
            settings.update(cx, |s, cx| {
                let mut prefs = s.preferences().clone();
                prefs.hide_wslc_nav = true;
                s.set_preferences(prefs, cx);
            });
            cx.run_until_parked();
            h.ui.inspect(cx, |w, _| {
                for id in [
                    "overview-wslc-promo",
                    "overview-wslc-card",
                    "overview-containers",
                    "overview-pull",
                    "nav-containers",
                    "wslc-engine-tag",
                    "status-wslc-count",
                    "status-session",
                ] {
                    assert!(
                        w.try_find(id).is_none(),
                        "WSLC element {id} remained visible"
                    );
                }
            });
            h.ui.close(cx);
        }
    }
}

#[gpui_kit::test]
fn overview_telemetry_stops_on_navigation_focus_loss_and_window_destruction(
    cx: &mut TestAppContext,
) {
    let h = OverviewHarness::new(cx);
    wait_until(cx, "initial sample", |_| h.count() > 0);
    h.wait_next_sample(cx);
    h.route(cx, Route::Settings);
    let stopped = h.count();
    cx.executor().advance_clock(Duration::from_secs(9));
    cx.run_until_parked();
    assert_eq!(h.count(), stopped);
    h.route(cx, Route::Overview);
    wait_until(cx, "resumed sample", |_| h.count() > stopped);
    let (other, _) = cx.update(|cx| {
        gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
            cx.new(|_| OtherWindow)
        })
        .unwrap()
    });
    cx.update_window(other, |_, w, _| w.activate_window())
        .unwrap();
    cx.run_until_parked();
    let stopped = h.count();
    cx.executor().advance_clock(Duration::from_secs(9));
    cx.run_until_parked();
    assert_eq!(h.count(), stopped);
    cx.update_window(h.ui.handle, |_, w, _| w.activate_window())
        .unwrap();
    wait_until(cx, "refocused sample", |_| h.count() > stopped);
    h.ui.close(cx);
    let stopped = h.count();
    cx.executor().advance_clock(Duration::from_secs(9));
    cx.run_until_parked();
    assert_eq!(h.count(), stopped);
    cx.update_window(other, |_, w, _| w.remove_window())
        .unwrap();
}

#[gpui_kit::test]
fn overview_shows_memory_immediately_and_waits_one_tick_for_cpu(cx: &mut TestAppContext) {
    let h = OverviewHarness::new(cx);
    h.wait_label(cx, "overview-host-memory", "8.0 GiB / 16.0 GiB");
    h.ui.inspect(cx, |w, _| {
        assert_eq!(w.find("overview-host-cpu").label(), Some("—"));
        assert_eq!(
            w.find("overview-host-memory").label(),
            Some("8.0 GiB / 16.0 GiB")
        );
    });
    cx.executor().advance_clock(Duration::from_secs(3));
    h.wait_label(cx, "overview-host-cpu", "50.0%");
    h.ui.inspect(cx, |w, _| {
        assert_eq!(w.find("overview-host-cpu").label(), Some("50.0%"))
    });
    h.ui.close(cx);
}

#[gpui_kit::test]
fn overview_acknowledges_crash_notifications_and_still_reports_new_crashes(
    cx: &mut TestAppContext,
) {
    let h = OverviewHarness::new(cx);
    wait_until(cx, "first sample", |_| h.count() > 0);
    h.ui.host.overview().set_response(
        OverviewStatus::default()
            .with_autostart(AppAutostartStatus::Disabled)
            .with_crash_logs(["crash-100.log".into(), "crash-200.log".into()]),
    );
    cx.executor().advance_clock(Duration::from_secs(3));
    h.wait_elem(cx, "overview-p1-crash", true);
    h.ui.inspect(cx, |w, cx| {
        assert!(w.try_find("overview-p1-startup-disabled").is_some());
        w.click("overview-warning-dismiss-crash", cx);
    });
    cx.run_until_parked();
    assert!(h.ack_contains(cx, "crash-100.log"));
    h.ui.inspect(cx, |w, _| {
        assert!(w.try_find("overview-p1-crash").is_none())
    });
    h.ui.host.overview().set_response(
        OverviewStatus::default()
            .with_autostart(AppAutostartStatus::Enabled)
            .with_crash_logs(["crash-100.log".into(), "crash-300.log".into()]),
    );
    cx.executor().advance_clock(Duration::from_secs(3));
    wait_until(cx, "new crash banner", |cx| {
        let mut ready = false;
        h.ui.inspect(cx, |w, _| {
            ready = w.try_find("overview-p1-crash").is_some()
                && w.try_find("overview-p1-startup-disabled").is_none();
        });
        ready
    });
    assert!(!h.ack_contains(cx, "crash-300.log"));
    h.ui.close(cx);
}

#[gpui_kit::test]
fn crash_export_requires_privacy_confirmation_and_acknowledges_only_a_written_archive(
    cx: &mut TestAppContext,
) {
    for locale in LOCALES {
        for dims in WIN_SIZES {
            let mut standby = WslcSnapshot::new(WslcEnvironment::Standby);
            standby.version = Some("3.0.5".into());
            standby.sessions.push(WslcSession::new("wslc-cli-alice"));
            let h = OverviewHarness::with_window(cx, standby, locale, dims);
            let mut distro = WslDistro::new("Ubuntu", WslVersion::Wsl2);
            distro.base_path = Some("C:\\Users\\alice\\Ubuntu".into());
            distro.flags = 8;
            distro.registry_id = Some("registered-fixture".into());
            let mut discovery = WslSnapshot::default();
            discovery.environment = WslEnvironment::Ready;
            discovery.version = Some("3.0.5".into());
            discovery.distros.push(distro);
            h.ui.wsl.discovery().set_response(discovery);
            h.ui.wslc
                .diagnostic_info()
                .set_response(Some(serde_json::json!({
                    "username": "alice", "host": "workstation",
                    "password": "sample-password", "message": "Bearer sample-token"
                })));
            wait_until(cx, "first sample", |_| h.count() > 0);
            h.ui.host.overview().set_response(
                OverviewStatus::default()
                    .with_autostart(AppAutostartStatus::Enabled)
                    .with_crash_logs(["crash-100.log".into()]),
            );
            let output = h.ui.dir.path().join("diagnostics.zip");
            let logs = h.ui.dir.path().join("logs");
            std::fs::create_dir_all(&logs).unwrap();
            std::fs::write(
                logs.join("app-old.log"),
                "Command completed context=DiagnosticContext { stdout: \"private-application-payload\" }\n",
            )
            .unwrap();
            std::fs::write(
                logs.join("crash-100.log"),
                "DiagnosticContext { stdout: \"private-guest-configuration\" }\n",
            )
            .unwrap();
            let commands = cx.read(|cx| cx.global::<AppServices>().command_log().clone());
            let previous = std::mem::take(&mut *commands.lock().unwrap());
            for (engine, args, payload) in [
                (
                    CommandEngine::Wsl,
                    vec!["-d", "Ubuntu", "--", "sh", "-c", "cat /etc/wsl.conf"],
                    "private-guest-configuration",
                ),
                (
                    CommandEngine::Wslc,
                    vec!["--session", "sandbox", "logs", "-f", "container"],
                    "private-application-payload",
                ),
            ] {
                let mut log = commands.lock().unwrap();
                let id = log.allocate_id();
                log.push(
                    DiagnosticContext::new(id, engine, "engine.exe", args)
                        .with_output(payload, "")
                        .with_exit_code(0),
                );
            }
            h.ui.host.file_picks().set_response(Some(output.clone()));
            h.ui.host.privacy().set_response(LocalPrivacy::new(
                "alice",
                "workstation",
                "S-1-5-21-123",
            ));
            cx.executor().advance_clock(Duration::from_secs(3));
            h.wait_elem(cx, "overview-p1-crash", true);
            h.ui.inspect(cx, |w, cx| {
                for _ in 0..48 {
                    if w.find("overview-warning-open-crash").focused() == Some(true) {
                        break;
                    }
                    w.press("tab", cx);
                }
                assert_eq!(w.find("overview-warning-open-crash").focused(), Some(true));
                w.press("enter", cx);
                w.render_frame(cx);
                assert!(w.try_find("diagnostic-export-preview").is_some());
                assert!(w.try_find("diagnostic-export-anonymize").is_some());
                let (preview, privacy, confirm) = (
                    w.find("diagnostic-export-preview").bounds(),
                    w.find("diagnostic-export-anonymize").bounds(),
                    w.find("diagnostic-export-confirm").bounds(),
                );
                assert!(privacy.left() >= preview.left() && privacy.right() <= preview.right());
                assert!(privacy.bottom() <= confirm.top());
                assert!(confirm.bottom() <= px(dims.1) && confirm.size.width > px(0.));
                assert_eq!(w.find("diagnostic-export-anonymize").checked(), Some(true));
                w.press("escape", cx);
            });
            cx.executor().advance_clock(Duration::from_millis(500));
            cx.run_until_parked();
            h.ui.inspect(cx, |w, _| {
                assert_eq!(w.find("overview-warning-open-crash").focused(), Some(true))
            });
            assert!(h.ui.host.file_picks().calls().is_empty());
            assert!(!output.exists());
            h.ui.host.file_picks().set_response(Some(
                h.ui.dir.path().join("missing").join("diagnostics.zip"),
            ));
            h.ui.inspect(cx, |w, cx| {
                assert!(w.try_find("overview-p1-crash").is_some());
                w.click("overview-warning-open-crash", cx);
                w.render_frame(cx);
                w.press("enter", cx);
            });
            h.wait_elem(cx, "diagnostic-export-error", true);
            assert!(!h.ack_contains(cx, "crash-100.log"));
            assert!(!output.exists());
            h.ui.host.file_picks().set_response(Some(output.clone()));
            h.ui.click(cx, "diagnostic-export-confirm");
            h.wait_elem(cx, "overview-p1-crash", false);
            let raw = std::fs::read(&output).unwrap();
            assert!(raw.starts_with(b"PK"));
            let mut archive = zip::ZipArchive::new(std::io::Cursor::new(raw)).unwrap();
            let (mut total, mut summary) = (0, None);
            for idx in 0..archive.len() {
                let mut entry = archive.by_index(idx).unwrap();
                let name = entry.name().unwrap().into_owned();
                let mut bytes = Vec::new();
                entry.read_to_end(&mut bytes).unwrap();
                total += bytes.len();
                let text = std::str::from_utf8(&bytes).unwrap();
                for secret in [
                    "alice",
                    "workstation",
                    "sample-password",
                    "sample-token",
                    "private-guest-configuration",
                    "private-application-payload",
                ] {
                    assert!(!text.contains(secret), "{name} contains {secret}");
                }
                if name == "system-summary.json" {
                    summary = Some(serde_json::from_slice::<serde_json::Value>(&bytes).unwrap());
                }
            }
            assert!(total <= 25 * 1024 * 1024);
            let summary = summary.unwrap();
            assert_eq!(summary["wsl"]["distros"][0]["flags"], 8);
            assert_eq!(summary["wslc_system_info"]["password"], "<REDACTED>");
            assert!(!h.ui.wslc.diagnostic_info().calls().is_empty());
            assert!(h.ui.wsl.actions().calls().is_empty());
            assert!(h.ui.wslc.actions().calls().is_empty());
            assert!(h.ui.host.elevations().calls().is_empty());
            assert!(h.ui.host.guest_config_copies().calls().is_empty());
            assert!(h.ui.wsl.distro_config_loads().calls().is_empty());
            assert!(h.ui.wslc.resources().calls().is_empty());
            assert!(h.ui.wslc.streams().calls().is_empty());
            *commands.lock().unwrap() = previous;
            h.ui.close(cx);
        }
    }
}

#[gpui_kit::test]
fn overview_treats_inaccessible_administrator_sessions_as_standby_and_excludes_their_processes(
    cx: &mut TestAppContext,
) {
    let mut snap = WslcSnapshot::new(WslcEnvironment::Standby);
    let mut session = WslcSession::new("wslc-cli-admin-user");
    session.is_active = true;
    session.is_accessible = false;
    snap.sessions.push(session);
    let h = OverviewHarness::with_window(cx, snap, LocalePreference::En, (960., 620.));
    wait_until(cx, "wslc session loaded", |cx| {
        let wslc =
            h.ui.coordinator
                .read_with(cx, |c, _| c.stores().wslc().clone());
        wslc.read_with(cx, |s, _| !s.snapshot().sessions.is_empty())
    });
    h.wait_next_sample(cx);
    assert!(
        h.telemetry
            .requests
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .active_wslc_sessions()
            .is_empty()
    );
    assert!(h.ui.wslc.resources().calls().is_empty());
    assert!(h.ui.wslc.stats().calls().is_empty());
    assert!(h.ui.wslc.streams().calls().is_empty());
    h.ui.inspect(cx, |w, _| {
        assert!(w.try_find("overview-wslc-guidance").is_some());
        assert!(w.try_find("overview-wslc-promo").is_none());
    });
    h.ui.close(cx);
}

#[gpui_kit::test]
fn overview_bounds_featured_lists_and_opens_the_selected_container(cx: &mut TestAppContext) {
    let h = OverviewHarness::with_window(cx, ready_sandbox(), LocalePreference::En, (960., 620.));
    let mut wsl = WslSnapshot::default();
    wsl.environment = WslEnvironment::Ready;
    wsl.distros = (0..8)
        .map(|ix| {
            let mut d = WslDistro::new(format!("Distro-{ix}"), WslVersion::Wsl2);
            d.is_default = ix == 0;
            d
        })
        .collect();
    h.ui.wsl.discovery().set_response(wsl);
    let containers = (0..8)
        .map(|ix| {
            let mut props = serde_json::Map::new();
            props.insert("State".into(), "running".into());
            WslcResource::new(
                "sandbox",
                WslcResourceKind::Container,
                format!("c{ix}"),
                format!("Container-{ix}"),
            )
            .with_properties(props)
        })
        .collect();
    h.ui.wslc.resources().set_response(containers);
    let stores = h.ui.coordinator.read_with(cx, |c, _| c.stores().clone());
    wait_until(cx, "wslc session ready", |cx| {
        stores
            .wslc()
            .read_with(cx, |s, _| !s.snapshot().sessions.is_empty())
    });
    stores.wsl().update(cx, |s, cx| s.request_refresh(cx));
    stores.wslc().update(cx, |s, cx| {
        s.request_resources("sandbox", Some(WslcResourceKind::Container), cx)
    });
    wait_until(cx, "distros and containers loaded", |cx| {
        stores
            .wsl()
            .read_with(cx, |s, _| s.snapshot().distros.len() == 8)
            && stores.wslc().read_with(cx, |s, _| {
                s.resources("sandbox").is_some_and(|r| r.len() == 8)
            })
    });
    for ix in 0..4 {
        h.ui.coordinator
            .update(cx, |c, cx| {
                c.submit(
                    TaskRequest::new(
                        TaskKind::WslExport,
                        TaskTarget::WslDistro(format!("Distro-{ix}")),
                    ),
                    TaskJob::new(|_| Ok(())),
                    cx,
                )
            })
            .unwrap();
    }
    wait_until(cx, "4 tasks", |cx| {
        stores.tasks().read_with(cx, |s, _| s.records().len() == 4)
    });
    h.ui.inspect(cx, |w, cx| {
        assert!(w.try_find("overview-distro-Distro-4").is_some());
        assert!(w.try_find("overview-distro-Distro-5").is_none());
        assert!(w.try_find("overview-container-sandbox:c4").is_some());
        assert!(w.try_find("overview-container-sandbox:c5").is_none());
        assert!(w.try_find(("overview-task", 1u64)).is_none());
        for id in 2..=4u64 {
            assert!(w.try_find(("overview-task", id)).is_some());
        }
        let (host, wsl, wslc) = (
            w.find("overview-host-card").bounds(),
            w.find("overview-wsl-card").bounds(),
            w.find("overview-wslc-card").bounds(),
        );
        assert!(host.right() <= wsl.left() && wsl.right() <= wslc.left());
        w.scroll(
            "overview-view",
            ScrollDelta::Pixels(point(px(0.), px(-200.))),
            cx,
        );
        w.render_frame(cx);
        let (target, viewport) = (
            w.find("overview-container-sandbox:c3").bounds(),
            w.find("overview-view").bounds(),
        );
        assert!(target.top() >= viewport.top() && target.bottom() <= viewport.bottom());
        w.click("overview-container-sandbox:c3", cx);
    });
    cx.run_until_parked();
    assert_eq!(
        stores
            .navigation()
            .read_with(cx, |s, _| s.snapshot().container.clone()),
        Some("c3".into())
    );
    wait_until(cx, "container logs stream", |_| {
        h.ui.wslc.streams().calls().iter().any(|(_, req)| {
            matches!(req, WslcStreamRequest::Logs { container, .. } if container == "c3")
        })
    });
    assert_eq!(
        stores
            .navigation()
            .read_with(cx, |s, _| s.snapshot().container.clone()),
        Some("c3".into())
    );
    h.ui.close(cx);
}

#[gpui_kit::test]
fn overview_default_managed_terminal_is_keyboard_accessible_in_active_layouts(
    cx: &mut TestAppContext,
) {
    for locale in LOCALES {
        for dims in WIN_SIZES {
            let h = OverviewHarness::with_window(cx, ready_sandbox(), locale, dims);
            let mut distro = WslDistro::new("docker-desktop", WslVersion::Wsl2);
            distro.is_default = true;
            distro.is_managed = true;
            let mut wsl = WslSnapshot::default();
            wsl.environment = WslEnvironment::Ready;
            wsl.distros.push(distro);
            h.ui.wsl.discovery().set_response(wsl);
            let stores = h.ui.coordinator.read_with(cx, |c, _| c.stores().clone());
            stores.wsl().update(cx, |s, cx| s.request_refresh(cx));
            wait_until(cx, "wsl and wslc ready", |cx| {
                stores
                    .wsl()
                    .read_with(cx, |s, _| !s.snapshot().distros.is_empty())
                    && stores
                        .wslc()
                        .read_with(cx, |s, _| !s.snapshot().sessions.is_empty())
            });
            h.ui.inspect(cx, |w, cx| {
                let viewport = w.find("overview-view").bounds();
                let cards = [
                    "overview-host-card",
                    "overview-wsl-card",
                    "overview-wslc-card",
                ]
                .map(|id| w.find(id).bounds());
                for card in cards {
                    assert!(card.size.width > px(0.) && card.size.height > px(0.));
                    assert!(card.left() >= viewport.left() && card.right() <= viewport.right());
                    assert!(card.top() >= viewport.top() && card.bottom() <= viewport.bottom());
                }
                assert!(cards[0].right() <= cards[1].left() && cards[1].right() <= cards[2].left());
                for _ in 0..32 {
                    if w.find("overview-terminal").focused() == Some(true) {
                        break;
                    }
                    w.press("tab", cx);
                }
                assert_eq!(w.find("overview-terminal").focused(), Some(true));
                w.press("enter", cx);
            });
            wait_until(cx, "terminal launched", |_| {
                !h.ui.host.terminals().calls().is_empty()
            });
            assert_eq!(
                h.ui.host.terminals().calls()[0].0,
                TerminalTarget::WslDistro("docker-desktop".into())
            );
            h.ui.close(cx);
        }
    }
}
