#![forbid(unsafe_code)]
#![cfg_attr(windows, windows_subsystem = "windows")]

use gpui_kit::component::{Theme, ThemeMode};
use std::{path::PathBuf, sync::Arc};
#[cfg(not(windows))]
use wsldesktop_adapters::bootstrap::BootstrapPorts;
use wsldesktop_app::{coordinator::AppCoordinator, desktop::DesktopRuntime, services::AppServices};
use wsldesktop_core::{
    app_data_dir::{AppDataDir, AppDataDirOptions},
    persistence::JsonStore,
    settings::{AppSettings, ThemePreference},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if wsldesktop_adapters::elevated::dispatch_elevated_helper(&args)? {
        return Ok(());
    }
    if args.len() == 1 && args[0] == "--shutdown-running" {
        let outcome = wsldesktop_adapters::instance::SingleInstance::shutdown_running(
            wsldesktop_core::instance::SINGLE_INSTANCE_NAMESPACE,
        )?;
        std::process::exit(outcome.exit_code());
    }
    wsldesktop_adapters::elevated::ensure_non_elevated_main()?;
    let mut autostart = false;
    let mut debug = false;
    let mut data_dir = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--autostart" && !autostart {
            autostart = true;
        } else if arg == "--log-level=debug" && !debug {
            debug = true;
        } else if arg == "--data-dir" && data_dir.is_none() {
            let path = args.next().ok_or("--data-dir requires a path")?;
            data_dir = Some(std::path::absolute(path)?);
        } else {
            return Err("unrecognized or duplicate CLI argument".into());
        }
    }
    let executable = std::env::current_exe()?;
    wsldesktop_adapters::update::cleanup_stale_portable_backup(&executable);
    let directory = executable.parent().ok_or("executable has no directory")?;
    let local_app_data =
        PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is unavailable")?);
    let mut options = AppDataDirOptions::new(directory, &local_app_data)
        .with_portable_flag(directory.join("portable.flag").is_file())
        .with_data_dir_exists(directory.join("data").is_dir());
    if let Some(path) = std::env::var_os("WSLDESKTOP_DATA_DIR") {
        options = options.with_env_path(std::path::absolute(path)?);
    }
    if let Some(path) = data_dir {
        options = options.with_cli_path(path);
    }
    let root = AppDataDir::resolve(&options)?;
    #[cfg(windows)]
    let identity = wsldesktop_core::instance::ActivationRequest::new(&executable, root.path());
    #[cfg(windows)]
    let instance = match wsldesktop_adapters::instance::SingleInstance::acquire(
        wsldesktop_core::instance::SINGLE_INSTANCE_NAMESPACE,
    )? {
        Some(instance) => instance,
        None => {
            wsldesktop_adapters::instance::SingleInstance::activate(
                wsldesktop_core::instance::SINGLE_INSTANCE_NAMESPACE,
                &identity,
            )?;
            return Ok(());
        }
    };
    #[cfg(windows)]
    let activations = instance.activation_requests();
    #[cfg(windows)]
    let shutdowns = instance.shutdown_requests();
    if let Err(error) = wsldesktop_adapters::startup::prepare_data_dir(&root) {
        wsldesktop_ui::i18n::init();
        let locale = wsldesktop_core::tray::EffectiveLocale::resolve(
            wsldesktop_core::settings::LocalePreference::FollowSystem,
            wsldesktop_adapters::locale::user_preferred_ui_languages(),
        );
        let title = wsldesktop_ui::tr!("settings.storage_unavailable", locale = locale.tag());
        let message = wsldesktop_ui::tr!(
            if root.is_portable() {
                "settings.portable_unwritable"
            } else {
                "settings.data_unwritable"
            },
            locale = locale.tag(),
            path = root.path().display(),
        );
        wsldesktop_adapters::startup::show_startup_error(&title, &message);
        return Err(Box::new(error));
    }
    let logs = wsldesktop_adapters::logging::SessionLogs::new(
        &root.path().join("logs"),
        if debug {
            wsldesktop_core::diagnostic::LogLevel::Debug
        } else {
            wsldesktop_core::diagnostic::LogLevel::Info
        },
    )?
    .install_global()?;
    let persistence = JsonStore::new(root.clone());
    let history = persistence.load_task_history()?;
    let window_state = persistence.load_window_state()?;
    #[cfg(windows)]
    let wsl: Arc<dyn wsldesktop_core::ports::WslGateway> =
        Arc::new(wsldesktop_adapters::wsl::NativeWslGateway::system()?);
    #[cfg(not(windows))]
    let wsl: Arc<dyn wsldesktop_core::ports::WslGateway> = Arc::new(BootstrapPorts);
    #[cfg(windows)]
    let wslc: Arc<dyn wsldesktop_core::ports::WslcGateway> =
        Arc::new(wsldesktop_adapters::wslc::NativeWslcGateway::system()?);
    #[cfg(not(windows))]
    let wslc: Arc<dyn wsldesktop_core::ports::WslcGateway> = Arc::new(BootstrapPorts);
    #[cfg(windows)]
    let host: Arc<dyn wsldesktop_core::ports::HostIntegration> =
        Arc::new(wsldesktop_adapters::host::NativeHostIntegration::system());
    #[cfg(not(windows))]
    let host: Arc<dyn wsldesktop_core::ports::HostIntegration> = Arc::new(BootstrapPorts);
    let config = host.load_wsl_config().and_then(|document| {
        document
            .map(|document| document.install_location())
            .transpose()
            .map(Option::flatten)
    });
    let default_root = config.as_ref().ok().and_then(Option::as_deref);
    let settings = persistence.load_settings(&AppSettings::new(&local_app_data, default_root))?;
    let warnings: Vec<_> = [
        settings.warning(),
        history.warning(),
        window_state.warning(),
    ]
    .into_iter()
    .flatten()
    .cloned()
    .collect();
    let config_error = config
        .err()
        .filter(|error| error.kind() != &wsldesktop_core::error::ErrorKind::UnsupportedCapability);
    let show_window = !autostart || !settings.value().autostart_start_minimized;
    let startup_registration = host.reconcile_app_autostart();
    let services = AppServices::new(
        root,
        wsl,
        wslc,
        host,
        Arc::new(wsldesktop_adapters::telemetry::NativeHostTelemetryPort),
        Arc::new(wsldesktop_adapters::update::NativeUpdateChecker),
    );
    let portable_relaunch = services.portable_relaunch_slot();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            wsldesktop_app::shell::init(cx);
            match settings.value().theme_preference {
                ThemePreference::Light => Theme::change(ThemeMode::Light, None, cx),
                ThemePreference::Dark => Theme::change(ThemeMode::Dark, None, cx),
                ThemePreference::FollowSystem => {}
            }
            wsldesktop_ui::theme::apply_font_family(cx, settings.value().ui_font_family.as_deref());
            let coordinator = AppCoordinator::install(
                services,
                settings.into_parts().0,
                history.into_parts().0,
                cx,
            );
            coordinator.update(cx, |coordinator, cx| {
                coordinator.apply_app_autostart_registration(startup_registration, cx);
                coordinator.schedule_workload_autostart(autostart, cx)
            });
            let desktop = DesktopRuntime::install(
                coordinator,
                window_state.into_parts().0,
                warnings,
                config_error,
                cx,
            );
            #[cfg(windows)]
            desktop.update(cx, |desktop, cx| {
                desktop.bind_activation(activations, identity, cx)
            });
            #[cfg(windows)]
            desktop.update(cx, |desktop, cx| desktop.bind_shutdown(shutdowns, cx));
            if show_window {
                desktop
                    .update(cx, |desktop, cx| desktop.show_main_window(cx))
                    .expect("open main window");
            }
        });
    logs.flush()?;
    #[cfg(windows)]
    drop(instance);
    if let Some(relaunch_exe) = portable_relaunch
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
    {
        let _ = wsldesktop_adapters::update::spawn_relaunch(&relaunch_exe);
    }
    Ok(())
}
