use gpui_kit::{
    AnyWindowHandle, App, AppContext, Bounds, Entity, Render, Role, Size, TestAppContext, Window,
    WindowBounds, WindowOptions, px, size,
    test::{TestQueryExt, TestWindowExt},
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread::{self, ThreadId},
    time::{Duration, Instant},
};
use wsldesktop_app::{MainWindowView, coordinator::AppCoordinator, services::AppServices};
use wsldesktop_core::{
    app_data_dir::{AppDataDir, AppDataDirOptions, AppDataSource},
    configuration::{ConfigFormat, ConfigSnapshot},
    ports::{HostIntegration, HostTelemetryPort, UpdateCheckerPort, WslGateway, WslcGateway},
    settings::{AppSettings, LocalePreference},
    task::TaskHistory,
    test_support::*,
};

static SEQUENCE: AtomicU64 = AtomicU64::new(0);
static UI_LOCK: (Mutex<Option<(ThreadId, usize)>>, Condvar) = (Mutex::new(None), Condvar::new());

pub struct UiGuard;

impl Drop for UiGuard {
    fn drop(&mut self) {
        let mut state = UI_LOCK
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((owner, depth)) = *state
            && owner == thread::current().id()
        {
            if depth <= 1 {
                *state = None;
                UI_LOCK.1.notify_one();
            } else {
                *state = Some((owner, depth - 1));
            }
        }
    }
}

pub fn lock_ui() -> UiGuard {
    let me = thread::current().id();
    let mut state = UI_LOCK
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    loop {
        match *state {
            None => {
                *state = Some((me, 1));
                return UiGuard;
            }
            Some((owner, depth)) if owner == me => {
                *state = Some((me, depth + 1));
                return UiGuard;
            }
            Some(_) => {
                state = UI_LOCK
                    .1
                    .wait(state)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
        }
    }
}

pub struct TestDir {
    path: PathBuf,
    _guard: UiGuard,
}

impl TestDir {
    pub fn new() -> Self {
        let guard = lock_ui();
        let path = std::env::temp_dir().join(format!(
            "wsldesktop-test-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self {
            path: path.canonicalize().unwrap(),
            _guard: guard,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn data_dir(&self, source: AppDataSource) -> AppDataDir {
        let options = AppDataDirOptions::new(self.path(), self.path());
        let options = match source {
            AppDataSource::CommandLine => options.with_cli_path(self.path()),
            AppDataSource::Environment => options.with_env_path(self.path()),
            AppDataSource::Portable => options.with_portable_flag(true),
            AppDataSource::LocalAppData => options,
        };
        AppDataDir::resolve(&options).unwrap()
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        if self.path.parent() == Some(std::env::temp_dir().canonicalize().unwrap().as_path()) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

pub struct OtherWindow;

impl Render for OtherWindow {
    fn render(
        &mut self,
        _: &mut Window,
        _: &mut gpui_kit::Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        gpui_kit::div()
    }
}

pub fn wait_until(
    cx: &mut TestAppContext,
    description: &str,
    mut ready: impl FnMut(&mut TestAppContext) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.executor().advance_clock(Duration::from_millis(10));
        cx.run_until_parked();
        if ready(cx) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "Timed out waiting for {description}"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

pub fn wait_app(cx: &mut TestAppContext, mut ready: impl FnMut(&App) -> bool) {
    wait_until(cx, "app condition", |cx| cx.read(|cx| ready(cx)));
}

pub fn contained(window: &Window, parent: &'static str, children: &[&'static str]) {
    let bounds = window.find(parent).bounds();
    for child in children {
        let rect = window.find(*child).bounds();
        assert!(
            rect.size.width > px(0.) && rect.size.height > px(0.),
            "{child}: {rect:?}"
        );
        assert!(
            rect.left() >= bounds.left()
                && rect.right() <= bounds.right()
                && rect.top() >= bounds.top()
                && rect.bottom() <= bounds.bottom(),
            "{child}: {rect:?} outside {parent}: {bounds:?}"
        );
    }
}

pub fn separate(window: &Window, ids: &[&'static str]) {
    for (ix, left) in ids.iter().enumerate() {
        let a = window.find(*left).bounds();
        for right in &ids[ix + 1..] {
            let b = window.find(*right).bounds();
            assert!(
                a.right() <= b.left()
                    || b.right() <= a.left()
                    || a.bottom() <= b.top()
                    || b.bottom() <= a.top(),
                "{left} overlaps {right}: {a:?}, {b:?}"
            );
        }
    }
}

pub fn roundtrip_with_layout(
    handle: AnyWindowHandle,
    coordinator: &Entity<AppCoordinator>,
    cx: &mut TestAppContext,
    controls: &[(&'static str, &'static str, &'static str)],
    mut layout: impl FnMut(&mut Window),
) {
    let settings = coordinator.read_with(cx, |c, _| c.stores().settings().clone());
    for locale in [
        LocalePreference::ZhCn,
        LocalePreference::En,
        LocalePreference::ZhCn,
        LocalePreference::En,
    ] {
        settings.update(cx, |store, cx| {
            let mut prefs = store.preferences().clone();
            prefs.locale_preference = locale;
            store.set_preferences(prefs, cx);
        });
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let mut dialog = window.find_all_by_role(Role::Dialog);
            dialog.extend(window.find_all_by_role(Role::AlertDialog));
            assert_eq!(dialog.len(), 1);
            let bounds = dialog[0].bounds();
            let viewport = window.find("main-window").bounds();
            assert!(bounds.size.width > px(0.) && bounds.size.height > px(0.));
            assert!(bounds.left() >= viewport.left() && bounds.right() <= viewport.right());
            assert!(bounds.top() >= viewport.top() && bounds.bottom() <= viewport.bottom());
            for (id, en, zh) in controls {
                let control = window.find(*id);
                let rect = control.bounds();
                assert_eq!(
                    control.label(),
                    Some(if locale == LocalePreference::En {
                        *en
                    } else {
                        *zh
                    }),
                    "{id}"
                );
                assert!(
                    rect.size.width > px(0.) && rect.size.height > px(0.),
                    "{id}"
                );
                assert!(
                    rect.left() >= bounds.left()
                        && rect.right() <= bounds.right()
                        && rect.top() >= bounds.top()
                        && rect.bottom() <= bounds.bottom(),
                    "{id}: {rect:?} outside {bounds:?}"
                );
            }
            let ids: Vec<_> = controls.iter().map(|(id, _, _)| *id).collect();
            separate(window, &ids);
            layout(window);
        })
        .unwrap();
    }
}

pub fn window_options(width: f32, height: f32) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            Default::default(),
            size(px(width), px(height)),
        ))),
        ..gpui_kit::component::TitleBar::window_options()
    }
}

pub fn open_test_window<V: Render>(
    cx: &mut TestAppContext,
    options: WindowOptions,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
) -> (AnyWindowHandle, Entity<V>) {
    let task = cx.update(|cx| gpui_kit::open_window(options, cx, build));
    cx.run_until_parked();
    let mut task = std::pin::pin!(task);
    match std::future::Future::poll(
        task.as_mut(),
        &mut std::task::Context::from_waker(std::task::Waker::noop()),
    ) {
        std::task::Poll::Ready(result) => result.unwrap(),
        std::task::Poll::Pending => panic!("open_window task did not finish"),
    }
}

pub struct ServiceSetup {
    pub source: AppDataSource,
    pub wsl: Arc<dyn WslGateway>,
    pub wslc: Arc<dyn WslcGateway>,
    pub host: Arc<dyn HostIntegration>,
    pub telemetry: Arc<dyn HostTelemetryPort>,
    pub updates: Arc<dyn UpdateCheckerPort>,
    pub settings: AppSettings,
    pub history: TaskHistory,
}

impl Default for ServiceSetup {
    fn default() -> Self {
        Self {
            source: AppDataSource::CommandLine,
            wsl: Arc::new(FakeWslGateway::default()),
            wslc: Arc::new(FakeWslcGateway::default()),
            host: Arc::new(FakeHostIntegration::default()),
            telemetry: Arc::new(FakeHostTelemetryPort::default()),
            updates: Arc::new(FakeUpdateCheckerPort::default()),
            settings: AppSettings::default(),
            history: TaskHistory::default(),
        }
    }
}

pub fn install_coordinator(
    cx: &mut TestAppContext,
    dir: &TestDir,
    setup: ServiceSetup,
) -> Entity<AppCoordinator> {
    let root = dir.data_dir(setup.source);
    cx.update(|cx| {
        AppCoordinator::install(
            AppServices::new(
                root,
                setup.wsl,
                setup.wslc,
                setup.host,
                setup.telemetry,
                setup.updates,
            ),
            setup.settings,
            setup.history,
            cx,
        )
    })
}

pub struct UiFixture {
    pub dir: TestDir,
    pub handle: AnyWindowHandle,
    pub view: Entity<MainWindowView>,
    pub coordinator: Entity<AppCoordinator>,
    pub wsl: Arc<FakeWslGateway>,
    pub wslc: Arc<FakeWslcGateway>,
    pub host: Arc<FakeHostIntegration>,
    pub updates: Arc<FakeUpdateCheckerPort>,
}

pub struct UiFixtureOptions {
    pub dir: TestDir,
    pub dimensions: Size<f32>,
    pub source: AppDataSource,
    pub settings: AppSettings,
    pub history: TaskHistory,
    pub wsl: Arc<FakeWslGateway>,
    pub wslc: Arc<FakeWslcGateway>,
    pub wslc_gateway: Option<Arc<dyn WslcGateway>>,
    pub host: Arc<FakeHostIntegration>,
    pub telemetry: Arc<dyn HostTelemetryPort>,
    pub updates: Arc<FakeUpdateCheckerPort>,
}

impl Default for UiFixtureOptions {
    fn default() -> Self {
        Self {
            dir: TestDir::new(),
            dimensions: size(960., 620.),
            source: AppDataSource::CommandLine,
            settings: AppSettings::default(),
            history: TaskHistory::default(),
            wsl: Arc::new(FakeWslGateway::default()),
            wslc: Arc::new(FakeWslcGateway::default()),
            wslc_gateway: None,
            host: Arc::new(FakeHostIntegration::default()),
            telemetry: Arc::new(FakeHostTelemetryPort::default()),
            updates: Arc::new(FakeUpdateCheckerPort::default()),
        }
    }
}

impl UiFixture {
    pub fn open(cx: &mut TestAppContext, opts: UiFixtureOptions) -> Self {
        cx.executor().allow_parking();
        cx.update(gpui_kit::init);
        cx.update(|cx| cx.set_reduce_motion(true));
        cx.update(wsldesktop_app::shell::init);
        let gateway: Arc<dyn WslcGateway> = opts.wslc_gateway.unwrap_or_else(|| opts.wslc.clone());
        let coordinator = install_coordinator(
            cx,
            &opts.dir,
            ServiceSetup {
                source: opts.source,
                wsl: opts.wsl.clone(),
                wslc: gateway,
                host: opts.host.clone(),
                telemetry: opts.telemetry,
                updates: opts.updates.clone(),
                settings: opts.settings,
                history: opts.history,
            },
        );
        let coordinator_for_window = coordinator.clone();
        let (handle, view) = open_test_window(
            cx,
            window_options(opts.dimensions.width, opts.dimensions.height),
            move |w, cx| cx.new(|cx| MainWindowView::new(coordinator_for_window, w, cx)),
        );
        Self {
            dir: opts.dir,
            handle,
            view,
            coordinator,
            wsl: opts.wsl,
            wslc: opts.wslc,
            host: opts.host,
            updates: opts.updates,
        }
    }

    pub fn new(
        cx: &mut TestAppContext,
        locale: LocalePreference,
        width: f32,
        height: f32,
        history: TaskHistory,
    ) -> Self {
        let mut settings = AppSettings::default();
        settings.locale_preference = locale;
        Self::open(
            cx,
            UiFixtureOptions {
                dimensions: size(width, height),
                settings,
                history,
                ..Default::default()
            },
        )
    }

    pub fn with_wslc(
        cx: &mut TestAppContext,
        locale: LocalePreference,
        dimensions: Size<f32>,
        history: TaskHistory,
        wslc: Arc<FakeWslcGateway>,
        gateway: Arc<dyn WslcGateway>,
    ) -> Self {
        Self::with_wslc_and_source(
            cx,
            locale,
            dimensions,
            history,
            wslc,
            gateway,
            AppDataSource::CommandLine,
        )
    }

    pub fn with_wslc_and_source(
        cx: &mut TestAppContext,
        locale: LocalePreference,
        dimensions: Size<f32>,
        history: TaskHistory,
        wslc: Arc<FakeWslcGateway>,
        gateway: Arc<dyn WslcGateway>,
        source: AppDataSource,
    ) -> Self {
        let mut settings = AppSettings::default();
        settings.locale_preference = locale;
        Self::open(
            cx,
            UiFixtureOptions {
                dimensions,
                source,
                settings,
                history,
                wslc,
                wslc_gateway: Some(gateway),
                ..Default::default()
            },
        )
    }

    pub fn inspect(&self, cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut App)) {
        cx.update_window(self.handle, |_, window, cx| {
            window.render_frame(cx);
            f(window, cx);
        })
        .unwrap();
    }

    pub fn click(&self, cx: &mut TestAppContext, id: &'static str) {
        self.inspect(cx, |window, cx| window.click(id, cx));
        cx.run_until_parked();
    }

    pub fn press(&self, cx: &mut TestAppContext, key: &str) {
        self.inspect(cx, |window, cx| window.press(key, cx));
        cx.run_until_parked();
    }

    pub fn type_into(&self, cx: &mut TestAppContext, id: &'static str, text: &str) {
        self.inspect(cx, |window, cx| {
            window.click(id, cx);
            window.press("ctrl-a", cx);
            window.input(text, cx);
        });
        cx.run_until_parked();
    }

    pub fn wait_for(&self, cx: &mut TestAppContext, id: &'static str) {
        self.wait_until(cx, id, |cx| {
            let mut visible = false;
            self.inspect(cx, |window, _| {
                visible = window.try_find(id).is_some_and(|el| el.visible());
            });
            visible
        });
    }

    pub fn wait_for_button(&self, cx: &mut TestAppContext, id: &'static str) {
        self.wait_until(cx, id, |cx| {
            let mut ready = false;
            self.inspect(cx, |window, _| {
                ready = window.try_find(id).is_some_and(|el| {
                    el.visible() && el.role() == Some(Role::Button) && el.disabled() != Some(true)
                });
            });
            ready
        });
    }

    pub fn wait_until(
        &self,
        cx: &mut TestAppContext,
        description: &str,
        ready: impl FnMut(&mut TestAppContext) -> bool,
    ) {
        wait_until(cx, description, ready);
    }

    pub fn set_locale(&self, cx: &mut TestAppContext, locale: LocalePreference) {
        let stores = self.coordinator.read_with(cx, |c, _| c.stores().clone());
        stores.settings().update(cx, |store, cx| {
            let mut settings = store.preferences().clone();
            settings.locale_preference = locale;
            store.set_preferences(settings, cx);
        });
        cx.run_until_parked();
    }

    pub fn set_host_config(&self, format: ConfigFormat, content: &str) {
        self.host.host_config_loads().set_response(Some(
            ConfigSnapshot::from_bytes(format, Some(content.as_bytes().to_vec())).unwrap(),
        ));
    }

    pub fn roundtrip_dialog(
        &self,
        cx: &mut TestAppContext,
        controls: &[(&'static str, &'static str, &'static str)],
    ) {
        roundtrip_with_layout(self.handle, &self.coordinator, cx, controls, |_| {});
    }

    pub fn close(&self, cx: &mut TestAppContext) {
        self.inspect(cx, |window, _| window.remove_window());
        cx.run_until_parked();
    }
}
