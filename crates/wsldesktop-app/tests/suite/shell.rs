use crate::support::{
    ServiceSetup, TestDir, UiFixture, contained, install_coordinator, lock_ui, separate, wait_app,
    window_options,
};
use gpui_kit::{
    AppContext, ClipboardItem, ElementId, Modifiers, MouseButton, MouseDownEvent, Pixels,
    PlatformInput, Role, ScrollDelta, TestAppContext, VisualTestContext, Window,
    component::{ActiveTheme, WindowExt},
    point, px, size,
    test::{TestQueryExt, TestWindowExt},
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};
use wsldesktop_app::{
    MainWindowView,
    coordinator::{AppStores, CoordinatorEvent},
    features::{
        settings::{AppSettingsStore, UpdateCheckState},
        tasks::worker::{TaskJob, TaskReporter},
    },
    navigation::{Route, WslcPage},
    refresh::RefreshEpoch,
    services::{AppServices, EffectiveLocale, TraySnapshot},
};
use wsldesktop_core::{
    app_data_dir::AppDataSource,
    configuration::{
        ConfigBackup, ConfigBackupId, ConfigDraft, ConfigFormat, ConfigSnapshot, HostConfigKind,
        WslcSetting, WslcSettingsDocument,
    },
    diagnostic::{
        CommandEngine, CommandId, CommandOrigin, DiagnosticContext, LocalPrivacy, LogLevel,
    },
    error::{DomainError, DomainResult, ErrorKind},
    log_ring::CommandLogRing,
    migration::WslVersion,
    persistence::JsonStore,
    ports::{
        CancellationToken, DistroState, FilePickerRequest, ReleaseInfo, TerminalTarget, WslAction,
        WslDistro, WslEnvironment, WslSnapshot, WslcAction, WslcEnvironment, WslcGateway,
        WslcResource, WslcSession, WslcSnapshot,
    },
    resource_lock::{ResourceLock, ResourceLockGuard, WslcResourceKind},
    settings::{AppSettings, LocalePreference, TerminalProfile, ThemePreference},
    task::{
        TaskHistory, TaskId, TaskKind, TaskOutcome, TaskProgress, TaskRecord, TaskState, TaskTarget,
    },
    task_engine::TaskRequest,
    test_support::*,
    wsl_config::WslConfigDocument,
    wslc::{ImageTransfer, credentials::RegistryCredential, resources::ImageSearchResult},
};

const SIZES: [(f32, f32); 2] = [(960., 620.), (1280., 800.)];
const LOCALES: [LocalePreference; 2] = [LocalePreference::En, LocalePreference::ZhCn];
const ROUNDTRIP: [LocalePreference; 4] = [
    LocalePreference::ZhCn,
    LocalePreference::En,
    LocalePreference::ZhCn,
    LocalePreference::En,
];
const CONFIG_TOOLBAR: &[&str] = &[
    "config-form",
    "config-source",
    "config-reload",
    "config-external",
    "config-backups",
    "config-save",
];
const STATUS_BAR: &[&str] = &["status-counts", "status-session", "status-task", "refresh"];
const TITLE_BAR: &[&str] = &[
    "brand",
    "toggle-sidebar",
    "engine-tags",
    "active-tasks",
    "toggle-theme",
];

fn loc<'a>(locale: LocalePreference, en: &'a str, zh: &'a str) -> &'a str {
    if locale == LocalePreference::En {
        en
    } else {
        zh
    }
}
fn fixture(cx: &mut TestAppContext) -> UiFixture {
    UiFixture::new(cx, LocalePreference::En, 960., 620., TaskHistory::default())
}
fn fixture_lg(cx: &mut TestAppContext) -> UiFixture {
    UiFixture::new(
        cx,
        LocalePreference::En,
        1280.,
        800.,
        TaskHistory::default(),
    )
}
fn fixture_at(cx: &mut TestAppContext, locale: LocalePreference, (w, h): (f32, f32)) -> UiFixture {
    UiFixture::new(cx, locale, w, h, TaskHistory::default())
}
fn fixture_wslc(
    cx: &mut TestAppContext,
    locale: LocalePreference,
    (w, h): (f32, f32),
    history: TaskHistory,
    gateway: Arc<FakeWslcGateway>,
) -> UiFixture {
    UiFixture::with_wslc(cx, locale, size(w, h), history, gateway.clone(), gateway)
}
fn stores(f: &UiFixture, cx: &TestAppContext) -> AppStores {
    f.coordinator.read_with(cx, |c, _| c.stores().clone())
}
fn is_dirty(f: &UiFixture, cx: &TestAppContext) -> bool {
    f.view.read_with(cx, |v, _| v.has_unsaved_changes())
}
fn wait_clean(f: &UiFixture, cx: &mut TestAppContext, desc: &str) {
    f.wait_until(cx, desc, |cx| !is_dirty(f, cx));
}
fn snap(format: ConfigFormat, content: &str) -> ConfigSnapshot {
    ConfigSnapshot::from_bytes(format, Some(content.as_bytes().to_vec())).unwrap()
}
fn open_host_config(
    f: &UiFixture,
    cx: &mut TestAppContext,
    format: ConfigFormat,
    content: &str,
    tab: &'static str,
    wait_id: &'static str,
) {
    f.set_host_config(format, content);
    f.click(cx, "nav-settings");
    f.click(cx, tab);
    f.wait_for(cx, wait_id);
}
fn open_wslconfig(f: &UiFixture, cx: &mut TestAppContext, content: &str) {
    open_host_config(
        f,
        cx,
        ConfigFormat::WslConfig,
        content,
        "settings-wslconfig-tab",
        "config-wslconfig-wsl2.memory-input",
    );
}
fn open_wslc_settings(f: &UiFixture, cx: &mut TestAppContext, content: &str) {
    open_host_config(
        f,
        cx,
        ConfigFormat::WslcSettings,
        content,
        "settings-wslc-tab",
        "config-wslc-session.cpuCount-input",
    );
}
fn open_distro_config(f: &UiFixture, cx: &mut TestAppContext, row_id: &'static str) {
    f.click(cx, "nav-wsl");
    f.wait_for(cx, row_id);
    f.click(cx, row_id);
    f.click(cx, "distro-config-tab");
}
fn edit_source(f: &UiFixture, cx: &mut TestAppContext, text: &str) {
    f.click(cx, "config-source");
    f.type_into(cx, "config-source-editor", text);
}
fn assert_source_eq(f: &UiFixture, cx: &mut TestAppContext, label: &str, expected: &str) {
    f.inspect(cx, |w, _| {
        assert_eq!(
            w.within("config-source-editor")
                .find_by_label(label)
                .value(),
            Some(expected)
        );
    });
}
fn wait_source_eq(f: &UiFixture, cx: &mut TestAppContext, expected: &str, desc: &str) {
    f.wait_until(cx, desc, |cx| {
        let mut matched = false;
        f.inspect(cx, |w, _| {
            matched = w
                .within("config-source-editor")
                .find_by_label("Source")
                .value()
                == Some(expected);
        });
        matched
    });
}
fn assert_visible(f: &UiFixture, cx: &mut TestAppContext, id: &'static str) {
    f.inspect(cx, |w, _| assert!(w.find(id).visible(), "{id}"));
}
fn assert_absent(f: &UiFixture, cx: &mut TestAppContext, id: &'static str) {
    f.inspect(cx, |w, _| assert!(w.try_find(id).is_none(), "{id}"));
}
fn assert_label(f: &UiFixture, cx: &mut TestAppContext, id: &'static str, expected: &str) {
    f.inspect(cx, |w, _| {
        assert_eq!(w.find(id).label(), Some(expected), "{id}")
    });
}
fn assert_value(f: &UiFixture, cx: &mut TestAppContext, id: &'static str, expected: &str) {
    f.inspect(cx, |w, _| {
        assert_eq!(w.find(id).value(), Some(expected), "{id}")
    });
}
fn assert_disabled(f: &UiFixture, cx: &mut TestAppContext, id: &'static str, expected: bool) {
    f.inspect(cx, |w, _| {
        assert_eq!(w.find(id).disabled() == Some(true), expected, "{id}")
    });
}
fn assert_contained(
    f: &UiFixture,
    cx: &mut TestAppContext,
    parent: &'static str,
    children: &[&'static str],
) {
    f.inspect(cx, |w, _| contained(w, parent, children));
}
fn assert_contained_separate(window: &Window, parent: &'static str, children: &[&'static str]) {
    contained(window, parent, children);
    separate(window, children);
}
fn wsl_snapshot(distros: Vec<WslDistro>) -> WslSnapshot {
    let mut snapshot = WslSnapshot::default();
    snapshot.environment = WslEnvironment::Ready;
    snapshot.version = Some("3.0.5".into());
    snapshot.distros = distros;
    snapshot
}
fn distro(name: &str, state: DistroState, id: &str, base: PathBuf) -> WslDistro {
    let mut d = WslDistro::new(name, WslVersion::Wsl2);
    d.state = state;
    d.registry_id = Some(id.into());
    d.base_path = Some(base);
    d
}
fn setup_default_ubuntu(f: &UiFixture, cx: &mut TestAppContext, state: DistroState) {
    let mut snapshot = WslSnapshot::default();
    snapshot.environment = WslEnvironment::Ready;
    let mut ubuntu = WslDistro::new("Ubuntu", WslVersion::Wsl2);
    ubuntu.state = state;
    ubuntu.is_default = true;
    ubuntu.registry_id = Some("{ubuntu-guid}".into());
    snapshot.distros.push(ubuntu);
    f.wsl.discovery().set_response(snapshot);
    let s = stores(f, cx);
    refresh_wsl(f, cx);
    f.wait_until(cx, "Ubuntu discovered", |cx| {
        s.wsl()
            .read_with(cx, |s, _| !s.snapshot().distros.is_empty())
    });
}
fn wslc_snapshot(env: WslcEnvironment, sessions: Vec<WslcSession>) -> WslcSnapshot {
    let mut snapshot = WslcSnapshot::new(env);
    snapshot.version = Some("3.0.5".into());
    snapshot.sessions = sessions;
    snapshot
}
fn active_session(name: &str, runtime_id: Option<u64>) -> WslcSession {
    let mut s = WslcSession::new(name);
    s.is_active = true;
    s.runtime_id = runtime_id;
    s.creator_pid = runtime_id.map(|_| 1001);
    s
}
fn failed_record(id: u64, error: DomainError) -> TaskRecord {
    let mut r = TaskRecord::new(
        TaskId::new(id),
        TaskKind::WslExport,
        TaskTarget::WslDistro("Ubuntu".into()),
    );
    r.state = TaskState::Failed;
    r.error = Some(error);
    r
}
fn submit_job(
    f: &UiFixture,
    cx: &mut TestAppContext,
    request: TaskRequest,
    run: impl FnOnce(TaskReporter) -> DomainResult<()> + Send + 'static,
) -> TaskId {
    f.coordinator.update(cx, |c, cx| {
        c.submit(request, TaskJob::new(run), cx).unwrap()
    })
}
fn refresh_wsl(f: &UiFixture, cx: &mut TestAppContext) {
    stores(f, cx)
        .wsl()
        .update(cx, |s, cx| s.request_refresh(cx));
}
fn refresh_wslc(f: &UiFixture, cx: &mut TestAppContext) {
    stores(f, cx)
        .wslc()
        .update(cx, |s, cx| s.request_refresh(cx));
}
fn wait_wslc_session(f: &UiFixture, cx: &mut TestAppContext) {
    let s = stores(f, cx);
    f.wait_until(cx, "wslc session discovered", |cx| {
        !s.wslc()
            .read_with(cx, |s, _| s.snapshot().sessions.is_empty())
    });
}
fn wait_wsl_install_path_ready(f: &UiFixture, cx: &mut TestAppContext) {
    f.wsl.discovery().set_response(wsl_snapshot(vec![]));
    let s = stores(f, cx);
    refresh_wsl(f, cx);
    f.wait_until(cx, "supported WSL version", |cx| {
        s.wsl()
            .read_with(cx, |s, _| s.capabilities().has_install_path_config())
    });
}
fn wait_task_state(f: &UiFixture, cx: &mut TestAppContext, kind: TaskKind, state: TaskState) {
    let s = stores(f, cx);
    f.wait_until(cx, "task state", |cx| {
        s.tasks().read_with(cx, |t, _| {
            t.records()
                .iter()
                .any(|r| r.kind == kind && r.state == state)
        })
    });
}
fn wait_task_id(f: &UiFixture, cx: &mut TestAppContext, id: TaskId, state: TaskState) {
    let s = stores(f, cx);
    f.wait_until(cx, "task id state", |cx| {
        s.tasks().read_with(cx, |t, _| {
            t.records().iter().any(|r| r.id == id && r.state == state)
        })
    });
}
fn wait_config_write_done(f: &UiFixture, cx: &mut TestAppContext, desc: &str) {
    let s = stores(f, cx);
    f.wait_until(cx, desc, |cx| {
        s.tasks().read_with(cx, |t, _| {
            !t.is_quit_blocked()
                && t.records()
                    .iter()
                    .any(|r| r.kind == TaskKind::ConfigWrite && r.state == TaskState::Succeeded)
        })
    });
}
fn request_close(f: &UiFixture, cx: &mut TestAppContext) -> bool {
    let mut closed = false;
    f.inspect(cx, |w, cx| {
        closed = f.view.update(cx, |v, cx| v.request_close(w, cx))
    });
    cx.run_until_parked();
    closed
}
fn acquire_lock<const N: usize>(
    cx: &mut TestAppContext,
    id: u64,
    kind: TaskKind,
    locks: [ResourceLock; N],
) -> ResourceLockGuard {
    cx.update(|cx| {
        cx.global::<AppServices>()
            .locks()
            .try_acquire(TaskId::new(id), kind, locks)
            .unwrap()
    })
}
fn sidebar_width(f: &UiFixture, cx: &mut TestAppContext) -> Pixels {
    let mut width = px(0.);
    f.inspect(cx, |w, _| {
        width = w.find("sidebar-region").bounds().size.width
    });
    width
}
fn wait_restart_cleared(f: &UiFixture, cx: &mut TestAppContext, desc: &str) {
    f.wait_until(cx, desc, |cx| {
        let mut cleared = false;
        f.inspect(cx, |w, _| {
            cleared = w.try_find("config-restart-banner").is_none()
        });
        cleared
    });
}
fn confirm_save(f: &UiFixture, cx: &mut TestAppContext, confirm_id: &'static str, desc: &str) {
    f.click(cx, "config-save");
    f.wait_for(cx, confirm_id);
    f.click(cx, confirm_id);
    wait_clean(f, cx, desc);
}
fn next_tray(cx: &TestAppContext) -> TraySnapshot {
    cx.read(|cx| {
        cx.global::<AppServices>()
            .tray_snapshots()
            .try_recv()
            .unwrap()
    })
}
fn assert_no_actions(f: &UiFixture) {
    assert!(f.wsl.actions().calls().is_empty());
    assert!(f.wslc.actions().calls().is_empty());
}
fn set_install_location(f: &UiFixture, cx: &mut TestAppContext, path: &str) {
    stores(f, cx).settings().update(cx, |s, cx| {
        let mut prefs = s.preferences().clone();
        prefs.default_install_location = Some(PathBuf::from(path));
        s.set_preferences(prefs, cx);
    });
    cx.run_until_parked();
}
fn installed_location(f: &UiFixture, cx: &TestAppContext) -> Option<PathBuf> {
    stores(f, cx)
        .settings()
        .read_with(cx, |s, _| s.preferences().default_install_location.clone())
}
fn set_sample_privacy(f: &UiFixture) {
    f.host.privacy().set_response(LocalPrivacy::new(
        "sample-user",
        "sample-host",
        "S-1-5-21-123",
    ));
}
fn copy_anonymized(f: &UiFixture, cx: &mut TestAppContext, button_id: &'static str) -> String {
    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(String::new())));
    f.click(cx, button_id);
    f.wait_until(cx, "anonymous clipboard copy", |cx| {
        cx.read(|cx| {
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .is_some_and(|text| text.contains("<USER>"))
        })
    });
    cx.read(|cx| cx.read_from_clipboard().unwrap().text().unwrap())
}
fn nginx_search_result() -> ImageSearchResult {
    ImageSearchResult {
        name: "nginx".into(),
        description: "Official build of Nginx.".into(),
        star_count: 21447,
        is_official: true,
    }
}
fn setup_wslc_image_search(
    cx: &mut TestAppContext,
    session_name: &str,
    results: Vec<ImageSearchResult>,
) -> (Arc<FakeWslcGateway>, UiFixture) {
    let gateway = Arc::new(FakeWslcGateway::default());
    gateway.discovery().set_response(wslc_snapshot(
        WslcEnvironment::Ready,
        vec![active_session(session_name, None)],
    ));
    gateway.image_searches().set_response(results);
    let f = fixture_wslc(
        cx,
        LocalePreference::En,
        (1280., 800.),
        TaskHistory::default(),
        gateway.clone(),
    );
    f.inspect(cx, |w, _| w.activate_window());
    wait_wslc_session(&f, cx);
    f.click(cx, "nav-images");
    (gateway, f)
}
struct SavedCommandLog {
    log: Arc<Mutex<CommandLogRing>>,
    previous: CommandLogRing,
}
impl SavedCommandLog {
    fn take(cx: &TestAppContext) -> Self {
        let log = cx.read(|cx| cx.global::<AppServices>().command_log().clone());
        let previous = std::mem::take(&mut *log.lock().unwrap());
        Self { log, previous }
    }
}
impl Drop for SavedCommandLog {
    fn drop(&mut self) {
        *self.log.lock().unwrap() = std::mem::take(&mut self.previous);
    }
}

#[gpui_kit::test]
fn configuration_form_and_source_share_a_dirty_draft(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let f = fixture(cx);
    open_wslconfig(&f, cx, "# keep\n[wsl2]\nmemory=4GB # memory note\n");
    f.type_into(cx, "config-wslconfig-wsl2.memory-input", "8GB");
    assert!(is_dirty(&f, cx));
    f.click(cx, "config-source");
    assert_contained(
        &f,
        cx,
        "config-editor",
        &["config-toolbar", "config-source-editor"],
    );
    assert!(f.wsl.actions().calls().is_empty());
}

#[gpui_kit::test]
fn shell_renders_production_navigation_at_the_minimum_window_size(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    cx.executor().allow_parking();
    let dir = TestDir::new();
    cx.update(gpui_kit::init);
    cx.update(wsldesktop_app::shell::init);
    let mut settings = AppSettings::default();
    settings.locale_preference = LocalePreference::En;
    let coordinator = install_coordinator(
        cx,
        &dir,
        ServiceSetup {
            settings,
            ..Default::default()
        },
    );
    let (handle, _) = cx.update(|cx| {
        gpui_kit::open_window(window_options(960., 620.), cx, |window, cx| {
            cx.new(|cx| MainWindowView::new(coordinator, window, cx))
        })
        .unwrap()
    });
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("page-title").label(), Some("Overview"));
        window.click("nav-tasks", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("page-title").label(), Some("Tasks"));
        assert!(window.find("tasks-view").bounds().size.width > px(0.));
    })
    .unwrap();
}

#[gpui_kit::test]
fn invalid_configuration_field_values_remain_in_the_shared_source_and_block_save(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    let f = fixture(cx);
    open_wslc_settings(&f, cx, "# keep\nsession:\n  cpuCount: 2\n");
    f.type_into(cx, "config-wslc-session.cpuCount-input", "0");
    assert!(is_dirty(&f, cx));
    f.click(cx, "config-save");
    assert!(f.host.host_config_saves().calls().is_empty());
    f.click(cx, "config-source");
    assert_source_eq(&f, cx, "Source", "# keep\nsession:\n  cpuCount: 0\n");
}

#[gpui_kit::test]
fn malformed_yaml_opens_in_source_view_and_can_be_repaired_before_save(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let f = fixture(cx);
    let original = b"# keep\nsession: [\n";
    f.host.host_config_loads().set_response(Some(
        ConfigSnapshot::from_source_bytes(ConfigFormat::WslcSettings, Some(original.to_vec()))
            .unwrap(),
    ));
    f.click(cx, "nav-settings");
    f.click(cx, "settings-wslc-tab");
    f.wait_for(cx, "config-source-editor");
    f.click(cx, "config-save");
    assert!(f.host.host_config_saves().calls().is_empty());
    assert_source_eq(&f, cx, "Source", "# keep\nsession: [\n");
    f.type_into(
        cx,
        "config-source-editor",
        "# keep\nsession:\n  cpuCount: 2\n",
    );
    f.click(cx, "config-save");
    wait_clean(&f, cx, "repaired YAML save");
    let calls = f.host.host_config_saves().calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1.bytes(), Some(original.as_slice()));
    assert_eq!(calls[0].2, b"# keep\nsession:\n  cpuCount: 2\n");
    assert!(f.wsl.actions().calls().is_empty());
}

#[gpui_kit::test]
fn ini_form_accepts_native_integer_syntax_and_blocks_invalid_units_and_overflow(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    let f = fixture(cx);
    open_wslconfig(&f, cx, "[wsl2]\nmemory=4GB\nprocessors=2\n");
    f.type_into(cx, "config-wslconfig-wsl2.memory-input", "+4G");
    f.type_into(cx, "config-wslconfig-wsl2.processors-input", "0x1");
    f.click(cx, "config-save");
    wait_clean(&f, cx, "native INI save");
    assert_eq!(
        f.host.host_config_saves().calls()[0].2,
        b"[wsl2]\nmemory=+4G\nprocessors=0x1\n"
    );
    for invalid in ["1.5GB", "4gb", "4 GB", "18446744073709551615TB", "128MB"] {
        f.type_into(cx, "config-wslconfig-wsl2.memory-input", invalid);
        f.click(cx, "config-save");
        assert_eq!(f.host.host_config_saves().calls().len(), 1, "{invalid}");
        assert_visible(&f, cx, "config-wslconfig-wsl2.memory-error");
    }
    f.type_into(cx, "config-wslconfig-wsl2.memory-input", "4G");
    f.type_into(cx, "config-wslconfig-wsl2.processors-input", "0x80000000");
    f.click(cx, "config-save");
    assert_eq!(f.host.host_config_saves().calls().len(), 1);
    assert_visible(&f, cx, "config-wslconfig-wsl2.processors-error");
    assert_absent(&f, cx, "config-wslconfig-wsl2.memory-error");
}

#[gpui_kit::test]
fn unknown_yaml_keys_require_confirmation_bound_to_the_shared_source(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for dims in SIZES {
        let f = fixture_at(cx, LocalePreference::En, dims);
        open_wslc_settings(&f, cx, "credentialStore: wincred\n");
        let source = "credentialStore: wincred\nfuture: {keep: true}\n";
        edit_source(&f, cx, source);
        f.wait_for(cx, "config-unknown-keys");
        f.click(cx, "config-save");
        f.roundtrip_dialog(
            cx,
            &[
                ("config-unknown-cancel", "Cancel", "取消"),
                ("config-unknown-save", "Save", "保存"),
            ],
        );
        assert_visible(&f, cx, "config-unknown-save");
        f.press(cx, "escape");
        assert!(f.host.host_source_approvals().calls().is_empty());
        assert!(f.host.host_config_saves().calls().is_empty());
        assert!(is_dirty(&f, cx));
        f.click(cx, "settings-general-tab");
        f.click(cx, "config-leave-save");
        f.wait_for(cx, "config-unknown-save");
        f.click(cx, "config-unknown-save");
        f.wait_for(cx, "settings-install-root-input");
        assert_eq!(f.host.host_source_approvals().calls().len(), 1);
        assert!(f.host.host_source_approvals().calls()[0].matches_source(source.as_bytes()));
        assert_eq!(f.host.host_config_saves().calls()[0].2, source.as_bytes());
        assert!(!is_dirty(&f, cx));
        f.close(cx);
    }
}

#[gpui_kit::test]
fn stopped_distro_configuration_requires_explicit_wakeup(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let f = fixture(cx);
    f.wsl.discovery().set_response(wsl_snapshot(vec![distro(
        "Ubuntu",
        DistroState::Stopped,
        "config-ui-distro",
        f.dir.path().to_owned(),
    )]));
    open_distro_config(&f, cx, "wsl-name-Ubuntu");
    assert_visible(&f, cx, "config-wakeup");
    assert_disabled(&f, cx, "config-external", true);
    assert!(f.wsl.distro_config_loads().calls().is_empty());
    assert!(f.wsl.actions().calls().is_empty());
    let guard = acquire_lock(
        cx,
        900,
        TaskKind::DistroMigration,
        [ResourceLock::WslGlobalExclusive],
    );
    f.click(cx, "config-wakeup");
    assert!(f.wsl.distro_config_loads().calls().is_empty());
    drop(guard);
    f.click(cx, "config-reload");
    f.wait_for(cx, "config-distro-user.default-input");
    assert_eq!(f.wsl.distro_config_loads().calls().len(), 1);
    assert!(f.wsl.distro_config_loads().calls()[0].is_wakeup_allowed());
    wait_task_state(&f, cx, TaskKind::ConfigRead, TaskState::Succeeded);
}

#[gpui_kit::test]
fn unverified_default_user_confirmation_preserves_the_draft_and_resumes_save_before_leaving(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    for dims in SIZES {
        let f = fixture_at(cx, LocalePreference::En, dims);
        f.wsl.discovery().set_response(wsl_snapshot(vec![distro(
            "Ubuntu",
            DistroState::Stopped,
            "default-user-config-ui",
            f.dir.path().to_owned(),
        )]));
        f.wsl
            .distro_config_loads()
            .set_response(Some(snap(ConfigFormat::WslConf, "[user]\ndefault=alice\n")));
        open_distro_config(&f, cx, "wsl-name-Ubuntu");
        f.click(cx, "config-wakeup");
        f.wait_for(cx, "config-distro-user.default-input");
        f.type_into(cx, "config-distro-user.default-input", "bob");
        let unverified =
            || DomainError::new(ErrorKind::DefaultUserUnverified { user: "bob".into() });
        f.wsl.distro_config_saves().fail_next(unverified());
        f.click(cx, "config-save");
        f.wait_for(cx, "config-default-user-save");
        f.roundtrip_dialog(
            cx,
            &[
                ("config-default-user-cancel", "Cancel", "取消"),
                ("config-default-user-save", "Save anyway", "继续保存"),
            ],
        );
        f.press(cx, "escape");
        assert!(is_dirty(&f, cx));
        assert_eq!(f.wsl.distro_config_saves().calls().len(), 1);
        f.wsl.distro_config_saves().fail_next(unverified());
        f.click(cx, "distro-details-tab");
        f.click(cx, "config-leave-save");
        f.wait_for(cx, "config-default-user-save");
        f.click(cx, "config-default-user-save");
        f.wait_until(cx, "default-user save and details tab", |cx| {
            let mut details = false;
            f.inspect(cx, |w, _| details = w.try_find("config-editor").is_none());
            details && !is_dirty(&f, cx)
        });
        let calls = f.wsl.distro_config_saves().calls();
        assert_eq!(calls.len(), 3);
        assert!(!calls[0].0.is_default_user_approved("bob", &calls[0].2));
        assert!(!calls[1].0.is_default_user_approved("bob", &calls[1].2));
        assert!(calls[2].0.is_default_user_approved("bob", &calls[2].2));
        assert!(calls[2].0.is_wakeup_allowed());
        assert_eq!(calls[2].2, b"[user]\ndefault=bob\n");
        f.close(cx);
    }
}

#[gpui_kit::test]
fn managed_distro_configuration_requires_confirmation_before_unlock(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for dims in SIZES {
        let f = fixture_at(cx, LocalePreference::En, dims);
        let mut d = distro(
            "docker-desktop",
            DistroState::Running,
            "managed-config-ui",
            f.dir.path().to_owned(),
        );
        d.is_managed = true;
        f.wsl.discovery().set_response(wsl_snapshot(vec![d]));
        open_distro_config(&f, cx, "wsl-name-docker-desktop");
        f.wait_for(cx, "config-distro-user.default-input");
        f.click(cx, "config-unlock");
        f.roundtrip_dialog(
            cx,
            &[
                ("config-unlock-cancel", "Cancel", "取消"),
                ("config-unlock-confirm", "Unlock", "解锁"),
            ],
        );
        assert_visible(&f, cx, "config-unlock-confirm");
        f.press(cx, "escape");
        assert_visible(&f, cx, "config-unlock");
        f.click(cx, "config-unlock");
        f.click(cx, "config-unlock-confirm");
        assert_absent(&f, cx, "config-unlock");
        f.type_into(cx, "config-distro-user.default-input", "root");
        assert!(is_dirty(&f, cx));
        assert!(f.wsl.distro_config_saves().calls().is_empty());
        f.close(cx);
    }
}

#[gpui_kit::test]
fn configuration_navigation_preserves_the_draft_until_save_or_discard(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for dims in SIZES {
        let f = fixture_at(cx, LocalePreference::En, dims);
        open_wslconfig(&f, cx, "[wsl2]\nmemory=4GB\n");
        f.type_into(cx, "config-wslconfig-wsl2.memory-input", "8GB");
        f.click(cx, "nav-wsl");
        f.roundtrip_dialog(
            cx,
            &[
                ("config-leave-cancel", "Cancel", "取消"),
                ("config-leave-discard", "Discard changes", "放弃更改"),
                ("config-leave-save", "Save", "保存"),
            ],
        );
        f.inspect(cx, |w, _| {
            for id in [
                "config-leave-save",
                "config-leave-discard",
                "config-leave-cancel",
            ] {
                assert!(w.find(id).visible());
            }
        });
        f.press(cx, "escape");
        assert_visible(&f, cx, "config-editor");
        assert!(is_dirty(&f, cx));
        f.click(cx, "settings-general-tab");
        f.click(cx, "config-leave-save");
        f.wait_for(cx, "settings-install-root-input");
        assert_eq!(f.host.host_config_saves().calls().len(), 1);
        assert!(!is_dirty(&f, cx));
        f.close(cx);
    }
}

#[gpui_kit::test]
fn configuration_warning_body_updates_while_the_confirmation_is_open(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for dims in SIZES {
        let f = fixture_at(cx, LocalePreference::En, dims);
        open_host_config(
            &f,
            cx,
            ConfigFormat::WslConfig,
            "[wsl2]\n",
            "settings-wslconfig-tab",
            "config-form-scroll",
        );
        edit_source(&f, cx, "[wsl2]\nvmIdleTimeout=-1\n");
        f.click(cx, "config-save");
        f.wait_for(cx, "config-warning-save");
        f.roundtrip_dialog(
            cx,
            &[
                (
                    "config-save-warnings",
                    "A negative timeout disables automatic VM idle shutdown.",
                    "负数超时会禁用虚拟机空闲自动停机。",
                ),
                ("config-unknown-cancel", "Cancel", "取消"),
                ("config-warning-save", "Save", "保存"),
            ],
        );
        f.press(cx, "escape");
        assert!(f.host.host_config_saves().calls().is_empty());
        f.close(cx);
    }
}

#[gpui_kit::test]
fn unknown_configuration_summary_updates_while_the_confirmation_is_open(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for dims in SIZES {
        let f = fixture_at(cx, LocalePreference::En, dims);
        open_host_config(
            &f,
            cx,
            ConfigFormat::WslcSettings,
            "credentialStore: wincred\n",
            "settings-wslc-tab",
            "config-form-scroll",
        );
        let source = "credentialStore: wincred\n".to_owned()
            + &(0..9)
                .map(|ix| format!("future{ix}: true\n"))
                .collect::<String>();
        edit_source(&f, cx, &source);
        f.click(cx, "config-save");
        f.wait_for(cx, "config-unknown-save");
        f.roundtrip_dialog(cx, &[
            ("config-save-unknown", "WSLC ignores future0, future1, future2, future3, future4, future5, future6, future7 and 1 more and writes warnings to stderr on every command. Save these keys only if you intend to keep them in the source.", "WSLC 会忽略 future0, future1, future2, future3, future4, future5, future6, future7 等 1 项，并在每次运行命令时向 stderr 输出警告。仅当你希望在源码中保留这些键时保存。"),
            ("config-unknown-cancel", "Cancel", "取消"),
            ("config-unknown-save", "Save", "保存"),
        ]);
        f.press(cx, "escape");
        assert!(f.host.host_config_saves().calls().is_empty());
        assert!(f.host.host_source_approvals().calls().is_empty());
        f.close(cx);
    }
}

#[gpui_kit::test]
fn configuration_conflict_offers_reload_overwrite_and_diff_without_losing_the_draft(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    for dims in SIZES {
        let f = fixture_at(cx, LocalePreference::En, dims);
        open_wslconfig(&f, cx, "[wsl2]\nmemory=4GB\n");
        f.type_into(cx, "config-wslconfig-wsl2.memory-input", "8GB");
        let external = "# edited externally\n[wsl2]\nmemory=16GB\n";
        f.set_host_config(ConfigFormat::WslConfig, external);
        f.host
            .host_config_saves()
            .fail_next(DomainError::new(ErrorKind::ConfigConflict));
        f.click(cx, "config-save");
        f.wait_for_button(cx, "config-conflict-reload");
        f.roundtrip_dialog(
            cx,
            &[
                ("config-conflict-cancel", "Cancel", "取消"),
                ("config-conflict-diff", "View diff", "查看差异"),
                ("config-conflict-reload", "Reload disk", "重新加载磁盘版本"),
                ("config-conflict-overwrite", "Overwrite", "覆盖保存"),
            ],
        );
        assert_visible(&f, cx, "config-conflict-overwrite");
        assert_visible(&f, cx, "config-conflict-diff");
        f.click(cx, "config-conflict-diff");
        f.wait_for(cx, "config-conflict-diff-view");
        f.click(cx, "config-conflict-cancel");
        assert!(is_dirty(&f, cx));
        f.host
            .host_config_saves()
            .fail_next(DomainError::new(ErrorKind::ConfigConflict));
        f.click(cx, "config-save");
        f.wait_for_button(cx, "config-conflict-overwrite");
        f.click(cx, "config-conflict-overwrite");
        wait_clean(&f, cx, "conflict overwrite");
        let calls = f.host.host_config_saves().calls();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[2].1.bytes(), Some(external.as_bytes()));
        assert_eq!(calls[2].2, b"[wsl2]\nmemory=8GB\n");
        f.type_into(cx, "config-wslconfig-wsl2.memory-input", "4GB");
        f.host
            .host_config_saves()
            .fail_next(DomainError::new(ErrorKind::ConfigConflict));
        f.click(cx, "config-save");
        f.wait_for_button(cx, "config-conflict-reload");
        f.click(cx, "config-conflict-reload");
        wait_clean(&f, cx, "disk reload");
        f.click(cx, "config-source");
        assert_source_eq(&f, cx, "Source", external);
        f.close(cx);
    }
}

#[gpui_kit::test]
fn configuration_write_completion_survives_window_destruction(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let f = fixture(cx);
    open_wslconfig(&f, cx, "[wsl2]\nmemory=4GB\n");
    edit_source(&f, cx, "[general]\ndistributionInstallPath=D:\\\\Distros\n");
    f.inspect(cx, |window, cx| {
        window.click("config-save", cx);
        let tasks = f.coordinator.read(cx).stores().tasks().read(cx);
        assert!(tasks.is_quit_blocked());
        assert!(
            tasks
                .records()
                .iter()
                .any(|r| r.kind == TaskKind::ConfigWrite && r.state == TaskState::Running)
        );
        window.remove_window();
    });
    wait_config_write_done(
        &f,
        cx,
        "configuration write completion after window destruction",
    );
    assert_eq!(f.host.host_config_saves().calls().len(), 1);
    assert_eq!(
        installed_location(&f, cx),
        Some(PathBuf::from(r"D:\Distros"))
    );
}

#[gpui_kit::test]
fn distro_configuration_rechecks_state_before_opening_the_tab(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let f = fixture(cx);
    let mut snapshot = wsl_snapshot(vec![distro(
        "Ubuntu",
        DistroState::Running,
        "current-state-config-ui",
        f.dir.path().to_owned(),
    )]);
    f.wsl.discovery().set_response(snapshot.clone());
    f.click(cx, "nav-wsl");
    f.wait_for(cx, "wsl-name-Ubuntu");
    f.click(cx, "wsl-name-Ubuntu");
    snapshot.distros[0].state = DistroState::Stopped;
    f.wsl.discovery().set_response(snapshot);
    refresh_wsl(&f, cx);
    f.wait_until(cx, "stopped distro snapshot", |cx| {
        stores(&f, cx).wsl().read_with(cx, |s, _| {
            s.snapshot().distros[0].state == DistroState::Stopped
        })
    });
    f.click(cx, "distro-config-tab");
    assert_visible(&f, cx, "config-wakeup");
    assert!(f.wsl.distro_config_loads().calls().is_empty());
}

#[gpui_kit::test]
fn distro_configuration_respects_wsl1_and_orphaned_protection_in_both_locales(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    for locale in LOCALES {
        for dims in SIZES {
            for orphaned in [false, true] {
                let f = fixture_at(cx, locale, dims);
                let mut d = WslDistro::new("Ubuntu", WslVersion::Wsl1);
                d.state = DistroState::Running;
                d.is_orphaned = orphaned;
                d.registry_id = Some("protected-config-ui".into());
                d.base_path = Some(f.dir.path().to_owned());
                f.wsl.discovery().set_response(wsl_snapshot(vec![d]));
                open_distro_config(&f, cx, "wsl-name-Ubuntu");
                if orphaned {
                    assert_absent(&f, cx, "config-editor");
                    assert_contained(&f, cx, "page-content", &["distro-details"]);
                    assert!(f.wsl.distro_config_loads().calls().is_empty());
                } else {
                    f.wait_for(cx, "config-distro-user.default-input");
                    f.inspect(cx, |window, cx| {
                        contained(window, "page-content", &["distro-details"]);
                        contained(window, "config-editor", &["config-toolbar"]);
                        assert_eq!(
                            window.find("config-distro-boot.systemd-input").disabled(),
                            Some(true)
                        );
                        window.click("config-distro-boot.systemd-input", cx);
                    });
                    assert!(!is_dirty(&f, cx));
                    f.type_into(cx, "config-distro-user.default-input", "root");
                    assert!(is_dirty(&f, cx));
                }
                f.close(cx);
            }
        }
    }
}

#[gpui_kit::test]
fn replacing_a_distro_keeps_its_old_draft_readonly_until_explicit_reopen(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let f = fixture(cx);
    let mut snapshot = wsl_snapshot(vec![distro(
        "Ubuntu",
        DistroState::Running,
        "old-config-ui-identity",
        f.dir.path().to_owned(),
    )]);
    f.wsl.discovery().set_response(snapshot.clone());
    open_distro_config(&f, cx, "wsl-name-Ubuntu");
    f.wait_for(cx, "config-distro-user.default-input");
    f.type_into(cx, "config-distro-user.default-input", "root");
    snapshot.distros[0].registry_id = Some("new-config-ui-identity".into());
    f.wsl.discovery().set_response(snapshot);
    refresh_wsl(&f, cx);
    f.wait_for(cx, "config-identity-changed");
    f.click(cx, "config-save");
    assert!(f.wsl.distro_config_saves().calls().is_empty());
    assert!(is_dirty(&f, cx));
    f.click(cx, "distro-back");
    f.click(cx, "config-leave-cancel");
    assert!(is_dirty(&f, cx));
    f.click(cx, "distro-back");
    f.click(cx, "config-leave-discard");
    f.click(cx, "wsl-name-Ubuntu");
    f.click(cx, "distro-config-tab");
    f.wait_for(cx, "config-distro-user.default-input");
    assert_eq!(f.wsl.distro_config_loads().calls().len(), 2);
    assert_eq!(
        f.wsl.distro_config_loads().calls()[1]
            .distro()
            .registry_id
            .as_deref(),
        Some("new-config-ui-identity")
    );
    f.type_into(cx, "config-distro-user.default-input", "root");
    let mut snapshot = stores(&f, cx)
        .wsl()
        .read_with(cx, |s, _| s.snapshot().clone());
    snapshot.distros.clear();
    f.wsl.discovery().set_response(snapshot);
    refresh_wsl(&f, cx);
    f.wait_for(cx, "config-identity-changed");
    assert!(is_dirty(&f, cx));
    f.click(cx, "distro-back");
    f.click(cx, "config-leave-discard");
    assert_absent(&f, cx, "distro-details");
    assert!(!is_dirty(&f, cx));
}

#[gpui_kit::test]
fn every_destination_fits_both_window_sizes_in_both_locales(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for dims in SIZES {
        for locale in LOCALES {
            let f = fixture_at(cx, locale, dims);
            for (id, en, zh) in [
                ("nav-overview", "Overview", "总览"),
                ("nav-wsl", "Distros", "发行版"),
                ("nav-containers", "Containers", "容器"),
                ("nav-images", "Images", "镜像"),
                ("nav-volumes", "Volumes", "卷"),
                ("nav-networks", "Networks", "网络"),
                ("nav-registries", "Registries", "镜像仓库"),
                ("nav-tasks", "Tasks", "任务"),
                ("nav-settings", "Settings", "设置"),
            ] {
                let title = loc(locale, en, zh);
                f.click(cx, id);
                f.inspect(cx, |w, _| {
                    assert_eq!(w.find("page-title").label(), Some(title));
                    assert_eq!(w.within(id).find("sidebar-item").selected(), Some(true));
                    assert_contained_separate(
                        w,
                        "main-window",
                        &["shell-title-bar", "workspace-body", "status-bar"],
                    );
                    assert_contained_separate(
                        w,
                        "workspace-body",
                        &["sidebar-region", "page-content"],
                    );
                    assert_contained_separate(w, "shell-title-bar", TITLE_BAR);
                    assert_contained_separate(w, "status-bar", STATUS_BAR);
                });
                assert_eq!(
                    VisualTestContext::from_window(f.handle, cx).window_title(),
                    Some(format!("WSLDesktop — {title}"))
                );
            }
        }
    }
}

fn completed_history() -> TaskHistory {
    TaskHistory::new(
        (1..=55)
            .map(|id| {
                let mut r = TaskRecord::new(
                    TaskId::new(id),
                    TaskKind::WslExport,
                    TaskTarget::WslDistro(format!("Distro-{id}")),
                );
                r.state = TaskState::Succeeded;
                r.created_at = 1_700_000_000_000;
                r.finished_at = Some(1_700_000_060_000);
                r
            })
            .collect(),
    )
}

#[gpui_kit::test]
fn persisted_task_history_and_open_error_details_retranslate_in_place(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let dir = TestDir::new();
    let persistence = JsonStore::new(dir.data_dir(AppDataSource::CommandLine));
    let record = failed_record(1, DomainError::new(ErrorKind::CommandFailed));
    persistence
        .save_task_history(&TaskHistory::new(vec![record]))
        .unwrap();
    let history = persistence.load_task_history().unwrap().into_parts().0;
    for (w, h) in SIZES {
        let f = UiFixture::new(cx, LocalePreference::En, w, h, history.clone());
        f.click(cx, "nav-tasks");
        for locale in ROUNDTRIP {
            f.set_locale(cx, locale);
            f.inspect(cx, |win, _| {
                let table = win.within("tasks-history");
                let labels = if locale == LocalePreference::En {
                    ["Export distro", "Ubuntu", "Failed"]
                } else {
                    ["导出发行版", "Ubuntu", "失败"]
                };
                for label in labels {
                    assert_eq!(table.find_by_label(label).label(), Some(label));
                }
            });
        }
        f.inspect(cx, |win, cx| win.click(("history-error", 1_u64), cx));
        f.wait_for(cx, "error-details-dialog");
        f.roundtrip_dialog(
            cx,
            &[
                (
                    "error-copy",
                    "Copy anonymized diagnostics",
                    "复制匿名诊断信息",
                ),
                (
                    "error-show-command",
                    "Locate command in log",
                    "在命令日志中定位",
                ),
            ],
        );
        for locale in ROUNDTRIP {
            f.set_locale(cx, locale);
            f.inspect(cx, |win, _| {
                let label = loc(locale, "Error details", "错误详情");
                let expected = loc(
                    locale,
                    "The command failed.\n\nNo command was recorded for this error.",
                    "命令执行失败。\n\n此错误没有关联的命令记录。",
                );
                assert_eq!(
                    win.within("error-details-dialog")
                        .find_by_label(label)
                        .value(),
                    Some(expected)
                );
                contained(
                    win,
                    "error-details-dialog",
                    &["error-summary", "error-copy", "error-show-command"],
                );
            });
        }
        assert_no_actions(&f);
        f.close(cx);
    }
}

#[gpui_kit::test]
fn historical_error_never_locates_a_current_command_with_the_same_id(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for locale in LOCALES {
        let record = failed_record(
            1,
            DomainError::new(ErrorKind::CommandFailed).with_diagnostic(DiagnosticContext::new(
                CommandId::new(1),
                CommandEngine::Wsl,
                "wsl.exe",
                ["--export"],
            )),
        );
        let f = UiFixture::new(cx, locale, 960., 620., TaskHistory::new(vec![record]));
        let saved = SavedCommandLog::take(cx);
        saved.log.lock().unwrap().push(DiagnosticContext::new(
            CommandId::new(1),
            CommandEngine::Wsl,
            "wsl.exe",
            ["--list"],
        ));
        f.click(cx, "nav-tasks");
        f.inspect(cx, |w, cx| w.click(("history-error", 1u64), cx));
        f.wait_for(cx, "error-details-dialog");
        f.inspect(cx, |w, cx| {
            assert_eq!(w.find("error-show-command").disabled(), Some(true));
            w.click("error-show-command", cx);
            assert!(w.try_find("command-log-view").is_none());
            w.remove_window();
        });
        drop(saved);
    }
}

#[gpui_kit::test]
fn configuration_execution_failures_have_details_while_conflicts_keep_the_form_flow(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    for kind in [TaskKind::ConfigRead, TaskKind::ConfigWrite] {
        for error in [ErrorKind::CommandFailed, ErrorKind::ConfigConflict] {
            let f = fixture(cx);
            let failed_command = error == ErrorKind::CommandFailed;
            let id = submit_job(
                &f,
                cx,
                TaskRequest::new(kind, TaskTarget::Host),
                move |_| Err(DomainError::new(error)),
            );
            wait_task_id(&f, cx, id, TaskState::Failed);
            f.inspect(cx, |w, cx| {
                assert_eq!(
                    w.try_find(("error-notice-details", id.value())).is_some(),
                    failed_command
                );
                if failed_command {
                    w.click(("error-notice-details", id.value()), cx);
                }
            });
            if failed_command {
                f.wait_for(cx, "error-details-dialog");
            }
            f.close(cx);
        }
    }
}

#[gpui_kit::test]
fn environment_and_disk_errors_offer_repairs_and_clear_after_recovery(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for locale in LOCALES {
        for (w, h) in SIZES {
            let error = DomainError::new(ErrorKind::DiskSpaceInsufficient {
                required_bytes: 2 * 1024 * 1024 * 1024,
                available_bytes: 1024 * 1024 * 1024,
            });
            let record = failed_record(1, error.clone());
            let f = UiFixture::new(cx, locale, w, h, TaskHistory::new(vec![record]));
            f.coordinator.update(cx, |_, cx| {
                cx.emit(CoordinatorEvent::OperationFailed {
                    error,
                    task: Some(TaskId::new(1)),
                })
            });
            f.inspect(cx, |win, cx| win.click(("error-notice-details", 1u64), cx));
            f.wait_for(cx, "error-details-dialog");
            assert_contained(
                &f,
                cx,
                "error-details-dialog",
                &["error-storage-settings", "error-manage-disks", "error-copy"],
            );
            f.click(cx, "error-manage-disks");
            f.wait_for(cx, "wsl-view");
            assert!(
                stores(&f, cx)
                    .navigation()
                    .read_with(cx, |s, _| s.snapshot().distro.is_none())
            );
            cx.executor().advance_clock(Duration::from_millis(250));
            cx.run_until_parked();
            f.inspect(cx, |win, cx| win.click(("error-notice-details", 1u64), cx));
            f.wait_for(cx, "error-details-dialog");
            f.click(cx, "error-storage-settings");
            f.wait_for(cx, "settings-view");
            f.inspect(cx, |win, cx| win.clear_notifications(cx));
            cx.executor().advance_clock(Duration::from_millis(250));
            cx.run_until_parked();
            f.coordinator.update(cx, |_, cx| {
                cx.emit(CoordinatorEvent::OperationFailed {
                    error: DomainError::new(ErrorKind::WslNotInstalled),
                    task: None,
                })
            });
            f.wait_for(cx, "environment-error-banner");
            f.click(cx, "environment-error-details");
            f.wait_for(cx, "error-enable-wsl");
            f.inspect(cx, |win, cx| win.press("escape", cx));
            let mut wsl = WslSnapshot::default();
            wsl.environment = WslEnvironment::Ready;
            f.wsl.discovery().set_response(wsl);
            let s = stores(&f, cx);
            refresh_wsl(&f, cx);
            f.wait_until(cx, "environment recovered", |cx| {
                s.wsl()
                    .read_with(cx, |s, _| s.snapshot().environment == WslEnvironment::Ready)
            });
            assert_absent(&f, cx, "environment-error-banner");
            f.close(cx);
            assert_no_actions(&f);
        }
    }
}

#[gpui_kit::test]
fn diagnostic_preferences_change_only_the_current_session(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for locale in LOCALES {
        for dims in SIZES {
            let f = fixture_at(cx, locale, dims);
            let s = stores(&f, cx);
            f.click(cx, "nav-settings");
            f.inspect(cx, |w, cx| {
                w.scroll(
                    "settings-general-scroll",
                    ScrollDelta::Pixels(point(px(0.), px(-2000.))),
                    cx,
                );
            });
            f.wait_for(cx, "settings-debug-logging");
            f.click(cx, "settings-debug-logging");
            f.wait_until(cx, "debug log level", |cx| {
                s.settings()
                    .read_with(cx, |s, _| s.log_level() == LogLevel::Debug)
            });
            f.inspect(cx, |w, _| {
                assert_eq!(w.find("settings-debug-logging").checked(), Some(true));
                assert_contained_separate(
                    w,
                    "settings-general-scroll",
                    &["settings-debug-logging", "settings-background-probes"],
                );
            });
            let probe_enabled = |cx: &TestAppContext| {
                cx.read(|cx| {
                    cx.global::<AppServices>()
                        .command_log()
                        .lock()
                        .unwrap()
                        .is_background_probe_logging_enabled()
                })
            };
            f.click(cx, "settings-background-probes");
            assert!(probe_enabled(cx));
            f.inspect(cx, |w, cx| w.press("space", cx));
            assert!(!probe_enabled(cx));
            f.host
                .log_levels()
                .fail_next(DomainError::new(ErrorKind::PermissionDenied));
            f.click(cx, "settings-debug-logging");
            f.wait_until(cx, "failed log-level change", |cx| {
                s.settings()
                    .read_with(cx, |s, _| s.log_level_error().is_some())
            });
            assert_eq!(
                s.settings().read_with(cx, |s, _| s.log_level()),
                LogLevel::Debug
            );
            let encoded = s
                .settings()
                .read_with(cx, |s, _| serde_json::to_string(s.preferences()).unwrap());
            assert!(!encoded.contains("log_level"));
            assert!(!encoded.contains("background_probes"));
            assert_eq!(
                AppSettingsStore::new(AppSettings::default()).log_level(),
                LogLevel::Info
            );
            assert_no_actions(&f);
        }
    }
}

#[gpui_kit::test]
fn command_log_tab_filters_records_without_querying_workloads(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for locale in LOCALES {
        for dims in SIZES {
            let f = fixture_at(cx, locale, dims);
            set_sample_privacy(&f);
            let saved = SavedCommandLog::take(cx);
            let (success, failure) = {
                let mut log = saved.log.lock().unwrap();
                let success = log.allocate_id();
                let failure = log.allocate_id();
                log.push(
                    DiagnosticContext::new(success, CommandEngine::Wsl, "wsl.exe", ["--list"])
                        .with_exit_code(0),
                );
                log.push(
                    DiagnosticContext::new(
                        failure,
                        CommandEngine::Wslc,
                        "wslc.exe",
                        ["pull", "example/image"],
                    )
                    .with_output(
                        "C:\\Users\\sample-user\\data on sample-host for S-1-5-21-123; token=sample-secret",
                        "pull failed",
                    )
                    .with_exit_code(1),
                );
                (success, failure)
            };
            f.click(cx, "nav-tasks");
            f.inspect(cx, |w, cx| w.within("tasks-tabs").click(1usize, cx));
            f.wait_for(cx, "command-log-view");
            f.inspect(cx, |w, cx| {
                assert!(w.try_find(("command-row", success.value())).is_some());
                assert!(w.try_find(("command-row", failure.value())).is_some());
                w.click("command-log-failed-only", cx);
            });
            f.inspect(cx, |w, _| {
                assert!(w.try_find(("command-row", success.value())).is_none());
                assert!(w.try_find(("command-row", failure.value())).is_some());
                assert_contained_separate(
                    w,
                    "command-log-view",
                    &["command-log-list", "command-log-details"],
                );
            });
            let copied = copy_anonymized(&f, cx, "command-log-copy");
            for value in [
                "sample-user",
                "sample-host",
                "S-1-5-21-123",
                "sample-secret",
            ] {
                assert!(!copied.contains(value));
            }
            f.inspect(cx, |w, cx| {
                w.click("command-log-failed-only", cx);
                w.click("command-log-search", cx);
                w.input("--list", cx);
            });
            f.inspect(cx, |w, _| {
                assert!(w.try_find(("command-row", success.value())).is_some());
                assert!(w.try_find(("command-row", failure.value())).is_none());
            });
            f.click(cx, "command-log-background-probes");
            cx.run_until_parked();
            let probe = {
                let mut log = saved.log.lock().unwrap();
                assert!(log.is_background_probe_logging_enabled());
                let probe = log.allocate_id();
                log.push(
                    DiagnosticContext::new(
                        probe,
                        CommandEngine::Wsl,
                        "wsl.exe",
                        ["--list", "--verbose"],
                    )
                    .with_origin(CommandOrigin::BackgroundProbe)
                    .with_exit_code(0),
                );
                probe
            };
            cx.executor().advance_clock(Duration::from_millis(151));
            cx.run_until_parked();
            f.inspect(cx, |w, _| {
                assert!(w.try_find(("command-row", probe.value())).is_some());
            });
            assert_no_actions(&f);
            f.close(cx);
            drop(saved);
        }
    }
}

#[gpui_kit::test]
fn failed_task_toast_opens_error_details_and_locates_its_command(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for locale in LOCALES {
        for dims in SIZES {
            let f = fixture_at(cx, locale, dims);
            set_sample_privacy(&f);
            let saved = SavedCommandLog::take(cx);
            let context = {
                let mut log = saved.log.lock().unwrap();
                let id = log.allocate_id();
                let context = DiagnosticContext::new(
                    id,
                    CommandEngine::Wsl,
                    "wsl.exe",
                    ["--export", "Ubuntu", "backup.tar"],
                )
                .with_output(
                    "WSL_E_SAMPLE_FAILURE C:\\Users\\sample-user\\data; token=sample-secret",
                    "",
                )
                .with_exit_code(1);
                log.push(context.clone());
                context
            };
            let command_id = context.command_id();
            let error = DomainError::new(ErrorKind::CommandFailed).with_diagnostic(context);
            let task = submit_job(
                &f,
                cx,
                TaskRequest::new(TaskKind::WslExport, TaskTarget::WslDistro("Ubuntu".into())),
                move |_| Err(error),
            );
            wait_task_id(&f, cx, task, TaskState::Failed);
            f.inspect(cx, |w, cx| {
                w.click(("error-notice-details", task.value()), cx)
            });
            f.wait_for(cx, "error-details-dialog");
            f.inspect(cx, |w, cx| w.press("escape", cx));
            f.inspect(cx, |w, cx| {
                assert_eq!(
                    w.find(("error-notice-details", task.value())).focused(),
                    Some(true)
                );
                w.press("enter", cx);
            });
            f.wait_for(cx, "error-details-dialog");
            assert_contained(
                &f,
                cx,
                "error-details-dialog",
                &["error-summary", "error-copy", "error-show-command"],
            );
            let copied = copy_anonymized(&f, cx, "error-copy");
            assert!(copied.contains("WSL_E_SAMPLE_FAILURE"));
            assert!(!copied.contains("sample-user"));
            assert!(!copied.contains("sample-secret"));
            f.inspect(cx, |w, cx| {
                for _ in 0..16 {
                    if w.find("error-show-command").focused() == Some(true) {
                        break;
                    }
                    w.press("tab", cx);
                }
                assert_eq!(w.find("error-show-command").focused(), Some(true));
                w.press("enter", cx);
            });
            f.wait_for(cx, "command-log-view");
            f.inspect(cx, |w, _| {
                assert!(w.try_find(("command-row", command_id.value())).is_some());
            });
            f.coordinator.update(cx, |_, cx| {
                cx.emit(CoordinatorEvent::ShowCommandLog(command_id))
            });
            assert_no_actions(&f);
            f.close(cx);
            drop(saved);
        }
    }
}

#[gpui_kit::test]
fn workload_batches_expand_inline_in_the_queue_and_history(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for locale in LOCALES {
        for (w, h) in SIZES {
            let mut orphan = TaskRecord::new(
                TaskId::new(900),
                TaskKind::WslStart,
                TaskTarget::WslDistro("Orphan".into()),
            );
            orphan.parent_id = Some(TaskId::new(899));
            orphan.state = TaskState::Succeeded;
            let f = UiFixture::new(cx, locale, w, h, TaskHistory::new(vec![orphan]));
            let (parent_release, parent_gate) = mpsc::channel();
            let parent = submit_job(
                &f,
                cx,
                TaskRequest::new(TaskKind::WorkloadAutoStart, TaskTarget::Host),
                move |reporter| {
                    parent_gate.recv_timeout(Duration::from_secs(15)).unwrap();
                    reporter.outcome(TaskOutcome::WorkloadAutoStart {
                        succeeded: 1,
                        failed: 0,
                        skipped: 0,
                    })
                },
            );
            let (child_release, child_gate) = mpsc::channel();
            let child = submit_job(
                &f,
                cx,
                TaskRequest::new(TaskKind::WslStart, TaskTarget::WslDistro("Ubuntu".into()))
                    .with_parent(parent),
                move |_| {
                    child_gate.recv_timeout(Duration::from_secs(15)).unwrap();
                    Ok(())
                },
            );
            f.click(cx, "nav-tasks");
            f.inspect(cx, |win, cx| {
                assert_eq!(
                    win.find(("batch-disclosure", parent.value())).expanded(),
                    Some(false)
                );
                assert!(win.try_find(("task", child.value())).is_none());
                assert!(win.find(("history-task", 900_u64)).visible());
                win.click(("batch-disclosure", parent.value()), cx);
            });
            cx.run_until_parked();
            f.inspect(cx, |win, _| {
                assert_eq!(
                    win.find(("batch-disclosure", parent.value())).expanded(),
                    Some(true)
                );
                assert_eq!(
                    win.find(("batch-disclosure", parent.value())).focused(),
                    Some(true)
                );
                let pb = win.find(("task", parent.value())).bounds();
                let cb = win.find(("task", child.value())).bounds();
                let queue = win.find("active-queue").bounds();
                assert!(cb.origin.y >= pb.bottom() && cb.size.height > px(0.));
                assert_eq!(pb.size.height, cb.size.height);
                assert!(pb.origin.y >= queue.origin.y && cb.bottom() <= queue.bottom());
            });
            f.press(cx, "enter");
            f.inspect(cx, |win, _| {
                assert_eq!(
                    win.find(("batch-disclosure", parent.value())).expanded(),
                    Some(false)
                );
                assert!(win.try_find(("task", child.value())).is_none());
            });
            f.press(cx, "enter");
            child_release.send(()).unwrap();
            wait_task_id(&f, cx, child, TaskState::Succeeded);
            f.inspect(cx, |win, _| {
                assert!(win.find(("task", child.value())).visible());
                assert_eq!(
                    win.find(("cancel-task", child.value())).disabled(),
                    Some(true)
                );
                assert!(win.try_find(("history-task", child.value())).is_none());
            });
            parent_release.send(()).unwrap();
            wait_task_id(&f, cx, parent, TaskState::Succeeded);
            f.inspect(cx, |win, cx| {
                assert!(win.find(("history-task", child.value())).visible());
                assert_eq!(
                    win.find(("batch-disclosure", parent.value())).expanded(),
                    Some(true)
                );
                win.click(("batch-disclosure", parent.value()), cx);
            });
            cx.run_until_parked();
            f.inspect(cx, |win, cx| {
                assert!(win.try_find(("history-task", child.value())).is_none());
                assert!(win.find(("history-task", 900_u64)).visible());
                win.press("enter", cx);
            });
            cx.run_until_parked();
            f.inspect(cx, |win, cx| {
                assert!(win.find(("history-task", child.value())).visible());
                win.click(("history-log", child.value()), cx);
            });
            cx.run_until_parked();
            assert_visible(&f, cx, "task-log-view");
            f.press(cx, "escape");
        }
    }
}

#[gpui_kit::test]
fn populated_workspaces_and_configuration_keep_bounds_and_labels_across_locale_roundtrips(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    for dims in SIZES {
        let gateway = Arc::new(FakeWslcGateway::default());
        gateway.discovery().set_response(wslc_snapshot(
            WslcEnvironment::Ready,
            vec![active_session("layout-session", None)],
        ));
        let resources = vec![
            WslcResource::new(
                "layout-session",
                WslcResourceKind::Container,
                "web-id",
                "web-service-with-a-long-name",
            ),
            WslcResource::new(
                "layout-session",
                WslcResourceKind::Image,
                "image-id",
                "example/long-image-name:latest",
            ),
            WslcResource::new(
                "layout-session",
                WslcResourceKind::Volume,
                "volume-id",
                "persistent-service-data",
            ),
            WslcResource::new(
                "layout-session",
                WslcResourceKind::Network,
                "network-id",
                "isolated-service-network",
            ),
        ];
        gateway.resources().set_response(resources.clone());
        let f = fixture_wslc(
            cx,
            LocalePreference::En,
            dims,
            completed_history(),
            gateway.clone(),
        );
        f.inspect(cx, |w, _| w.activate_window());
        let s = stores(&f, cx);
        wait_wslc_session(&f, cx);
        s.wslc().update(cx, |store, cx| {
            store.set_resources("layout-session".into(), resources, cx)
        });
        f.wsl.discovery().set_response(wsl_snapshot(vec![distro(
            "Ubuntu",
            DistroState::Running,
            "layout-distro",
            PathBuf::from("D:\\WSL\\Ubuntu-with-a-long-install-directory"),
        )]));
        refresh_wsl(&f, cx);
        f.wait_until(cx, "layout distro", |cx| {
            s.wsl()
                .read_with(cx, |s, _| !s.snapshot().distros.is_empty())
        });
        for (id, en, zh, view) in [
            ("nav-overview", "Overview", "总览", "overview-view"),
            ("nav-wsl", "Distros", "发行版", "wsl-view"),
            ("nav-containers", "Containers", "容器", "wslc-view"),
            ("nav-images", "Images", "镜像", "wslc-resources-view"),
            ("nav-volumes", "Volumes", "卷", "wslc-resources-view"),
            ("nav-networks", "Networks", "网络", "wslc-resources-view"),
            (
                "nav-registries",
                "Registries",
                "镜像仓库",
                "wslc-resources-view",
            ),
            ("nav-tasks", "Tasks", "任务", "tasks-view"),
            ("nav-settings", "Settings", "设置", "settings-view"),
        ] {
            f.click(cx, id);
            f.wait_for(cx, view);
            for locale in ROUNDTRIP {
                f.set_locale(cx, locale);
                f.inspect(cx, |w, _| {
                    assert_eq!(w.find("page-title").label(), Some(loc(locale, en, zh)));
                    assert_contained_separate(w, "page-content", &["page-title", view]);
                    if view == "wslc-resources-view" {
                        contained(
                            w,
                            view,
                            &[
                                "wslc-resource-search",
                                "wslc-resource-create",
                                "wslc-resource-table",
                            ],
                        );
                        separate(w, &["wslc-resource-search", "wslc-resource-create"]);
                        assert_eq!(
                            w.find("wslc-resource-search").placeholder(),
                            Some(loc(locale, "Search resources", "搜索资源"))
                        );
                    } else if id == "nav-containers" {
                        contained(w, "wslc-view", &["wslc-master"]);
                        assert!(w.try_find("wslc-detail").is_none());
                    } else if id == "nav-tasks" {
                        assert!(
                            w.find_all_by_role(Role::ColumnHeader)
                                .iter()
                                .any(|h| h.label() == Some(loc(locale, "Task", "任务")))
                        );
                    }
                });
                assert_eq!(next_tray(cx).quit_label, loc(locale, "Quit", "退出"));
            }
        }
        f.click(cx, "nav-wsl");
        f.click(cx, "wsl-name-Ubuntu");
        f.wait_for(cx, "distro-details");
        f.inspect(cx, |w, cx| w.within("distro-tabs").click(1usize, cx));
        f.wait_for(cx, "config-form-scroll");
        for locale in [LocalePreference::ZhCn, LocalePreference::En] {
            f.set_locale(cx, locale);
            f.inspect(cx, |w, _| {
                contained(w, "distro-details", &["config-editor"]);
                assert_contained_separate(w, "config-toolbar", CONFIG_TOOLBAR);
                assert_eq!(
                    w.find("config-form").label(),
                    Some(loc(locale, "Form", "表单"))
                );
            });
        }
        f.click(cx, "nav-settings");
        for ix in [1usize, 2usize] {
            f.inspect(cx, |w, cx| w.within("settings-tabs").click(ix, cx));
            f.wait_for(cx, "config-form-scroll");
            for locale in [LocalePreference::ZhCn, LocalePreference::En] {
                f.set_locale(cx, locale);
                f.inspect(cx, |w, _| {
                    contained(w, "settings-view", &["config-editor"]);
                    assert_contained_separate(w, "config-toolbar", CONFIG_TOOLBAR);
                });
            }
        }
        assert!(f.wsl.actions().calls().is_empty());
        assert!(gateway.actions().calls().is_empty());
        f.close(cx);
    }
}

#[gpui_kit::test]
fn global_search_indexes_cached_wslc_resources_and_opens_their_workspace(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for locale in LOCALES {
        for dims in SIZES {
            let gateway = Arc::new(FakeWslcGateway::default());
            gateway.discovery().set_response(wslc_snapshot(
                WslcEnvironment::Ready,
                vec![active_session("search-session", None)],
            ));
            let resources = vec![
                WslcResource::new(
                    "search-session",
                    WslcResourceKind::Container,
                    "container-id",
                    "search-web",
                ),
                WslcResource::new(
                    "search-session",
                    WslcResourceKind::Image,
                    "image-id",
                    "search-base:latest",
                ),
                WslcResource::new(
                    "search-session",
                    WslcResourceKind::Volume,
                    "volume-id",
                    "search-volume",
                ),
                WslcResource::new(
                    "search-session",
                    WslcResourceKind::Network,
                    "network-id",
                    "search-network",
                ),
                WslcResource::new(
                    "search-session",
                    WslcResourceKind::Container,
                    "peer-container",
                    "peer-container",
                ),
                WslcResource::new(
                    "search-session",
                    WslcResourceKind::Image,
                    "peer-image",
                    "peer-image:latest",
                ),
                WslcResource::new(
                    "search-session",
                    WslcResourceKind::Volume,
                    "peer-volume",
                    "peer-volume",
                ),
                WslcResource::new(
                    "search-session",
                    WslcResourceKind::Network,
                    "peer-network",
                    "peer-network",
                ),
            ];
            gateway.resources().set_response(resources.clone());
            let f = fixture_wslc(cx, locale, dims, TaskHistory::default(), gateway.clone());
            let s = stores(&f, cx);
            f.inspect(cx, |w, _| w.activate_window());
            wait_wslc_session(&f, cx);
            s.wslc().update(cx, |store, cx| {
                store.set_resources("search-session".into(), resources, cx)
            });
            for (query, page, id) in [
                ("search-web", WslcPage::Containers, "container-id"),
                ("search-base", WslcPage::Images, "image-id"),
                ("search-volume", WslcPage::Volumes, "volume-id"),
                ("search-network", WslcPage::Networks, "network-id"),
            ] {
                if page != WslcPage::Containers {
                    f.click(
                        cx,
                        match page {
                            WslcPage::Images => "nav-images",
                            WslcPage::Volumes => "nav-volumes",
                            _ => "nav-networks",
                        },
                    );
                    f.wait_for(cx, "wslc-resource-search");
                    f.type_into(cx, "wslc-resource-search", "peer");
                    f.wait_until(cx, "resource filter synchronized", |cx| {
                        s.wslc()
                            .read_with(cx, |s, _| !s.is_refreshing_resources("search-session"))
                    });
                }
                f.click(cx, "nav-overview");
                let before = gateway.resources().calls().len();
                f.press(cx, "ctrl-k");
                f.inspect(cx, |w, cx| {
                    contained(w, "main-window", &["global-search"]);
                    w.input(query, cx);
                });
                assert_eq!(gateway.resources().calls().len(), before);
                f.press(cx, "enter");
                f.wait_until(cx, "searched resource workspace", |cx| {
                    s.navigation().read_with(cx, |n, _| {
                        n.snapshot().route == Route::Wslc && n.snapshot().wslc_page == page
                    })
                });
                if page == WslcPage::Containers {
                    assert_eq!(
                        s.navigation()
                            .read_with(cx, |n, _| n.snapshot().container.clone()),
                        Some(id.into())
                    );
                } else {
                    f.wait_until(cx, "searched resource selection", |cx| {
                        let mut selected = false;
                        f.inspect(cx, |w, _| {
                            let key = if page == WslcPage::Images {
                                "search-base:latest"
                            } else {
                                id
                            };
                            let cell = w.try_find(format!("wslc-resource-cell-{key}-0"));
                            selected = cell.is_some_and(|cell| {
                                w.find_all_by_role(Role::Row).iter().any(|row| {
                                    row.selected() == Some(true)
                                        && cell.bounds().top() >= row.bounds().top()
                                        && cell.bounds().bottom() <= row.bounds().bottom()
                                })
                            });
                            if selected {
                                assert_eq!(w.find("wslc-resource-search").value(), Some(""));
                            }
                        });
                        selected
                    });
                }
                assert!(gateway.actions().calls().is_empty());
            }
            f.close(cx);
        }
    }
}

#[gpui_kit::test]
fn an_open_wsl_confirmation_title_tracks_runtime_locale_changes(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for dims in SIZES {
        let f = fixture_at(cx, LocalePreference::En, dims);
        f.coordinator
            .update(cx, |_, cx| cx.emit(CoordinatorEvent::EnableWsl));
        for (locale, expected) in [
            (LocalePreference::ZhCn, "启用 WSL 功能"),
            (LocalePreference::En, "Enable WSL features"),
        ] {
            f.set_locale(cx, locale);
            f.inspect(cx, |w, _| {
                assert_eq!(w.find_all_by_role(Role::Dialog)[0].label(), Some(expected));
            });
        }
        assert!(f.host.elevations().calls().is_empty());
        f.close(cx);
    }
}

#[gpui_kit::test]
fn about_displays_each_data_mode_and_opens_the_actual_directory(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for (source, en, zh, subdir) in [
        (
            AppDataSource::Portable,
            "Portable mode",
            "便携模式",
            Some("data"),
        ),
        (
            AppDataSource::LocalAppData,
            "Standard installation",
            "标准安装版",
            Some("WSLDesktop"),
        ),
        (
            AppDataSource::CommandLine,
            "Custom data directory",
            "自定义数据目录",
            None,
        ),
        (
            AppDataSource::Environment,
            "Custom data directory",
            "自定义数据目录",
            None,
        ),
    ] {
        for (w, h) in SIZES {
            let wslc = Arc::new(FakeWslcGateway::default());
            let f = UiFixture::with_wslc_and_source(
                cx,
                LocalePreference::En,
                size(w, h),
                TaskHistory::default(),
                wslc.clone(),
                wslc,
                source,
            );
            let expected = subdir
                .map(|sub| f.dir.path().join(sub))
                .unwrap_or_else(|| f.dir.path().to_owned());
            f.click(cx, "nav-settings");
            f.click(cx, "settings-about-tab");
            for locale in ROUNDTRIP {
                f.set_locale(cx, locale);
                f.inspect(cx, |win, _| {
                    assert_eq!(
                        win.find("settings-about-mode").label(),
                        Some(loc(locale, en, zh))
                    );
                    assert_eq!(
                        win.find("settings-about-version").label(),
                        Some(env!("CARGO_PKG_VERSION"))
                    );
                    assert_eq!(
                        win.find("settings-about-data-dir").label(),
                        Some(expected.to_str().unwrap())
                    );
                    contained(win, "settings-view", &["settings-about-scroll"]);
                    assert_contained_separate(
                        win,
                        "settings-about",
                        &[
                            "settings-about-mode",
                            "settings-about-version",
                            "settings-about-data-dir",
                            "settings-open-data-dir",
                        ],
                    );
                });
            }
            f.click(cx, "settings-open-data-dir");
            f.wait_until(cx, "data folder opened", |_| {
                !f.host.paths().calls().is_empty()
            });
            assert_eq!(f.host.paths().calls(), vec![expected]);
            assert_no_actions(&f);
            f.close(cx);
        }
    }
}

#[gpui_kit::test]
fn update_badge_and_release_notes_follow_runtime_mode_locale_and_skip_policy(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    for source in [
        AppDataSource::Portable,
        AppDataSource::LocalAppData,
        AppDataSource::CommandLine,
        AppDataSource::Environment,
    ] {
        for (w, h) in SIZES {
            let fake = Arc::new(FakeWslcGateway::default());
            let f = UiFixture::with_wslc_and_source(
                cx,
                LocalePreference::En,
                size(w, h),
                TaskHistory::default(),
                fake.clone(),
                fake,
                source,
            );
            let settings = stores(&f, cx).settings().clone();
            let mut release = ReleaseInfo::default();
            release.version = "1.2.0".into();
            release.url = "https://github.com/huanghanye0/wsldesktop/releases/tag/v1.2.0".into();
            release.notes = "New version\n".repeat(100);
            settings.update(cx, |s, cx| {
                s.set_update_check(UpdateCheckState::Available(Box::new(release)), cx)
            });
            f.click(cx, "nav-settings");
            f.click(cx, "settings-about-tab");
            for locale in [LocalePreference::ZhCn, LocalePreference::En] {
                f.set_locale(cx, locale);
                f.inspect(cx, |win, _| {
                    assert!(win.find("settings-update-badge").visible());
                    contained(
                        win,
                        "settings-about-scroll",
                        &[
                            "settings-about-identity",
                            "settings-about-storage",
                            "settings-about-update",
                            "settings-update-card",
                            "settings-release-notes",
                        ],
                    );
                });
                f.click(cx, "settings-release-notes");
                f.inspect(cx, |win, _| {
                    assert!(win.find("settings-release-dialog").visible());
                    contained(
                        win,
                        "settings-release-dialog",
                        &[
                            "settings-release-instructions",
                            "settings-release-notes-scroll",
                        ],
                    );
                    let el = win.find("settings-release-instructions");
                    let label = el.label().unwrap();
                    if source == AppDataSource::Portable {
                        assert!(label.contains("data/"));
                    }
                });
                f.press(cx, "escape");
                assert_absent(&f, cx, "settings-release-dialog");
            }
            f.click(cx, "settings-skip-version");
            assert_absent(&f, cx, "settings-update-badge");
            assert_eq!(
                settings.read_with(cx, |s, _| s.preferences().skipped_version.clone()),
                Some("1.2.0".into())
            );
            f.click(cx, "settings-update-enabled");
            assert_disabled(&f, cx, "settings-check-update", true);
            assert_no_actions(&f);
            f.close(cx);
        }
    }
}

#[gpui_kit::test]
fn release_download_is_reachable_by_tab_and_enter_and_escape_restores_focus(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    let f = fixture(cx);
    let mut release = ReleaseInfo::default();
    release.version = "1.2.0".into();
    release.url = "https://github.com/huanghanye0/wsldesktop/releases/tag/v1.2.0".into();
    let expected = release.url.clone();
    stores(&f, cx).settings().update(cx, |s, cx| {
        s.set_update_check(UpdateCheckState::Available(Box::new(release)), cx)
    });
    f.click(cx, "nav-settings");
    f.click(cx, "settings-about-tab");
    f.click(cx, "settings-release-notes");
    f.inspect(cx, |w, cx| {
        for _ in 0..16 {
            w.press("tab", cx);
            w.render_frame(cx);
            if w.find("settings-release-download").focused() == Some(true) {
                break;
            }
        }
        assert_eq!(w.find("settings-release-download").focused(), Some(true));
        w.press("enter", cx);
    });
    assert_eq!(cx.opened_url(), Some(expected));
    f.press(cx, "escape");
    f.inspect(cx, |w, _| {
        assert!(w.try_find("settings-release-dialog").is_none());
        assert_eq!(w.find("settings-release-notes").focused(), Some(true));
    });
}

#[gpui_kit::test]
fn update_download_button_and_system_font_selector_work_across_sizes_and_locales(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    for locale in LOCALES {
        for (w, h) in SIZES {
            let f = UiFixture::new(cx, locale, w, h, TaskHistory::default());
            let mut setup = wsldesktop_core::ports::ReleaseAsset::default();
            setup.name = "WSLDesktop-2.0.0-x64-setup.exe".into();
            setup.url = "https://github.com/huanghanye0/wsldesktop/releases/download/v2.0.0/WSLDesktop-2.0.0-x64-setup.exe".into();
            setup.size = Some(10_000_000);
            let mut release = ReleaseInfo::default();
            release.version = "2.0.0".into();
            release.url = "https://github.com/huanghanye0/wsldesktop/releases/tag/v2.0.0".into();
            release.notes = "Release 2.0.0".into();
            release.installer_asset = Some(setup);
            let settings = stores(&f, cx).settings().clone();
            settings.update(cx, |s, cx| {
                s.set_update_check(UpdateCheckState::Available(Box::new(release)), cx)
            });

            f.click(cx, "nav-settings");
            f.inspect(cx, |win, _| {
                contained(
                    win,
                    "settings-appearance-panel",
                    &["language-select", "font-select", "terminal-profile-select"],
                );
            });
            settings.update(cx, |s, cx| {
                let mut prefs = s.preferences().clone();
                prefs.ui_font_family = Some("Microsoft YaHei UI".into());
                s.set_preferences(prefs, cx);
            });
            cx.run_until_parked();
            cx.read(|cx| {
                assert_eq!(
                    gpui_kit::component::Theme::global(cx).font_family.as_ref(),
                    "Microsoft YaHei UI"
                );
            });
            assert_value(&f, cx, "font-select", "Microsoft YaHei UI");

            f.click(cx, "settings-about-tab");
            f.inspect(cx, |win, _| {
                contained(
                    win,
                    "settings-update-card",
                    &[
                        "settings-check-update",
                        "settings-update-download",
                        "settings-release-notes",
                    ],
                );
            });
            f.click(cx, "settings-release-notes");
            f.inspect(cx, |win, _| {
                assert!(win.find("settings-release-update").visible());
            });
            f.click(cx, "settings-release-update");
            f.wait_for(cx, "settings-update-install-status");
            f.inspect(cx, |win, _| {
                assert!(win.try_find("settings-release-dialog").is_none());
                assert!(win.find("settings-update-install-status").visible());
            });
            f.close(cx);
        }
    }
}

#[gpui_kit::test]
fn manual_check_opens_update_dialog_without_winget_and_starts_auto_update(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for locale in LOCALES {
        for (w, h) in SIZES {
            let f = UiFixture::new(cx, locale, w, h, TaskHistory::default());
            let mut setup = wsldesktop_core::ports::ReleaseAsset::default();
            setup.name = "WSLDesktop-2.1.0-x64-setup.exe".into();
            setup.url = "https://github.com/huanghanye0/wsldesktop/releases/download/v2.1.0/WSLDesktop-2.1.0-x64-setup.exe".into();
            setup.size = Some(13_500_000);
            let mut release = ReleaseInfo::default();
            release.version = "2.1.0".into();
            release.url = "https://github.com/huanghanye0/wsldesktop/releases/tag/v2.1.0".into();
            release.notes = "Highlights for 2.1.0".into();
            release.installer_asset = Some(setup);
            f.updates.set_response(Some(release));

            f.click(cx, "nav-settings");
            f.click(cx, "settings-about-tab");
            f.click(cx, "settings-check-update");
            f.wait_for(cx, "settings-release-dialog");
            f.inspect(cx, |win, _| {
                assert!(win.try_find("settings-winget-copy").is_none());
                contained(
                    win,
                    "settings-release-dialog",
                    &[
                        "settings-release-instructions",
                        "settings-release-notes-scroll",
                    ],
                );
                assert!(win.find("settings-release-update").visible());
            });

            f.press(cx, "escape");
            f.inspect(cx, |win, _| {
                assert!(win.try_find("settings-release-dialog").is_none());
                assert_eq!(win.find("settings-check-update").focused(), Some(true));
            });

            f.click(cx, "settings-check-update");
            f.wait_for(cx, "settings-release-dialog");
            f.click(cx, "settings-release-update");
            f.wait_for(cx, "settings-update-install-status");
            f.inspect(cx, |win, _| {
                assert!(win.try_find("settings-release-dialog").is_none());
                assert!(win.find("settings-update-install-status").visible());
            });
            assert_eq!(f.updates.downloads().calls().len(), 1);
            f.close(cx);
        }
    }
}

#[gpui_kit::test]
fn language_and_theme_controls_update_retained_ui_and_the_tray(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for (w, h) in SIZES {
        let f = UiFixture::new(cx, LocalePreference::En, w, h, completed_history());
        let assert_task_col = |f: &UiFixture, cx: &mut TestAppContext, label: &str| {
            f.inspect(cx, |win, _| {
                assert_eq!(
                    win.within("tasks-history")
                        .find(("task-column", 0_usize))
                        .label(),
                    Some(label)
                );
            });
        };
        f.click(cx, "nav-tasks");
        assert_task_col(&f, cx, "Task");
        f.click(cx, "nav-settings");
        assert_value(&f, cx, "language-select", "English");
        f.click(cx, "language-select");
        f.press(cx, "up");
        f.press(cx, "enter");
        let s = stores(&f, cx);
        assert_eq!(
            s.settings().read_with(cx, |s, _| s.locale()),
            EffectiveLocale::ZhCn
        );
        assert_value(&f, cx, "language-select", "简体中文");
        assert_eq!(
            VisualTestContext::from_window(f.handle, cx).window_title(),
            Some("WSLDesktop — 设置".to_string())
        );
        let tray = next_tray(cx);
        assert_eq!(tray.show_label, "显示 WSLDesktop");
        assert_eq!(tray.quit_label, "退出");
        f.click(cx, "nav-containers");
        assert_value(&f, cx, "session-select", "选择会话");
        f.click(cx, "nav-tasks");
        assert_task_col(&f, cx, "任务");
        f.press(cx, "ctrl-k");
        f.inspect(cx, |win, _| {
            assert!(win.find("global-search").visible());
            let inputs = win.find_all_by_role(Role::TextInput);
            assert_eq!(inputs.len(), 1);
            assert_eq!(inputs[0].placeholder(), Some("搜索资源或命令"));
            assert_eq!(inputs[0].focused(), Some(true));
            contained(win, "main-window", &["global-search"]);
        });
        f.press(cx, "escape");
        f.click(cx, "nav-settings");
        f.click(cx, "language-select");
        f.press(cx, "down");
        f.press(cx, "enter");
        assert_eq!(
            s.settings().read_with(cx, |s, _| s.locale()),
            EffectiveLocale::En
        );
        f.click(cx, "nav-containers");
        assert_value(&f, cx, "session-select", "Select session");
        f.click(cx, "nav-tasks");
        assert_task_col(&f, cx, "Task");
        f.press(cx, "ctrl-k");
        f.inspect(cx, |win, _| {
            assert_eq!(
                win.find_all_by_role(Role::TextInput)[0].placeholder(),
                Some("Search resources or commands")
            );
        });
        f.press(cx, "escape");
        let initial_dark = cx.read(|cx| cx.theme().is_dark());
        f.click(cx, "toggle-theme");
        assert_eq!(cx.read(|cx| cx.theme().is_dark()), !initial_dark);
        f.click(cx, "toggle-theme");
        assert_eq!(cx.read(|cx| cx.theme().is_dark()), initial_dark);
        let width = sidebar_width(&f, cx);
        f.click(cx, "toggle-sidebar");
        f.inspect(cx, |win, _| {
            assert!(win.find("sidebar-region").bounds().size.width < width);
            contained(win, "workspace-body", &["sidebar-region", "page-content"]);
        });
    }
}

#[gpui_kit::test]
fn tasks_show_history_logs_and_enforce_cancellation_and_close_tiers(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let f = UiFixture::new(cx, LocalePreference::En, 960., 620., completed_history());
    let s = stores(&f, cx);
    assert_eq!(s.tasks().read_with(cx, |t, _| t.records().len()), 50);
    let expected_log = format!(
        "image layer received\n{}\nafter long line",
        "column ".repeat(400)
    );
    let (cancel_release, cancel_gate) = mpsc::channel();
    let (cancel_entered, cancel_ready) = mpsc::channel();
    let cancellable = submit_job(
        &f,
        cx,
        TaskRequest::new(
            TaskKind::WslcPull,
            TaskTarget::WslcSession("session".into()),
        ),
        move |reporter| {
            reporter.log("image layer received")?;
            reporter.log(&format!("{}\nafter long line", "column ".repeat(400)))?;
            reporter.progress(TaskProgress::Determinate {
                completed: 5,
                total: 10,
            })?;
            cancel_entered.send(reporter.clone()).unwrap();
            cancel_gate.recv_timeout(Duration::from_secs(5)).unwrap();
            Ok(())
        },
    );
    let reporter = cancel_ready.recv_timeout(Duration::from_secs(5)).unwrap();
    let cancel_token = reporter.cancellation().clone();
    let (import_release, import_gate) = mpsc::channel();
    let (import_entered, import_ready) = mpsc::channel();
    let non_interruptible = submit_job(
        &f,
        cx,
        TaskRequest::new(TaskKind::WslImport, TaskTarget::WslDistro("Import".into())),
        move |reporter| {
            import_entered
                .send(reporter.cancellation().clone())
                .unwrap();
            import_gate.recv_timeout(Duration::from_secs(5)).unwrap();
            Ok(())
        },
    );
    let import_token = import_ready.recv_timeout(Duration::from_secs(5)).unwrap();
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(151));
    cx.run_until_parked();
    f.click(cx, "nav-tasks");
    f.inspect(cx, |w, cx| {
        assert_eq!(
            w.find(("cancel-task", non_interruptible.value()))
                .disabled(),
            Some(true)
        );
        w.click(("cancel-task", non_interruptible.value()), cx);
        assert!(!import_token.is_cancelled());
        assert!(
            w.find(("task-progress", cancellable.value()))
                .bounds()
                .size
                .width
                > px(0.)
        );
        w.click(("task-log", cancellable.value()), cx);
    });
    cx.run_until_parked();
    f.inspect(cx, |w, _| {
        assert!(w.find("task-log-view").visible());
        assert_eq!(
            w.within("task-log-output")
                .find_by_label("Task log")
                .value(),
            Some(expected_log.as_str())
        );
        contained(w, "task-log-view", &["task-log-output"]);
    });
    f.inspect(cx, |w, cx| {
        w.click("task-log-output", cx);
        w.input("attempted edit", cx);
        assert_eq!(
            w.within("task-log-output")
                .find_by_label("Task log")
                .value(),
            Some(expected_log.as_str())
        );
        w.press("secondary-a", cx);
        w.press("secondary-c", cx);
    });
    assert_eq!(
        cx.read(|cx| cx.read_from_clipboard().and_then(|item| item.text())),
        Some(expected_log)
    );
    let path = cx
        .update_window(f.handle, |_, w, _| {
            w.within("task-log-output")
                .find_by_label("Task log")
                .path()
                .to_vec()
        })
        .unwrap();
    reporter
        .log(
            &(0..=2_000)
                .map(|ix| format!("line {ix}"))
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();
    wait_app(cx, |cx| {
        s.tasks()
            .read(cx)
            .log(cancellable)
            .and_then(|log| log.lines().front())
            .is_some_and(|line| line == "line 1")
    });
    cx.run_until_parked();
    f.inspect(cx, |w, _| {
        let output = w.within("task-log-output").find_by_label("Task log");
        assert_eq!(output.path(), path);
        assert_eq!(output.focused(), Some(true));
        assert!(output.value().unwrap().starts_with("line 1\n"));
        assert!(output.value().unwrap().ends_with("line 2000"));
    });
    f.press(cx, "escape");
    f.inspect(cx, |w, cx| {
        w.click(("cancel-task", cancellable.value()), cx)
    });
    cx.run_until_parked();
    assert!(cancel_token.is_cancelled());
    assert!(!request_close(&f, cx));
    f.press(cx, "escape");
    cancel_release.send(()).unwrap();
    wait_task_id(&f, cx, cancellable, TaskState::Cancelled);
    cx.run_until_parked();
    let tray = next_tray(cx);
    assert_eq!(tray.active_tasks, 1);
    assert_eq!(tray.tooltip, "WSLDesktop — 1 active task");
    import_release.send(()).unwrap();
    wait_app(cx, |cx| {
        s.tasks()
            .read(cx)
            .records()
            .iter()
            .all(|r| !wsldesktop_ui::task::is_active(r.state))
    });
    let state = s.tasks().read_with(cx, |t, _| {
        t.records()
            .iter()
            .find(|r| r.id == cancellable)
            .unwrap()
            .state
    });
    assert_eq!(state, TaskState::Cancelled);
    f.inspect(cx, |w, cx| {
        w.click(("history-log", cancellable.value()), cx)
    });
    cx.run_until_parked();
    f.inspect(cx, |w, _| {
        assert!(
            w.within("task-log-output")
                .find_by_label("Task log")
                .value()
                .unwrap()
                .ends_with("line 2000")
        );
    });
}

#[gpui_kit::test]
fn dirty_drafts_block_close_and_discard_closes_only_the_window(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let f = fixture(cx);
    let draft = f.view.update(cx, |v, _| v.register_draft());
    assert!(!is_dirty(&f, cx));
    draft.set_dirty(true);
    assert!(!request_close(&f, cx));
    f.click(cx, "cancel");
    assert!(draft.has_unsaved_changes());
    assert!(is_dirty(&f, cx));
    assert!(!request_close(&f, cx));
    f.click(cx, "ok");
    assert!(!draft.has_unsaved_changes());
    assert!(!cx.windows().contains(&f.handle));
    assert_eq!(
        stores(&f, cx).navigation().read_with(cx, |n, _| n.route()),
        Route::Overview
    );
}

#[gpui_kit::test]
fn command_search_and_refresh_work_without_waking_workloads(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let f = fixture(cx);
    assert!(f.wsl.discovery().calls().is_empty());
    wait_app(cx, |_| !f.wslc.discovery().calls().is_empty());
    let initial_wslc_queries = f.wslc.discovery().calls().len();
    assert!(f.wslc.resources().calls().is_empty());
    f.click(cx, "nav-settings");
    f.press(cx, "ctrl-k");
    f.inspect(cx, |w, cx| w.input("Tasks", cx));
    f.press(cx, "enter");
    assert_label(&f, cx, "page-title", "Tasks");
    assert_absent(&f, cx, "global-search");
    assert!(f.wsl.discovery().calls().is_empty());
    assert_eq!(f.wslc.discovery().calls().len(), initial_wslc_queries);
    assert!(f.wslc.resources().calls().is_empty());
    f.press(cx, "f5");
    wait_app(cx, |_| {
        !f.wsl.discovery().calls().is_empty()
            && f.wslc.discovery().calls().len() > initial_wslc_queries
    });
    assert_no_actions(&f);
}

#[test]
fn locale_preferences_resolve_chinese_variants_and_english_fallbacks() {
    for (pref, langs, expected) in [
        (
            LocalePreference::FollowSystem,
            &["zh-Hant"][..],
            EffectiveLocale::ZhCn,
        ),
        (
            LocalePreference::FollowSystem,
            &["ZH-TW"],
            EffectiveLocale::ZhCn,
        ),
        (
            LocalePreference::FollowSystem,
            &["fr-FR", "zh-CN"],
            EffectiveLocale::En,
        ),
        (LocalePreference::FollowSystem, &[], EffectiveLocale::En),
        (LocalePreference::ZhCn, &["en-US"], EffectiveLocale::ZhCn),
        (LocalePreference::En, &["zh-CN"], EffectiveLocale::En),
    ] {
        let langs: Vec<String> = langs.iter().map(|s| (*s).into()).collect();
        assert_eq!(EffectiveLocale::resolve(pref, &langs), expected);
    }
}

#[gpui_kit::test]
fn a_new_non_interruptible_task_prevents_discard_from_closing_the_window(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let f = fixture(cx);
    let draft = f.view.update(cx, |v, _| v.register_draft());
    draft.set_dirty(true);
    assert!(!request_close(&f, cx));
    let (release, gate) = mpsc::channel();
    submit_job(
        &f,
        cx,
        TaskRequest::new(TaskKind::WslImport, TaskTarget::WslDistro("Import".into())),
        move |_| {
            gate.recv_timeout(Duration::from_secs(5)).unwrap();
            Ok(())
        },
    );
    f.click(cx, "ok");
    assert!(cx.windows().contains(&f.handle));
    assert!(draft.has_unsaved_changes());
    release.send(()).unwrap();
    wait_app(cx, |cx| {
        !f.coordinator
            .read(cx)
            .stores()
            .tasks()
            .read(cx)
            .is_quit_blocked()
    });
    f.click(cx, "ok");
    assert!(!cx.windows().contains(&f.handle));
}

#[gpui_kit::test]
fn session_selection_tracks_navigation_after_window_recreation(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let f = fixture(cx);
    let mut snapshot = WslcSnapshot::default();
    snapshot.environment = WslcEnvironment::Standby;
    snapshot.sessions.push(WslcSession::new("session-a"));
    f.wslc.discovery().push_response(Ok(snapshot));
    f.click(cx, "nav-containers");
    wait_app(cx, |cx| {
        f.coordinator
            .read(cx)
            .stores()
            .wslc()
            .read(cx)
            .snapshot()
            .sessions
            .len()
            == 1
    });
    f.click(cx, "session-select");
    f.press(cx, "down");
    f.press(cx, "enter");
    assert_value(&f, cx, "session-select", "session-a");
    let weak = f.view.downgrade();
    f.inspect(cx, |w, _| w.remove_window());
    drop(f.view);
    cx.run_until_parked();
    assert!(weak.upgrade().is_none());
    let (handle, _) = cx.update(|cx| {
        gpui_kit::open_window(window_options(960., 620.), cx, |window, cx| {
            cx.new(|cx| MainWindowView::new(f.coordinator.clone(), window, cx))
        })
        .unwrap()
    });
    cx.update_window(handle, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("session-select").value(), Some("session-a"));
        assert_eq!(w.find("page-title").label(), Some("Containers"));
    })
    .unwrap();
}

#[derive(Default)]
struct QueueGate {
    state: Arc<(Mutex<bool>, Condvar)>,
}
impl Drop for QueueGate {
    fn drop(&mut self) {
        let (released, changed) = &*self.state;
        *released.lock().unwrap() = true;
        changed.notify_all();
    }
}

#[gpui_kit::test]
fn a_large_active_queue_renders_only_the_visible_tasks(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let f = fixture(cx);
    let gate = QueueGate::default();
    for ix in 0..200 {
        let state = gate.state.clone();
        submit_job(
            &f,
            cx,
            TaskRequest::new(
                TaskKind::WslExport,
                TaskTarget::WslDistro(format!("queue-{ix}")),
            ),
            move |_| {
                let (released, changed) = &*state;
                let _g = changed
                    .wait_while(released.lock().unwrap(), |released| !*released)
                    .unwrap();
                Ok(())
            },
        );
    }
    f.click(cx, "nav-tasks");
    f.inspect(cx, |w, _| {
        let rows: Vec<_> = w
            .elements()
            .into_iter()
            .filter(|el| matches!(el.path().last(), Some(ElementId::NamedInteger(name, _)) if name.as_ref() == "task"))
            .collect();
        assert!(!rows.is_empty());
        assert!(rows.len() < 20, "Rendered {} rows for the bounded viewport", rows.len());
    });
    let queued: Vec<_> = stores(&f, cx).tasks().read_with(cx, |t, _| {
        t.records()
            .iter()
            .filter(|r| r.state == TaskState::Queued)
            .map(|r| r.id)
            .collect()
    });
    f.coordinator.update(cx, |c, cx| {
        for id in queued {
            c.cancel(id, cx).unwrap();
        }
    });
    drop(gate);
    wait_app(cx, |cx| {
        f.coordinator
            .read(cx)
            .stores()
            .tasks()
            .read(cx)
            .records()
            .iter()
            .all(|r| !wsldesktop_ui::task::is_active(r.state))
    });
}

#[gpui_kit::test]
fn ini_soft_warnings_require_confirmation_and_deduplication_preserves_first_values(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    let f = fixture(cx);
    open_host_config(
        &f,
        cx,
        ConfigFormat::WslConfig,
        "[wsl2]\nmemory=4G\nmemory=8G # keep\nvmIdleTimeout=-1\n",
        "settings-wslconfig-tab",
        "config-deduplicate",
    );
    edit_source(
        &f,
        cx,
        "# edit\n[wsl2]\nmemory=4G\nmemory=8G # keep\nvmIdleTimeout=-1\n",
    );
    f.click(cx, "config-save");
    f.wait_for(cx, "config-warning-save");
    f.press(cx, "escape");
    assert!(f.host.host_config_saves().calls().is_empty());
    f.click(cx, "config-deduplicate");
    assert_source_eq(
        &f,
        cx,
        "Source",
        "# edit\n[wsl2]\nmemory=4G\n# keep\nvmIdleTimeout=-1\n",
    );
    assert_absent(&f, cx, "config-deduplicate");
    confirm_save(&f, cx, "config-warning-save", "warned INI save");
    assert_eq!(
        f.host.host_config_saves().calls()[0].2,
        b"# edit\n[wsl2]\nmemory=4G\n# keep\nvmIdleTimeout=-1\n"
    );
}

#[gpui_kit::test]
fn windows_build_and_network_mode_control_configuration_applicability(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for build in [19045, 22621] {
        let f = fixture(cx);
        f.host.windows_builds().set_response(build);
        open_wslconfig(&f, cx, "[wsl2]\nnetworkingMode=mirrored\n");
        f.wait_until(cx, "host build query", |_| {
            !f.host.windows_builds().calls().is_empty()
        });
        assert_disabled(
            &f,
            cx,
            "config-wslconfig-wsl2.localhostForwarding-input",
            true,
        );
        assert_disabled(&f, cx, "config-wslconfig-wsl2.dnsProxy-input", true);
        assert_disabled(&f, cx, "config-wslconfig-wsl2.firewall-input", true);
        assert_disabled(
            &f,
            cx,
            "config-wslconfig-wsl2.dnsTunneling-input",
            build < 22621,
        );
        edit_source(&f, cx, "[wsl2]\nnetworkingMode=nat\n");
        f.click(cx, "config-form");
        assert_disabled(
            &f,
            cx,
            "config-wslconfig-wsl2.localhostForwarding-input",
            false,
        );
        assert_disabled(&f, cx, "config-wslconfig-wsl2.dnsProxy-input", false);
        f.close(cx);
    }
}

#[gpui_kit::test]
fn general_instance_idle_timeout_accepts_negative_one_with_soft_warning(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let f = fixture(cx);
    open_wslconfig(
        &f,
        cx,
        "[wsl2]\nmemory=4GB\n[general]\ninstanceIdleTimeout=-1\n",
    );
    assert_value(
        &f,
        cx,
        "config-wslconfig-general.instanceIdleTimeout-input",
        "-1",
    );
    f.type_into(cx, "config-wslconfig-wsl2.memory-input", "8GB");
    confirm_save(&f, cx, "config-warning-save", "instanceIdleTimeout=-1 save");
    assert_eq!(
        f.host.host_config_saves().calls()[0].2,
        b"[wsl2]\nmemory=8GB\n[general]\ninstanceIdleTimeout=-1\n"
    );
}

#[gpui_kit::test]
fn title_bar_and_status_bar_controls_respond_to_clicks(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let f = fixture(cx);
    let initial_sidebar_width = sidebar_width(&f, cx);

    // Every interactive control in the title bar stops left-button MouseDown propagation
    // so Windows WM_NCLBUTTONDOWN(HTCAPTION) never hijacks clicks into window dragging.
    f.inspect(cx, |w, cx| {
        assert!(w.try_find("search-trigger").is_none());
        for id in [
            "brand",
            "toggle-sidebar",
            "wsl-engine-tag",
            "wslc-engine-tag",
            "active-tasks",
            "toggle-theme",
        ] {
            let result = w.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position: w.find(id).bounds().center(),
                    modifiers: Modifiers::default(),
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            assert!(
                !result.propagate,
                "Title bar control {id} must stop MouseDown propagation"
            );
        }
    });

    for (id, title) in [
        ("wsl-engine-tag", "Distros"),
        ("wslc-engine-tag", "Containers"),
        ("active-tasks", "Tasks"),
        ("brand", "Overview"),
    ] {
        f.click(cx, id);
        assert_label(&f, cx, "page-title", title);
    }

    f.click(cx, "toggle-sidebar");
    assert!(sidebar_width(&f, cx) < initial_sidebar_width);
    f.click(cx, "toggle-sidebar");
    assert_eq!(sidebar_width(&f, cx), initial_sidebar_width);

    let dark_before = cx.read(|cx| ActiveTheme::theme(cx).is_dark());
    f.click(cx, "toggle-theme");
    assert_ne!(dark_before, cx.read(|cx| ActiveTheme::theme(cx).is_dark()));

    for (id, title) in [
        ("status-wsl-count", "Distros"),
        ("status-wslc-count", "Containers"),
        ("status-task", "Tasks"),
        ("status-session", "Containers"),
    ] {
        f.click(cx, id);
        assert_label(&f, cx, "page-title", title);
    }
}

#[gpui_kit::test]
fn custom_default_image_registry_persists_and_applies_to_pull(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let gateway = Arc::new(FakeWslcGateway::default());
    gateway.discovery().set_response(wslc_snapshot(
        WslcEnvironment::Ready,
        vec![active_session("mirror-session", None)],
    ));
    let f = fixture_wslc(
        cx,
        LocalePreference::En,
        (1280., 800.),
        TaskHistory::default(),
        gateway.clone(),
    );
    f.inspect(cx, |w, _| w.activate_window());
    f.click(cx, "nav-settings");
    f.wait_for(cx, "settings-image-registry-input");
    f.type_into(
        cx,
        "settings-image-registry-input",
        "https://docker.1ms.run/",
    );
    f.click(cx, "settings-image-registry-save");
    assert_eq!(
        stores(&f, cx)
            .settings()
            .read_with(cx, |s, _| s.preferences().default_image_registry.clone()),
        Some("docker.1ms.run".into())
    );
    wait_wslc_session(&f, cx);
    f.click(cx, "nav-images");
    f.wait_for_button(cx, "wslc-resource-create");
    f.click(cx, "wslc-resource-create");
    f.wait_for(cx, "wslc-resource-image");
    assert_value(&f, cx, "wslc-resource-registry", "docker.1ms.run");
    f.type_into(cx, "wslc-resource-image", "nginx:latest");
    assert_visible(&f, cx, "wslc-resource-resolved-image");
    f.click(cx, "wslc-resource-confirm");
    f.wait_until(cx, "pull transfer started", |_| {
        !gateway.transfers().calls().is_empty()
    });
    assert_eq!(
        gateway.transfers().calls()[0].1,
        ImageTransfer::Pull("docker.1ms.run/nginx:latest".into())
    );
}

#[gpui_kit::test]
fn integrated_terminal_opens_by_default_and_handles_input(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let f = fixture_lg(cx);
    setup_default_ubuntu(&f, cx, DistroState::Running);
    f.click(cx, "nav-wsl");
    f.wait_for(cx, "wsl-terminal-Ubuntu");
    f.click(cx, "wsl-terminal-Ubuntu");
    f.wait_for(cx, "integrated-terminal-panel");
    assert_visible(&f, cx, "integrated-terminal-screen");
    assert_visible(&f, cx, "status-terminal");
    assert_eq!(
        f.host.terminals().calls(),
        [(
            TerminalTarget::WslDistro("Ubuntu".into()),
            TerminalProfile::Integrated
        )]
    );
    f.click(cx, "terminal-hide");
    assert_absent(&f, cx, "integrated-terminal-panel");
    assert_visible(&f, cx, "status-terminal");
    f.click(cx, "status-terminal");
    f.wait_for(cx, "integrated-terminal-panel");
}

#[gpui_kit::test]
fn pull_dialog_searches_remote_images_and_fills_selected_result(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let (gateway, f) = setup_wslc_image_search(
        cx,
        "search-pull-session",
        vec![
            nginx_search_result(),
            ImageSearchResult {
                name: "bitnami/nginx".into(),
                description: "Bitnami Nginx".into(),
                star_count: 210,
                is_official: false,
            },
        ],
    );
    f.wait_for(cx, "wslc-resource-search");
    f.type_into(cx, "wslc-resource-search", "nginx");
    f.wait_for_button(cx, "wslc-resource-search-pull");
    f.click(cx, "wslc-resource-search-pull");
    f.wait_for(cx, "wslc-resource-search-results");
    assert_eq!(gateway.image_searches().calls(), vec!["nginx".to_owned()]);
    f.inspect(cx, |w, cx| w.click(("wslc-search-result", 0usize), cx));
    cx.run_until_parked();
    assert_value(&f, cx, "wslc-resource-image", "nginx:latest");
    f.click(cx, "wslc-resource-confirm");
    f.wait_until(cx, "pull started from searched result", |_| {
        !gateway.transfers().calls().is_empty()
    });
    assert_eq!(
        gateway.transfers().calls()[0].1,
        ImageTransfer::Pull("nginx:latest".into())
    );
}

#[gpui_kit::test]
fn pull_dialog_enter_searches_images_instead_of_pulling(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let (gateway, f) =
        setup_wslc_image_search(cx, "enter-search-session", vec![nginx_search_result()]);
    f.wait_for_button(cx, "wslc-resource-create");
    f.click(cx, "wslc-resource-create");
    f.wait_for(cx, "wslc-resource-image");
    f.inspect(cx, |w, cx| {
        w.click("wslc-resource-image", cx);
        w.input("nginx", cx);
        w.press("enter", cx);
    });
    f.wait_for(cx, "wslc-resource-search-results");
    assert_eq!(gateway.image_searches().calls(), vec!["nginx".to_owned()]);
    assert!(
        gateway.transfers().calls().is_empty(),
        "pressing Enter in the pull dialog should search instead of starting a pull"
    );
    f.inspect(cx, |w, cx| {
        assert!(w.try_find("wslc-resource-dialog").is_some());
        w.click(("wslc-search-result", 0usize), cx);
    });
    cx.run_until_parked();
    f.inspect(cx, |w, cx| {
        assert_eq!(w.find("wslc-resource-image").value(), Some("nginx:latest"));
        w.press("enter", cx);
    });
    f.wait_until(cx, "second search after enter", |_| {
        gateway.image_searches().calls().len() == 2
    });
    assert!(
        gateway.transfers().calls().is_empty(),
        "pressing Enter after selecting a result still must not start a pull"
    );
    f.click(cx, "wslc-resource-confirm");
    f.wait_until(cx, "explicit confirm starts pull", |_| {
        !gateway.transfers().calls().is_empty()
    });
    assert_eq!(
        gateway.transfers().calls()[0].1,
        ImageTransfer::Pull("nginx:latest".into())
    );
}

#[gpui_kit::test]
fn images_search_input_enter_opens_remote_search_without_pulling(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let (gateway, f) =
        setup_wslc_image_search(cx, "enter-list-search-session", vec![nginx_search_result()]);
    f.wait_for(cx, "wslc-resource-search");
    f.inspect(cx, |w, cx| {
        w.click("wslc-resource-search", cx);
        w.input("nginx", cx);
        w.press("enter", cx);
    });
    f.wait_for(cx, "wslc-resource-search-results");
    assert_eq!(gateway.image_searches().calls(), vec!["nginx".to_owned()]);
    assert!(gateway.transfers().calls().is_empty());
}

#[gpui_kit::test]
fn status_bar_task_pill_sizes_dynamically_to_content(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let f = fixture_at(cx, LocalePreference::ZhCn, (1280., 800.));
    let mut idle_width = px(0.);
    f.inspect(cx, |w, _| {
        assert_contained_separate(w, "status-bar", STATUS_BAR);
        let available =
            w.find("refresh").bounds().left() - w.find("status-session").bounds().right();
        let width = w.find("status-task").bounds().size.width;
        assert!(
            width < available * 0.5 && width < px(200.),
            "idle status-task pill should fit its label width, got {width:?} out of {available:?}"
        );
        idle_width = width;
    });
    let (release, gate) = mpsc::channel();
    let (entered, ready) = mpsc::channel();
    submit_job(
        &f,
        cx,
        TaskRequest::new(TaskKind::WslExport, TaskTarget::WslDistro("Ubuntu".into())),
        move |_| {
            entered.send(()).unwrap();
            let _ = gate.recv_timeout(Duration::from_secs(5));
            Ok(())
        },
    );
    ready.recv_timeout(Duration::from_secs(5)).unwrap();
    cx.run_until_parked();
    f.inspect(cx, |w, _| {
        assert_contained_separate(w, "status-bar", STATUS_BAR);
        let available = w.find("refresh").bounds().left() - w.find("status-session").bounds().right();
        let active_width = w.find("status-task").bounds().size.width;
        assert!(
            active_width > idle_width,
            "active task pill ({active_width:?}) should expand beyond idle label ({idle_width:?})"
        );
        assert!(
            active_width < available * 0.6,
            "active task pill ({active_width:?}) should stay sized to its content rather than filling {available:?}"
        );
    });
    let _ = release.send(());
}

#[gpui_kit::test]
fn advanced_and_experimental_config_supports_filtering_scrolling_reset_and_error_reveal(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    let f = fixture_lg(cx);
    f.click(cx, "nav-settings");
    f.click(cx, "settings-wslconfig-tab");
    f.wait_for(cx, "config-wslconfig-wsl2.memory-input");

    f.inspect(cx, |w, _| {
        assert_contained_separate(
            w,
            "config-form-controls",
            &["config-filter-input", "config-advanced"],
        );
        assert_eq!(w.find("config-advanced").expanded(), Some(false));
        assert!(
            w.try_find("config-wslconfig-experimental.sparseVhd-input")
                .is_none()
        );
    });

    f.type_into(cx, "config-filter-input", "sparseVhd");
    f.inspect(cx, |w, cx| {
        assert!(
            w.try_find("config-wslconfig-experimental.sparseVhd-input")
                .is_some()
        );
        assert!(w.try_find("config-filter-clear").is_some());
        w.click("config-filter-clear", cx);
    });
    cx.run_until_parked();
    assert_value(&f, cx, "config-filter-input", "");
    f.type_into(cx, "config-filter-input", "nonexistent_setting_xyz");
    f.inspect(cx, |w, cx| {
        assert!(w.try_find("config-filter-empty").is_some());
        w.click("config-filter-reset", cx);
    });
    cx.run_until_parked();

    f.click(cx, "config-advanced");
    f.inspect(cx, |w, _| {
        assert_eq!(w.find("config-advanced").expanded(), Some(true));
        assert!(w.try_find("config-experimental-group").is_some());
        assert!(w.try_find("config-advanced-group").is_some());
        assert!(
            w.find("config-advanced-section").bounds().top()
                < w.find("config-form-scroll").bounds().bottom(),
            "expanding via config-advanced should scroll the section into view"
        );
    });

    f.type_into(cx, "config-filter-input", "kernelCommandLine");
    f.type_into(cx, "config-wslconfig-wsl2.kernelCommandLine-input", "quiet");
    f.inspect(cx, |w, cx| {
        assert!(
            w.try_find("config-wslconfig-wsl2.kernelCommandLine-reset")
                .is_some()
        );
        w.click("config-wslconfig-wsl2.kernelCommandLine-reset", cx);
    });
    cx.run_until_parked();
    f.inspect(cx, |w, cx| {
        assert_eq!(
            w.find("config-wslconfig-wsl2.kernelCommandLine-input")
                .value(),
            Some("")
        );
        assert!(
            w.try_find("config-wslconfig-wsl2.kernelCommandLine-reset")
                .is_none()
        );
        w.click("config-filter-clear", cx);
    });
    cx.run_until_parked();

    f.click(cx, "config-advanced");
    f.inspect(cx, |w, _| {
        assert_eq!(w.find("config-advanced").expanded(), Some(false))
    });
    edit_source(&f, cx, "[experimental]\nignoredPorts=invalid\n");
    f.click(cx, "config-form");
    f.inspect(cx, |w, _| {
        assert_eq!(w.find("config-advanced").expanded(), Some(true));
        assert!(
            w.try_find("config-wslconfig-experimental.ignoredPorts-error")
                .is_some()
        );
    });
}

#[gpui_kit::test]
fn install_location_browse_populates_selected_folder_and_saves(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let f = fixture_lg(cx);
    let picked = PathBuf::from(r"D:\WSL\Distros");
    f.host.file_picks().push_response(Ok(Some(picked.clone())));
    f.click(cx, "nav-settings");
    f.wait_for(cx, "settings-install-root-browse");
    f.click(cx, "settings-install-root-browse");
    f.wait_until(cx, "picked install folder populated", |cx| {
        let mut matches = false;
        f.inspect(cx, |w, _| {
            matches = w.find("settings-install-root-input").value() == Some(r"D:\WSL\Distros");
        });
        matches
    });
    assert!(is_dirty(&f, cx));
    f.wait_for_button(cx, "settings-install-root-save");
    f.click(cx, "settings-install-root-save");
    wait_clean(&f, cx, "install folder saved");
    assert_eq!(installed_location(&f, cx), Some(picked));
}

struct GatedRegistryGateway {
    fake: Arc<FakeWslcGateway>,
    issued: AtomicUsize,
    returned: AtomicUsize,
    gate: Mutex<mpsc::Receiver<()>>,
}

impl WslcGateway for GatedRegistryGateway {
    fn discover(&self) -> DomainResult<WslcSnapshot> {
        WslcGateway::discover(self.fake.as_ref())
    }
    fn list_resources(&self, session: &str) -> DomainResult<Vec<WslcResource>> {
        WslcGateway::list_resources(self.fake.as_ref(), session)
    }
    fn execute(&self, action: &WslcAction, cancellation: &CancellationToken) -> DomainResult<()> {
        WslcGateway::execute(self.fake.as_ref(), action, cancellation)
    }
    fn registry_credentials(
        &self,
        settings_file: Option<&Path>,
    ) -> DomainResult<Vec<RegistryCredential>> {
        let issued = self.issued.fetch_add(1, Ordering::SeqCst);
        let result = WslcGateway::registry_credentials(self.fake.as_ref(), settings_file);
        if issued == 1 {
            self.gate
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
        }
        self.returned.fetch_add(1, Ordering::SeqCst);
        result
    }
}

#[gpui_kit::test]
fn storage_and_credential_warnings_preserve_the_draft_and_refresh_the_new_source_before_old_queries_finish(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    let fake = Arc::new(FakeWslcGateway::default());
    for server in ["old.example", "stale.example", "new.example"] {
        fake.registry_index()
            .push_response(Ok(vec![RegistryCredential::new(server, "alice")]));
    }
    let (release, gate) = mpsc::channel();
    let gateway = Arc::new(GatedRegistryGateway {
        fake: fake.clone(),
        issued: AtomicUsize::new(0),
        returned: AtomicUsize::new(0),
        gate: Mutex::new(gate),
    });
    let f = UiFixture::with_wslc(
        cx,
        LocalePreference::En,
        size(960., 620.),
        TaskHistory::default(),
        fake,
        gateway.clone(),
    );
    let s = stores(&f, cx);
    s.wslc().update(cx, |s, cx| s.request_registries(cx));
    f.wait_until(cx, "old credential index", |cx| {
        s.wslc().read_with(cx, |s, _| {
            s.registries()
                .first()
                .is_some_and(|e| e.server() == "old.example")
        })
    });
    s.wslc().update(cx, |s, cx| s.request_registries(cx));
    f.wait_until(cx, "old credential query in flight", |_| {
        gateway.issued.load(Ordering::SeqCst) == 2
    });
    open_wslc_settings(&f, cx, "credentialStore: wincred\n");
    let source = "session:\n  storagePath: 'D:\\Moved'\ncredentialStore: file\n";
    edit_source(&f, cx, source);
    f.click(cx, "config-save");
    f.wait_for(cx, "config-warning-save");
    f.press(cx, "escape");
    assert!(f.host.host_config_saves().calls().is_empty());
    assert!(is_dirty(&f, cx));
    f.click(cx, "settings-general-tab");
    f.click(cx, "config-leave-save");
    f.wait_for(cx, "config-warning-save");
    f.click(cx, "config-warning-save");
    f.wait_until(
        cx,
        "new credential index without waiting for the old query",
        |cx| {
            s.wslc().read_with(cx, |s, _| {
                s.registries()
                    .first()
                    .is_some_and(|e| e.server() == "new.example")
            })
        },
    );
    f.wait_for(cx, "settings-install-root-input");
    release.send(()).unwrap();
    f.wait_until(cx, "old query return", |_| {
        gateway.returned.load(Ordering::SeqCst) == 3
    });
    for _ in 0..32 {
        std::thread::sleep(Duration::from_millis(1));
        cx.run_until_parked();
    }
    assert_eq!(
        s.wslc()
            .read_with(cx, |s, _| s.registries()[0].server().to_owned()),
        "new.example"
    );
    assert_eq!(f.host.host_config_saves().calls()[0].2, source.as_bytes());
    assert_no_actions(&f);
}

#[gpui_kit::test]
fn configuration_path_picker_updates_the_shared_source_with_escaped_windows_paths(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    let f = fixture_lg(cx);
    f.host
        .file_picks()
        .set_response(Some(PathBuf::from("D:\\Swap Files\\swap.vhdx")));
    open_host_config(
        &f,
        cx,
        ConfigFormat::WslConfig,
        "# keep\n[wsl2]\nmemory=4G\n",
        "settings-wslconfig-tab",
        "config-wslconfig-wsl2.swapFile-browse",
    );
    f.click(cx, "config-wslconfig-wsl2.swapFile-browse");
    f.wait_until(cx, "selected swap path", |cx| is_dirty(&f, cx));
    assert!(matches!(
        f.host.file_picks().calls()[0],
        FilePickerRequest::ConfigFile { create: true, .. }
    ));
    f.click(cx, "config-source");
    assert_source_eq(
        &f,
        cx,
        "Source",
        "# keep\n[wsl2]\nswapFile = \"D:\\\\Swap Files\\\\swap.vhdx\"\nmemory=4G\n",
    );
    assert!(f.host.host_config_saves().calls().is_empty());
    assert!(f.wsl.actions().calls().is_empty());
}

#[gpui_kit::test]
fn configuration_backups_preview_and_restore_without_discarding_an_unresolved_draft(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    for locale in LOCALES {
        for dims in SIZES {
            let f = fixture_at(cx, locale, dims);
            let baseline = "[wsl2]\nmemory=4G # current\n";
            let backup_source = "[wsl2]\nmemory=2G # backup\n";
            let backup = snap(ConfigFormat::WslConfig, backup_source);
            f.host.host_backups().set_response(
                (0..5)
                    .map(|ix| {
                        ConfigBackup::new(
                            ConfigBackupId::new(1_797_000_000_000_000_000 + ix, ix as u64),
                            backup_source.len() as u64,
                            backup.document().fingerprint(),
                        )
                    })
                    .collect(),
            );
            f.host.host_backup_previews().set_response(Some(backup));
            open_wslconfig(&f, cx, baseline);
            f.type_into(cx, "config-wslconfig-wsl2.memory-input", "6G");
            f.click(cx, "config-backups");
            f.wait_for_button(cx, "config-backup-use");
            f.roundtrip_dialog(
                cx,
                &[
                    ("config-backups-close", "Cancel", "取消"),
                    ("config-backup-use", "Use backup", "使用备份"),
                ],
            );
            assert_contained(
                &f,
                cx,
                "config-backups-view",
                &["config-backup-diff", "config-backup-use"],
            );
            assert_eq!(f.host.host_backup_previews().calls().len(), 5);
            f.click(cx, "config-backup-use");
            f.wait_for(cx, "config-leave-discard");
            f.press(cx, "escape");
            f.click(cx, "config-source");
            let source_label = wsldesktop_ui::tr!("config.source");
            assert_source_eq(&f, cx, &source_label, "[wsl2]\nmemory=6G # current\n");
            f.click(cx, "config-backups");
            f.wait_for_button(cx, "config-backup-use");
            f.click(cx, "config-backup-use");
            f.wait_for(cx, "config-leave-discard");
            f.click(cx, "config-leave-discard");
            f.wait_for(cx, "config-source-editor");
            assert_source_eq(&f, cx, &source_label, backup_source);
            assert!(f.host.host_config_saves().calls().is_empty());
            f.click(cx, "config-save");
            wait_clean(&f, cx, "restored configuration save");
            let writes = f.host.host_config_saves().calls();
            assert_eq!(writes[0].1.bytes(), Some(baseline.as_bytes()));
            assert_eq!(writes[0].2, backup_source.as_bytes());
            assert!(f.wsl.actions().calls().is_empty());
            f.close(cx);
        }
    }
}

#[gpui_kit::test]
fn general_install_location_draft_requires_save_discard_or_cancel_before_leaving(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    let f = fixture(cx);
    f.click(cx, "nav-settings");
    f.wait_for(cx, "settings-install-root-input");
    f.type_into(cx, "settings-install-root-input", "D:\\Distros");
    f.click(cx, "settings-wslconfig-tab");
    f.wait_for(cx, "install-location-leave-save");
    f.press(cx, "escape");
    set_install_location(&f, cx, "D:\\External");
    assert_value(&f, cx, "settings-install-root-input", "D:\\Distros");
    f.click(cx, "nav-tasks");
    f.wait_for(cx, "install-location-leave-discard");
    f.click(cx, "install-location-leave-discard");
    f.wait_for(cx, "tasks-view");
    f.click(cx, "nav-settings");
    assert_value(&f, cx, "settings-install-root-input", "D:\\External");
    f.type_into(cx, "settings-install-root-input", "D:\\Saved Distros");
    f.click(cx, "settings-wslconfig-tab");
    f.wait_for(cx, "install-location-leave-save");
    f.click(cx, "install-location-leave-save");
    f.wait_for(cx, "config-wslconfig-wsl2.memory-input");
    assert_eq!(
        installed_location(&f, cx),
        Some(PathBuf::from("D:\\Saved Distros"))
    );
    assert!(f.host.install_locations().calls().is_empty());
    assert!(!is_dirty(&f, cx));
}

#[gpui_kit::test]
fn install_location_and_wslconfig_synchronize_in_both_directions_without_overwriting_dirty_source(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    let f = fixture_lg(cx);
    let original = "[general]\ndistributionInstallPath = \"D:\\\\Original\"\n";
    let next = "[general]\ndistributionInstallPath = \"D:\\\\Next\"\n";
    let final_source = "[general]\ndistributionInstallPath = \"D:\\\\Final\"\n";
    let set_both = |content: &str| {
        f.host.wsl_config().set_response(Some(
            WslConfigDocument::from_bytes(content.as_bytes().to_vec()).unwrap(),
        ));
        f.set_host_config(ConfigFormat::WslConfig, content);
    };
    set_both(original);
    set_install_location(&f, cx, "D:\\Original");
    let s = stores(&f, cx);
    s.wsl().update(cx, |s, cx| {
        s.apply_snapshot(RefreshEpoch::new(1), Ok(wsl_snapshot(vec![])), cx);
    });
    f.click(cx, "nav-settings");
    f.wait_for(cx, "settings-install-root-input");
    f.click(cx, "settings-wslconfig-tab");
    f.wait_for(cx, "config-wslconfig-wsl2.memory-input");
    edit_source(&f, cx, next);
    set_install_location(&f, cx, "D:\\External");
    assert_source_eq(&f, cx, "Source", next);
    set_both(next);
    f.click(cx, "config-save");
    wait_clean(&f, cx, "source install location save");
    f.click(cx, "settings-general-tab");
    assert_value(&f, cx, "settings-install-root-input", "D:\\Next");
    f.type_into(cx, "settings-install-root-input", "D:\\Final");
    f.wait_for_button(cx, "settings-install-root-save");
    set_both(final_source);
    f.click(cx, "settings-install-root-save");
    wait_clean(&f, cx, "general install location save");
    f.click(cx, "settings-wslconfig-tab");
    wait_source_eq(&f, cx, final_source, "reloaded source after General save");
    assert_eq!(
        f.host.install_locations().calls(),
        vec![PathBuf::from("D:\\Final")]
    );
    assert_eq!(
        s.tasks().read_with(cx, |t, _| {
            t.records()
                .iter()
                .filter(|r| r.kind == TaskKind::ConfigWrite && r.state == TaskState::Succeeded)
                .count()
        }),
        2
    );
    assert!(f.wsl.actions().calls().is_empty());
}

#[gpui_kit::test]
fn external_host_editor_keeps_the_local_draft_until_reload_is_explicitly_accepted(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    let f = fixture(cx);
    open_wslconfig(&f, cx, "[wsl2]\nmemory=4G\n");
    f.type_into(cx, "config-wslconfig-wsl2.memory-input", "6G");
    f.click(cx, "config-external");
    f.wait_until(cx, "external editor open", |_| {
        f.host.host_config_edits().calls() == vec![HostConfigKind::WslConfig]
    });
    f.wait_for_button(cx, "config-reload");
    assert!(is_dirty(&f, cx));
    let external = "[wsl2]\nmemory=8G # external\n";
    f.set_host_config(ConfigFormat::WslConfig, external);
    f.click(cx, "config-reload");
    f.wait_for(cx, "config-leave-discard");
    f.press(cx, "escape");
    f.click(cx, "config-source");
    assert_source_eq(&f, cx, "Source", "[wsl2]\nmemory=6G\n");
    assert_contained(
        &f,
        cx,
        "config-editor",
        &["config-toolbar", "config-source-editor"],
    );
    f.click(cx, "config-reload");
    f.wait_for(cx, "config-leave-discard");
    f.click(cx, "config-leave-discard");
    wait_source_eq(&f, cx, external, "external disk version reload");
    assert!(f.host.host_config_saves().calls().is_empty());
    assert!(f.wsl.actions().calls().is_empty());
}

#[gpui_kit::test]
fn resetting_defaults_requires_confirmation_and_repairs_invalid_yaml_through_the_save_port(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    for dims in SIZES {
        let f = fixture_at(cx, LocalePreference::En, dims);
        let original = "session:\n  storagePath: 'D:\\Original'\ncredentialStore: file\n";
        open_wslc_settings(&f, cx, original);
        edit_source(&f, cx, "session: @\n");
        assert_contained(
            &f,
            cx,
            "config-toolbar",
            &[
                "config-save",
                "config-more",
                "config-backups",
                "config-external",
            ],
        );
        let open_reset = |f: &UiFixture, cx: &mut TestAppContext| {
            f.click(cx, "config-more");
            f.press(cx, "down");
            f.press(cx, "enter");
            f.wait_for(cx, "config-reset-confirm");
        };
        open_reset(&f, cx);
        f.roundtrip_dialog(
            cx,
            &[
                ("config-reset-cancel", "Cancel", "取消"),
                ("config-reset-confirm", "Reset", "恢复默认"),
            ],
        );
        f.press(cx, "escape");
        assert!(f.host.host_config_saves().calls().is_empty());
        assert_source_eq(&f, cx, "Source", "session: @\n");
        open_reset(&f, cx);
        f.click(cx, "config-reset-confirm");
        wait_clean(&f, cx, "configuration defaults saved");
        let writes = f.host.host_config_saves().calls();
        assert_eq!(writes[0].1.bytes(), Some(original.as_bytes()));
        assert!(writes[0].2.starts_with(b"# wslc user settings\n"));
        let document = WslcSettingsDocument::from_bytes(writes[0].2.clone()).unwrap();
        for setting in WslcSetting::ALL {
            assert_eq!(document.value(setting).unwrap(), None);
        }
        assert!(document.unknown_paths().unwrap().is_empty());
        assert_no_actions(&f);
        f.close(cx);
    }
}

#[gpui_kit::test]
fn runtime_configuration_shows_a_persistent_scoped_stop_banner_and_install_path_changes_do_not(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    let f = fixture(cx);
    let mut snapshot = wsl_snapshot(vec![distro(
        "Ubuntu",
        DistroState::Running,
        "restart-test",
        f.dir.path().into(),
    )]);
    f.wsl.discovery().set_response(snapshot.clone());
    f.set_host_config(ConfigFormat::WslConfig, "[wsl2]\nmemory=4G\n");
    f.click(cx, "nav-wsl");
    f.wait_for(cx, "wsl-name-Ubuntu");
    f.click(cx, "nav-settings");
    f.click(cx, "settings-wslconfig-tab");
    f.wait_for(cx, "config-wslconfig-wsl2.memory-input");
    edit_source(
        &f,
        cx,
        "[wsl2]\nmemory=4G\n[general]\ndistributionInstallPath=\"D:\\\\Next\"\n",
    );
    f.click(cx, "config-save");
    wait_clean(&f, cx, "install path only save");
    assert_absent(&f, cx, "config-restart-banner");
    f.type_into(
        cx,
        "config-source-editor",
        "[wsl2]\nmemory=6G\n[general]\ndistributionInstallPath=\"D:\\\\Next\"\n",
    );
    f.click(cx, "config-save");
    f.wait_for_button(cx, "config-restart-apply");
    assert!(f.wsl.actions().calls().is_empty());
    let lock = acquire_lock(
        cx,
        900,
        TaskKind::DistroMigration,
        [
            ResourceLock::WslGlobalShared,
            ResourceLock::WslDistroExclusive("Ubuntu".into()),
        ],
    );
    assert_disabled(&f, cx, "config-restart-apply", true);
    drop(lock);
    f.wait_for_button(cx, "config-restart-apply");
    f.click(cx, "config-restart-apply");
    f.wait_for(cx, "wsl-dialog-confirm");
    f.press(cx, "escape");
    assert!(f.wsl.actions().calls().is_empty());
    f.wsl
        .actions()
        .fail_next(DomainError::new(ErrorKind::CommandFailed));
    f.click(cx, "config-restart-apply");
    f.wait_for(cx, "wsl-dialog-confirm");
    f.click(cx, "wsl-dialog-confirm");
    f.wait_for(cx, "config-restart-error");
    assert_visible(&f, cx, "config-restart-banner");
    snapshot.distros[0].state = DistroState::Stopped;
    f.wsl.set_snapshot_after_action(snapshot);
    f.wait_for_button(cx, "config-restart-apply");
    f.click(cx, "config-restart-apply");
    f.wait_for(cx, "wsl-dialog-confirm");
    f.click(cx, "wsl-dialog-confirm");
    wait_restart_cleared(
        &f,
        cx,
        "configuration restart banner cleared after shutdown",
    );
    assert_eq!(f.wsl.actions().calls().len(), 2);
    assert!(
        f.wsl
            .actions()
            .calls()
            .iter()
            .all(|a| matches!(a, WslAction::Shutdown))
    );
    assert!(f.wslc.actions().calls().is_empty());
}

#[gpui_kit::test]
fn guest_configuration_restart_is_limited_to_its_registered_distro(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let f = fixture_lg(cx);
    let mut snapshot = wsl_snapshot(vec![
        distro(
            "Ubuntu",
            DistroState::Running,
            "guest-restart-ubuntu",
            f.dir.path().join("Ubuntu"),
        ),
        distro(
            "Debian",
            DistroState::Running,
            "guest-restart-debian",
            f.dir.path().join("Debian"),
        ),
    ]);
    f.wsl.discovery().set_response(snapshot.clone());
    f.wsl
        .distro_config_loads()
        .set_response(Some(snap(ConfigFormat::WslConf, "[boot]\nsystemd=false\n")));
    open_distro_config(&f, cx, "wsl-name-Ubuntu");
    f.wait_for(cx, "config-distro-user.default-input");
    edit_source(&f, cx, "[boot]\nsystemd=true\n");
    f.click(cx, "config-save");
    f.wait_for_button(cx, "config-restart-apply");
    assert_label(&f, cx, "config-restart-apply", "Stop distro");
    let lock = acquire_lock(
        cx,
        990,
        TaskKind::DistroMigration,
        [
            ResourceLock::WslGlobalShared,
            ResourceLock::WslDistroExclusive("Debian".into()),
        ],
    );
    assert_disabled(&f, cx, "config-restart-apply", false);
    drop(lock);
    snapshot.distros[0].state = DistroState::Stopped;
    f.wsl.set_snapshot_after_action(snapshot);
    f.click(cx, "config-restart-apply");
    f.wait_for(cx, "wsl-dialog-confirm");
    assert!(f.wsl.actions().calls().is_empty());
    f.click(cx, "wsl-dialog-confirm");
    wait_restart_cleared(&f, cx, "guest restart marker cleared");
    assert_eq!(
        f.wsl.actions().calls(),
        vec![WslAction::Stop("Ubuntu".into())]
    );
    assert!(f.wslc.actions().calls().is_empty());
}

#[gpui_kit::test]
fn wslc_configuration_stop_confirmation_tracks_session_locks(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let f = fixture(cx);
    let mut snapshot = wslc_snapshot(
        WslcEnvironment::Ready,
        vec![active_session("session-a", Some(101))],
    );
    f.wslc.discovery().set_response(snapshot.clone());
    f.wslc.resources().set_response(vec![
        WslcResource::new("session-a", WslcResourceKind::Container, "web-id", "web")
            .with_properties(
                serde_json::from_value(serde_json::json!({"State": "running"})).unwrap(),
            ),
    ]);
    open_wslc_settings(&f, cx, "session:\n  cpuCount: 2\n");
    f.type_into(cx, "config-wslc-session.cpuCount-input", "1");
    f.click(cx, "config-save");
    f.wait_for_button(cx, "config-restart-apply-session-a");
    f.click(cx, "config-restart-apply-session-a");
    f.wait_for_button(cx, "config-session-stop-confirm");
    f.inspect(cx, |w, _| {
        assert_eq!(
            w.find_by_label(&wsldesktop_ui::tr!("config.affected_containers"))
                .value(),
            Some("web")
        );
        contained(
            w,
            "config-session-stop-view",
            &["config-session-stop-cancel", "config-session-stop-confirm"],
        );
    });
    let lock = acquire_lock(
        cx,
        1200,
        TaskKind::WslcPull,
        [ResourceLock::WslcSessionShared("session-a".into())],
    );
    cx.run_until_parked();
    assert_disabled(&f, cx, "config-session-stop-confirm", true);
    f.press(cx, "enter");
    assert!(f.wslc.actions().calls().is_empty());
    drop(lock);
    f.wait_for_button(cx, "config-session-stop-confirm");
    f.press(cx, "escape");
    assert!(f.wslc.actions().calls().is_empty());
    f.click(cx, "config-restart-apply-session-a");
    f.wait_for_button(cx, "config-session-stop-confirm");
    f.click(cx, "config-session-stop-confirm");
    f.wait_until(cx, "session termination", |_| {
        !f.wslc.actions().calls().is_empty()
    });
    assert_eq!(
        f.wslc.actions().calls(),
        vec![WslcAction::TerminateSession("session-a".into())]
    );
    snapshot.sessions[0].is_active = false;
    f.wslc.discovery().set_response(snapshot);
    refresh_wslc(&f, cx);
    wait_restart_cleared(&f, cx, "session restart marker cleared");
    assert!(f.wsl.actions().calls().is_empty());
}

#[gpui_kit::test]
fn wslc_restart_guidance_shows_all_sessions_and_rejects_replaced_runtimes(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let f = fixture_at(cx, LocalePreference::ZhCn, (1280., 800.));
    let mut snapshot = wslc_snapshot(
        WslcEnvironment::Ready,
        vec![
            active_session("session-a", Some(101)),
            active_session("session-b", Some(102)),
        ],
    );
    f.wslc.discovery().set_response(snapshot.clone());
    open_wslc_settings(&f, cx, "session:\n  cpuCount: 2\n");
    f.type_into(cx, "config-wslc-session.cpuCount-input", "1");
    f.click(cx, "config-save");
    f.wait_for_button(cx, "config-restart-apply-session-a");
    f.wait_for_button(cx, "config-restart-apply-session-b");
    assert_contained(
        &f,
        cx,
        "config-restart-banner",
        &[
            "config-restart-apply-session-a",
            "config-restart-apply-session-b",
        ],
    );
    f.click(cx, "config-restart-apply-session-a");
    f.wait_for_button(cx, "config-session-stop-confirm");
    snapshot.sessions[0].runtime_id = Some(201);
    f.wslc.discovery().set_response(snapshot);
    refresh_wslc(&f, cx);
    f.wait_until(cx, "replacement disables the old confirmation", |cx| {
        let mut disabled = false;
        f.inspect(cx, |w, _| {
            disabled = w.find("config-session-stop-confirm").disabled() == Some(true)
        });
        disabled
    });
    f.press(cx, "enter");
    assert!(f.wslc.actions().calls().is_empty());
    f.press(cx, "escape");
    assert_absent(&f, cx, "config-restart-apply-session-a");
    f.click(cx, "config-restart-apply-session-b");
    f.wait_for_button(cx, "config-session-stop-confirm");
    f.click(cx, "config-session-stop-confirm");
    f.wait_until(cx, "only the unchanged session stops", |_| {
        !f.wslc.actions().calls().is_empty()
    });
    assert_eq!(
        f.wslc.actions().calls(),
        vec![WslcAction::TerminateSession("session-b".into())]
    );
}

#[gpui_kit::test]
fn standby_configuration_respects_the_default_session_lock_and_credentials_apply_without_a_runtime_probe(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    let f = fixture(cx);
    f.wslc
        .discovery()
        .set_response(wslc_snapshot(WslcEnvironment::Standby, vec![]));
    open_wslc_settings(&f, cx, "session:\n  cpuCount: 2\n");
    f.type_into(cx, "config-wslc-session.cpuCount-input", "1");
    let lock = acquire_lock(
        cx,
        1300,
        TaskKind::WslcSessionStart,
        [ResourceLock::WslcSessionExclusive("wslc-cli-<USER>".into())],
    );
    f.click(cx, "config-save");
    f.wait_for(cx, "config-error");
    assert!(f.host.host_config_saves().calls().is_empty());
    drop(lock);
    f.click(cx, "config-save");
    wait_clean(&f, cx, "standby VM configuration saved");
    assert_absent(&f, cx, "config-restart-banner");
    let probes = f.wslc.discovery().calls().len();
    edit_source(&f, cx, "session:\n  cpuCount: 1\ncredentialStore: file\n");
    confirm_save(
        &f,
        cx,
        "config-warning-save",
        "credential-only change saved",
    );
    assert_eq!(f.wslc.discovery().calls().len(), probes);
    assert_eq!(f.wslc.registry_index().calls().len(), 1);
    assert_absent(&f, cx, "config-restart-banner");
    assert!(f.wslc.resources().calls().is_empty());
    assert!(f.wslc.actions().calls().is_empty());
}

#[gpui_kit::test]
fn configuration_runtime_probe_failure_preserves_the_save_and_can_be_refreshed_in_both_locales(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    for locale in LOCALES {
        for dims in SIZES {
            let f = fixture_at(cx, locale, dims);
            open_wslc_settings(&f, cx, "session:\n  cpuCount: 2\n");
            f.wait_until(cx, "initial read-only runtime probe", |_| {
                f.wslc.discovery().calls().len() == 1
            });
            f.wslc
                .discovery()
                .fail_next(DomainError::new(ErrorKind::CommandFailed));
            f.type_into(cx, "config-wslc-session.cpuCount-input", "1");
            f.click(cx, "config-save");
            f.wait_for_button(cx, "config-restart-apply");
            assert!(!is_dirty(&f, cx));
            assert_label(
                &f,
                cx,
                "config-restart-apply",
                &wsldesktop_ui::tr!("config.refresh_session_state"),
            );
            assert_contained(
                &f,
                cx,
                "config-editor",
                &[
                    "config-toolbar",
                    "config-restart-banner",
                    "config-form-scroll",
                ],
            );
            f.wslc.discovery().set_response(wslc_snapshot(
                WslcEnvironment::Ready,
                vec![active_session("session-a", Some(101))],
            ));
            f.click(cx, "config-restart-apply");
            f.wait_for_button(cx, "config-restart-apply-session-a");
            f.click(cx, "config-restart-apply-session-a");
            f.wait_for_button(cx, "config-session-stop-confirm");
            f.inspect(cx, |w, _| {
                assert_contained_separate(
                    w,
                    "config-session-stop-view",
                    &["config-session-stop-confirm", "config-session-stop-cancel"],
                );
            });
            f.wslc
                .actions()
                .fail_next(DomainError::new(ErrorKind::CommandFailed));
            f.click(cx, "config-session-stop-confirm");
            f.wait_for(cx, "config-restart-error");
            assert_visible(&f, cx, "config-restart-banner");
            assert_eq!(f.host.host_config_saves().calls().len(), 1);
            assert!(f.wsl.actions().calls().is_empty());
        }
    }
}

#[gpui_kit::test]
fn guest_external_editor_uses_a_copy_and_loads_edits_through_the_shared_draft(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    for locale in LOCALES {
        for dims in SIZES {
            let f = fixture_at(cx, locale, dims);
            f.wsl.discovery().set_response(wsl_snapshot(vec![distro(
                "Ubuntu",
                DistroState::Running,
                "guest-copy-test",
                f.dir.path().join("Ubuntu"),
            )]));
            f.wsl.distro_config_loads().set_response(Some(snap(
                ConfigFormat::WslConf,
                "# keep\n[network]\nhostname=original\n",
            )));
            open_distro_config(&f, cx, "wsl-name-Ubuntu");
            f.wait_for_button(cx, "config-external");
            edit_source(&f, cx, "# keep\n[network]\nhostname=local\n");
            let path = f
                .dir
                .path()
                .join("config-edit-copies")
                .join("guest-edit.conf");
            f.host.guest_config_copies().set_response(path.clone());
            f.click(cx, "config-external");
            f.wait_for_button(cx, "config-load-copy");
            assert_eq!(f.host.paths().calls(), vec![path]);
            assert_eq!(
                f.host.guest_config_copies().calls()[0],
                (
                    f.dir.path().join("config-edit-copies"),
                    "# keep\n[network]\nhostname=local\n".into()
                )
            );
            f.inspect(cx, |w, _| {
                contained(
                    w,
                    "config-editor",
                    &["config-toolbar", "config-edit-copy", "config-source-editor"],
                );
                separate(w, &["config-edit-copy", "config-source-editor"]);
            });
            assert!(f.wsl.distro_config_saves().calls().is_empty());
            f.host.guest_copy_loads().set_response(Some(
                ConfigSnapshot::from_bytes(
                    ConfigFormat::WslConf,
                    Some(b"\xef\xbb\xbf# keep\r\n[network]\r\nhostname=external\r\n".to_vec()),
                )
                .unwrap(),
            ));
            f.click(cx, "config-load-copy");
            f.wait_for(cx, "config-leave-cancel");
            f.press(cx, "escape");
            assert!(is_dirty(&f, cx));
            f.click(cx, "config-form");
            assert_value(&f, cx, "config-distro-network.hostname-input", "local");
            f.click(cx, "config-load-copy");
            f.wait_for(cx, "config-leave-discard");
            f.click(cx, "config-leave-discard");
            f.wait_for(cx, "config-source-editor");
            assert!(is_dirty(&f, cx));
            f.click(cx, "config-save");
            wait_clean(
                &f,
                cx,
                "copied guest edits saved through the original CAS snapshot",
            );
            let saves = f.wsl.distro_config_saves().calls();
            assert_eq!(saves.len(), 1);
            assert_eq!(
                saves[0].1.bytes(),
                Some(b"# keep\n[network]\nhostname=original\n".as_slice())
            );
            assert_eq!(saves[0].2, b"# keep\n[network]\nhostname=external\n");
            assert_eq!(f.wsl.distro_config_loads().calls().len(), 1);
            assert!(f.host.host_config_saves().calls().is_empty());
        }
    }
}

#[gpui_kit::test]
fn degraded_wslc_settings_keep_host_configuration_editable_without_waking_workloads(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    for locale in LOCALES {
        for dims in SIZES {
            for environment in [
                WslcEnvironment::NotInstalled,
                WslcEnvironment::UnsupportedVersion,
                WslcEnvironment::ServiceUnavailable,
                WslcEnvironment::DisabledByPolicy,
                WslcEnvironment::PermissionDenied,
            ] {
                let f = fixture_at(cx, locale, dims);
                let mut snapshot = WslcSnapshot::new(environment);
                snapshot.version = Some("3.0.0".into());
                f.wslc.discovery().set_response(snapshot);
                open_host_config(
                    &f,
                    cx,
                    ConfigFormat::WslcSettings,
                    "session:\n  cpuCount: 2\n",
                    "settings-wslc-tab",
                    "config-wslc-environment",
                );
                f.wait_for(cx, "config-wslc-session.cpuCount-input");
                assert_eq!(f.wslc.discovery().calls().len(), 1);
                assert_contained(
                    &f,
                    cx,
                    "config-editor",
                    &[
                        "config-toolbar",
                        "config-wslc-environment",
                        "config-form-scroll",
                    ],
                );
                assert_disabled(&f, cx, "config-wslc-session.cpuCount-input", false);
                f.type_into(cx, "config-wslc-session.cpuCount-input", "1");
                f.click(cx, "config-save");
                wait_clean(&f, cx, "offline host configuration save");
                assert_eq!(f.host.host_config_saves().calls().len(), 1);
                assert!(f.wslc.resources().calls().is_empty());
                assert_no_actions(&f);
            }
        }
    }
}

#[gpui_kit::test]
fn service_failure_safe_mode_prepares_a_preserved_draft_before_an_explicit_save(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    for locale in LOCALES {
        for dims in SIZES {
            for build in [19045, 22621] {
                let f = fixture_at(cx, locale, dims);
                let mut snapshot = WslSnapshot::default();
                snapshot.environment = WslEnvironment::ServiceUnavailable;
                f.wsl.discovery().set_response(snapshot);
                f.host.windows_builds().set_response(build);
                let original = "# keep\n[wsl2]\nmemory=4GB\nunknown=untouched\n";
                f.set_host_config(ConfigFormat::WslConfig, original);
                let s = stores(&f, cx);
                refresh_wsl(&f, cx);
                f.wait_until(cx, "service failure snapshot", |cx| {
                    s.wsl().read_with(cx, |s, _| {
                        s.snapshot().environment == WslEnvironment::ServiceUnavailable
                    })
                });
                f.click(cx, "nav-settings");
                f.click(cx, "settings-wslconfig-tab");
                if build < 22000 {
                    f.wait_for(cx, "config-safe-mode");
                    assert_disabled(&f, cx, "config-safe-mode", true);
                    assert!(!is_dirty(&f, cx));
                    continue;
                }
                f.wait_for_button(cx, "config-safe-mode");
                assert_contained(
                    &f,
                    cx,
                    "config-editor",
                    &[
                        "config-toolbar",
                        "config-wsl-environment",
                        "config-form-scroll",
                    ],
                );
                f.click(cx, "config-safe-mode");
                assert!(is_dirty(&f, cx));
                assert!(f.host.host_config_saves().calls().is_empty());
                confirm_save(&f, cx, "config-warning-save", "safeMode draft saved");
                let saves = f.host.host_config_saves().calls();
                assert_eq!(saves[0].1.bytes(), Some(original.as_bytes()));
                let saved = ConfigDraft::new(
                    ConfigSnapshot::from_bytes(ConfigFormat::WslConfig, Some(saves[0].2.clone()))
                        .unwrap(),
                );
                assert_eq!(
                    saved.ini_value("wsl2", "safeMode").unwrap().as_deref(),
                    Some("true")
                );
                assert!(saved.source().starts_with("# keep\n[wsl2]\n"));
                assert!(saved.source().contains("memory=4GB\nunknown=untouched\n"));
                assert_no_actions(&f);
            }
        }
    }
}

#[gpui_kit::test]
fn general_save_failure_keeps_the_window_and_draft_until_close_is_retried(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for locale in LOCALES {
        for dims in SIZES {
            let f = fixture_at(cx, locale, dims);
            wait_wsl_install_path_ready(&f, cx);
            let s = stores(&f, cx);
            f.click(cx, "nav-settings");
            f.wait_for(cx, "settings-install-root-input");
            f.type_into(cx, "settings-install-root-input", "D:\\Saved Distros");
            assert!(!request_close(&f, cx));
            f.wait_for_button(cx, "install-location-leave-save");
            f.press(cx, "escape");
            assert!(cx.windows().contains(&f.handle));
            assert!(is_dirty(&f, cx));
            f.host
                .install_locations()
                .fail_next(DomainError::new(ErrorKind::CommandFailed));
            assert!(!request_close(&f, cx));
            f.click(cx, "install-location-leave-save");
            f.wait_for(cx, "settings-install-root-reload");
            assert!(cx.windows().contains(&f.handle));
            assert!(is_dirty(&f, cx));
            assert!(installed_location(&f, cx).is_none());
            assert_value(&f, cx, "settings-install-root-input", "D:\\Saved Distros");
            assert!(!request_close(&f, cx));
            f.wait_for_button(cx, "install-location-leave-save");
            f.click(cx, "install-location-leave-save");
            f.wait_until(cx, "successful save permits window close", |cx| {
                !cx.windows().contains(&f.handle)
            });
            assert_eq!(
                f.host.install_locations().calls(),
                vec![PathBuf::from("D:\\Saved Distros"); 2]
            );
            assert_eq!(
                installed_location(&f, cx),
                Some(PathBuf::from("D:\\Saved Distros"))
            );
            s.tasks().read_with(cx, |t, _| {
                assert!(t.records().iter().any(|r| r.kind == TaskKind::ConfigWrite && r.state == TaskState::Failed));
                assert!(t.records().iter().any(|r| r.kind == TaskKind::ConfigWrite && r.state == TaskState::Succeeded));
            });
            assert!(f.wsl.actions().calls().is_empty());
        }
    }
}

#[gpui_kit::test]
fn general_configuration_write_survives_window_destruction(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let f = fixture(cx);
    wait_wsl_install_path_ready(&f, cx);
    let s = stores(&f, cx);
    f.click(cx, "nav-settings");
    f.wait_for(cx, "settings-install-root-input");
    f.type_into(cx, "settings-install-root-input", "D:\\Saved Distros");
    f.wait_for_button(cx, "settings-install-root-save");
    f.inspect(cx, |w, cx| {
        w.click("settings-install-root-save", cx);
        let tasks = s.tasks().read(cx);
        assert!(tasks.is_quit_blocked());
        assert!(
            tasks
                .records()
                .iter()
                .any(|r| r.kind == TaskKind::ConfigWrite && r.state == TaskState::Running)
        );
        w.remove_window();
    });
    wait_config_write_done(
        &f,
        cx,
        "General configuration completion after window destruction",
    );
    assert_eq!(
        f.host.install_locations().calls(),
        vec![PathBuf::from("D:\\Saved Distros")]
    );
    assert_eq!(
        installed_location(&f, cx),
        Some(PathBuf::from("D:\\Saved Distros"))
    );
    assert!(f.wsl.actions().calls().is_empty());
}

#[gpui_kit::test]
fn networking_mode_form_respects_windows_and_wsl_version_requirements(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for (build, version, disabled) in [
        (19045, "3.0.5", true),
        (22000, "3.0.5", true),
        (22621, "1.2.5", true),
        (22621, "3.0.5", false),
    ] {
        let f = fixture(cx);
        let mut snapshot = wsl_snapshot(vec![]);
        snapshot.version = Some(version.into());
        f.wsl.discovery().set_response(snapshot);
        f.host.windows_builds().set_response(build);
        let s = stores(&f, cx);
        refresh_wsl(&f, cx);
        f.wait_until(cx, "WSL version loaded", |cx| {
            s.wsl()
                .read_with(cx, |s, _| s.snapshot().version.as_deref() == Some(version))
        });
        open_wslconfig(&f, cx, "[wsl2]\nnetworkingMode=nat\n");
        f.wait_until(cx, "Windows build loaded", |_| {
            !f.host.windows_builds().calls().is_empty()
        });
        assert_disabled(
            &f,
            cx,
            "config-wslconfig-wsl2.networkingMode-input",
            disabled,
        );
        assert!(!is_dirty(&f, cx));
        assert!(f.wsl.actions().calls().is_empty());
    }
}

#[gpui_kit::test]
fn healthy_configuration_safe_mode_requires_recovery_warning_confirmation(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let f = fixture_lg(cx);
    f.wsl.discovery().set_response(wsl_snapshot(vec![]));
    f.host.windows_builds().set_response(22621);
    let s = stores(&f, cx);
    refresh_wsl(&f, cx);
    f.wait_until(cx, "healthy WSL snapshot", |cx| {
        s.wsl()
            .read_with(cx, |s, _| s.snapshot().environment == WslEnvironment::Ready)
    });
    open_wslconfig(&f, cx, "# keep\n[wsl2]\nsafeMode=false\n");
    edit_source(&f, cx, "# keep\n[wsl2]\nsafeMode=true\n");
    f.click(cx, "config-save");
    f.wait_for(cx, "config-warning-save");
    assert!(f.host.host_config_saves().calls().is_empty());
    f.press(cx, "escape");
    assert!(is_dirty(&f, cx));
    confirm_save(
        &f,
        cx,
        "config-warning-save",
        "confirmed recovery configuration",
    );
    assert_eq!(f.host.host_config_saves().calls().len(), 1);
    assert!(f.wsl.actions().calls().is_empty());
}

#[gpui_kit::test]
fn modern_desktop_shortcuts_and_direct_workspace_interactions_preserve_zero_wakeup(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    let f = fixture_lg(cx);
    setup_default_ubuntu(&f, cx, DistroState::Stopped);
    let s = stores(&f, cx);

    f.click(cx, "sidebar-search");
    assert_visible(&f, cx, "global-search");
    f.press(cx, "escape");
    assert_absent(&f, cx, "global-search");

    let initial_width = sidebar_width(&f, cx);
    f.press(cx, "ctrl-b");
    assert!(sidebar_width(&f, cx) < initial_width);
    f.press(cx, "ctrl-b");

    f.press(cx, "ctrl-4");
    assert_label(&f, cx, "page-title", "Tasks");
    f.press(cx, "ctrl-,");
    assert_label(&f, cx, "page-title", "Settings");

    f.click(cx, "toggle-theme");
    assert_ne!(
        s.settings()
            .read_with(cx, |s, _| s.preferences().theme_preference),
        ThemePreference::FollowSystem
    );
    f.click(cx, "settings-theme-system");
    assert_eq!(
        s.settings()
            .read_with(cx, |s, _| s.preferences().theme_preference),
        ThemePreference::FollowSystem
    );

    f.press(cx, "ctrl-2");
    f.wait_for(cx, "wsl-row-Ubuntu");
    assert_visible(&f, cx, "wsl-filter-bar");
    f.click(cx, "wsl-row-Ubuntu");
    f.wait_for(cx, "distro-details");
    assert_visible(&f, cx, "distro-details-terminal");
    assert_visible(&f, cx, "distro-details-toggle");
    f.press(cx, "alt-left");
    f.wait_for(cx, "wsl-row-Ubuntu");

    f.click(cx, "nav-images");
    assert_absent(&f, cx, "wslc-run");
    f.click(cx, "nav-containers");
    assert_visible(&f, cx, "wslc-run");

    assert!(f.wsl.actions().calls().is_empty());
}

#[gpui_kit::test]
fn task_history_alignment_and_responsive_settings_scale_with_window(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let mut ok = TaskRecord::new(
        TaskId::new(1),
        TaskKind::ConfigRead,
        TaskTarget::WslDistro("Debian".into()),
    );
    ok.state = TaskState::Succeeded;
    ok.created_at = 1_700_000_000_000;
    ok.finished_at = Some(1_700_000_060_000);

    let mut failed = TaskRecord::new(
        TaskId::new(2),
        TaskKind::WslcPull,
        TaskTarget::WslcSession("sandbox".into()),
    );
    failed.state = TaskState::Failed;
    failed.created_at = 1_700_000_120_000;
    failed.finished_at = Some(1_700_000_180_000);
    failed.error = Some(DomainError::new(ErrorKind::CommandFailed));

    let history = TaskHistory::new(vec![ok, failed]);
    let mut widths = Vec::new();
    for (w, h) in [(960., 620.), (1600., 900.)] {
        let f = UiFixture::new(cx, LocalePreference::ZhCn, w, h, history.clone());
        f.click(cx, "nav-tasks");
        // Let prepaint width synchronization settle.
        f.inspect(cx, |_, _| {});
        cx.run_until_parked();
        f.inspect(cx, |win, _| {
            let history_box = win.find("tasks-history").bounds();
            let col0_header = win.find(("task-column", 0_usize)).bounds();
            let col4_header = win.find(("col-header", 4_usize)).bounds();
            let task1 = win.find(("history-task", 1_u64)).bounds();
            let log_btn = win.find(("history-log", 1_u64)).bounds();
            let err_btn = win.find(("history-error", 2_u64)).bounds();

            // Column 0 text aligns flush with column 0 header (no stray disclosure spacer).
            assert!(
                (task1.origin.x - col0_header.origin.x).abs() <= px(1.5),
                "col 0 misaligned: task={} header={}",
                f32::from(task1.origin.x),
                f32::from(col0_header.origin.x)
            );
            // Column 4 buttons align identically across succeeded and failed rows.
            assert!(
                (log_btn.origin.x - err_btn.origin.x).abs() <= px(1.5),
                "col 4 action buttons misaligned: log={} error={}",
                f32::from(log_btn.origin.x),
                f32::from(err_btn.origin.x)
            );
            assert!(
                log_btn.origin.x >= col4_header.origin.x
                    && log_btn.right() <= col4_header.right() + px(1.),
                "col 4 button should stay within column 4 header bounds"
            );
            // Columns span the full table panel width when wide.
            let spanned = col4_header.right() - history_box.origin.x;
            assert!(
                spanned >= history_box.size.width - px(16.),
                "task history columns did not expand to fill panel: spanned={} panel={}",
                f32::from(spanned),
                f32::from(history_box.size.width)
            );
            // Millisecond timestamps format as 2023 dates, never +58918.
            let formatted = wsldesktop_ui::task::timestamp(1_700_000_060_000);
            assert!(formatted.starts_with("2023-11-"));
            assert_eq!(
                win.within("tasks-history")
                    .find_by_label(formatted.as_str())
                    .label(),
                Some(formatted.as_str())
            );
        });
        // Live resize in place (sidebar collapse widens table, expand shrinks it back).
        let (mut before_span, mut wider_span, mut shrunk_span) = (px(0.), px(0.), px(0.));
        f.inspect(cx, |win, _| {
            let box_x = win.find("tasks-history").bounds().origin.x;
            before_span = win.find(("col-header", 4_usize)).bounds().right() - box_x;
        });
        f.press(cx, "ctrl-b");
        f.inspect(cx, |_, _| {});
        cx.run_until_parked();
        f.inspect(cx, |win, _| {
            let box_x = win.find("tasks-history").bounds().origin.x;
            wider_span = win.find(("col-header", 4_usize)).bounds().right() - box_x;
        });
        f.press(cx, "ctrl-b");
        f.inspect(cx, |_, _| {});
        cx.run_until_parked();
        f.inspect(cx, |win, _| {
            let box_x = win.find("tasks-history").bounds().origin.x;
            shrunk_span = win.find(("col-header", 4_usize)).bounds().right() - box_x;
        });
        assert!(wider_span > before_span + px(80.));
        assert!((shrunk_span - before_span).abs() <= px(4.));

        f.click(cx, "nav-settings");
        f.wait_for(cx, "settings-appearance-panel");
        let (mut general_w, mut about_w, mut form_w) = (px(0.), px(0.), px(0.));
        f.inspect(cx, |win, _| {
            let scroll = win.find("settings-general-scroll").bounds();
            let panel = win.find("settings-appearance-panel").bounds();
            assert!(
                panel.size.width >= scroll.size.width - px(40.),
                "settings panel should follow viewport width: panel={} scroll={}",
                f32::from(panel.size.width),
                f32::from(scroll.size.width)
            );
            general_w = panel.size.width;
        });
        f.click(cx, "settings-about-tab");
        f.wait_for(cx, "settings-about");
        f.inspect(cx, |win, _| {
            let scroll = win.find("settings-about-scroll").bounds();
            let about = win.find("settings-about").bounds();
            assert!(
                about.size.width >= scroll.size.width - px(32.),
                "about panel should follow viewport width: about={} scroll={}",
                f32::from(about.size.width),
                f32::from(scroll.size.width)
            );
            about_w = about.size.width;
        });
        open_wslconfig(&f, cx, "[wsl2]\nmemory=4GB\n");
        f.inspect(cx, |win, _| {
            let scroll = win.find("config-form-scroll").bounds();
            let advanced = win.find("config-advanced-section").bounds();
            assert!(
                advanced.size.width >= scroll.size.width - px(8.),
                "config form should follow viewport width: advanced={} scroll={}",
                f32::from(advanced.size.width),
                f32::from(scroll.size.width)
            );
            form_w = advanced.size.width;
        });
        widths.push((general_w, about_w, form_w));
    }
    assert!(widths[1].0 > widths[0].0 + px(400.));
    assert!(widths[1].1 > widths[0].1 + px(400.));
    assert!(widths[1].2 > widths[0].2 + px(400.));
}
