//! Tauri Application Composition Root.
//!
//! `lib.rs` deliberately hosts only:
//!
//! - `mod` declarations,
//! - the `AppState` struct containing the Desktop services and the order in
//!   which they stop,
//! - the Tauri `setup` hook that starts those services,
//! - the registration of commands and of window, tray, and exit events.
//!
//! The Runtime crate owns the live DAW services. This crate contains only
//! Tauri command adapters, Desktop bootstrap DTOs, resource-path resolution,
//! Host process startup, browser access, the window lifecycle, and the Host
//! event bridge that forwards active Host events to the WebView.

mod asset;
mod browser_access;
mod child_process;
mod host_commands;
mod host_connection;
mod host_process;
mod model;
#[cfg(test)]
mod types;
mod update_commands;
mod window_lifecycle;

use browser_access::BrowserAccessManager;
use host_commands::*;
use host_connection::{DesktopHostSettings, HostConnectionManager, NativeCommandError};
use model::BootstrapState;
use riffra_control::{LoggedProcess, start_process_log};
use std::path::PathBuf;
use std::sync::{Arc, Once};
use tauri::{Emitter, Manager, RunEvent};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
use tauri_plugin_window_state::StateFlags;
use window_lifecycle::WindowLifecycle;

/// The services that exist once Desktop startup has succeeded.
struct DesktopServices {
    host_connection: Arc<HostConnectionManager>,
    browser_access: Arc<BrowserAccessManager>,
}

struct AppState {
    services: Option<DesktopServices>,
    shutdown_once: Once,
}

impl AppState {
    pub(crate) fn host_connection(
        &self,
    ) -> Result<&Arc<HostConnectionManager>, NativeCommandError> {
        self.services
            .as_ref()
            .map(|services| &services.host_connection)
            .ok_or_else(|| {
                NativeCommandError::host_unavailable(
                    "The Host is unavailable because Desktop startup did not complete.",
                )
            })
    }

    pub(crate) fn browser_access(&self) -> Result<&Arc<BrowserAccessManager>, NativeCommandError> {
        self.services
            .as_ref()
            .map(|services| &services.browser_access)
            .ok_or_else(|| {
                NativeCommandError::command_failed(
                    "Browser access is unavailable because Desktop startup did not complete.",
                )
            })
    }

    /// Stops browser access and then the Host. Later calls wait for the first
    /// one and do nothing.
    pub(crate) fn shutdown(&self) {
        self.shutdown_once.call_once(|| {
            if let Some(services) = &self.services {
                services.browser_access.shutdown();
                services.host_connection.shutdown();
            }
        });
    }
}

fn safe_mode_from_args<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter()
        .any(|arg| arg.as_ref().eq_ignore_ascii_case("--safe-mode"))
}

fn safe_mode_requested() -> bool {
    safe_mode_from_args(std::env::args())
        || std::env::var("RIFFRA_SAFE_MODE")
            .map(|value| {
                matches!(
                    value.trim().to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                )
            })
            .unwrap_or(false)
}

fn beside_executable(name: &str) -> Result<PathBuf, String> {
    let executable = std::env::current_exe()
        .map_err(|error| format!("current executable could not be resolved: {error}"))?;
    let directory = executable
        .parent()
        .ok_or_else(|| "current executable has no parent directory".to_string())?;
    Ok(directory.join(format!("{name}{}", std::env::consts::EXE_SUFFIX)))
}

fn engine_binary_path() -> Result<PathBuf, String> {
    if let Some(configured) = std::env::var_os("RIFFRA_ENGINE_BINARY") {
        if configured.is_empty() {
            return Err("RIFFRA_ENGINE_BINARY must not be empty".into());
        }
        return Ok(PathBuf::from(configured));
    }
    beside_executable("riffra-engine")
}

fn open_services(app: &tauri::App) -> Result<DesktopServices, String> {
    let safe_mode = safe_mode_requested();
    let data_root = app
        .path()
        .audio_dir()
        .map_err(|error| format!("User Music folder is unavailable: {error}"))?
        .join("Riffra");
    if let Err(error) = start_process_log(
        &data_root,
        LoggedProcess::Desktop,
        env!("CARGO_PKG_VERSION"),
    ) {
        eprintln!("Riffra Desktop log could not be started: {error}");
    }
    let resources_root = app
        .path()
        .resource_dir()
        .map_err(|error| format!("Application resources are unavailable: {error}"))?
        .join("riffra-resources");
    let riffra_binary = beside_executable("riffra")?;
    let data_directory = app
        .path()
        .app_local_data_dir()
        .map_err(|error| format!("Application data folder is unavailable: {error}"))?;
    let app_handle = app.handle().clone();
    let browser_access = BrowserAccessManager::open(
        riffra_binary.clone(),
        resources_root.join("web"),
        data_directory,
        move |state| {
            if let Err(error) = app_handle.emit("browser-access-changed", state) {
                tracing::debug!(%error, "browser access state event could not be delivered");
            }
            window_lifecycle::sync_tray_tooltip(&app_handle);
        },
    );
    let resumes_browser_access = browser_access.take_resume();
    let resuming = Arc::clone(&browser_access);
    let host_connection = HostConnectionManager::open(
        app.handle().clone(),
        DesktopHostSettings {
            data_root,
            built_in_instruments_root: resources_root.join("instruments").join("builtin"),
            showcase_resources_root: resources_root.join("showcase"),
            safe_mode,
            riffra_binary,
            engine_binary: engine_binary_path()?,
        },
        move |host| {
            if resumes_browser_access && let Err(error) = resuming.start(host.instance_id) {
                tracing::warn!(%error, "browser access could not resume after the update");
            }
        },
    )?;
    Ok(DesktopServices {
        host_connection,
        browser_access,
    })
}

fn initialize(app: &mut tauri::App) -> Result<(), String> {
    let (services, outcome) = match open_services(app) {
        Ok(services) => (Some(services), Ok(())),
        Err(error) => (None, Err(error)),
    };
    app.manage(AppState {
        services,
        shutdown_once: Once::new(),
    });
    outcome
}

/// Reports a startup failure to the user and exits with a non-zero status
/// instead of panicking inside the event loop.
fn report_startup_failure(app: &tauri::App, error: &str) {
    eprintln!("Riffra could not start: {error}");
    let handle = app.handle().clone();
    let message = format!("Riffra could not start.\n\n{error}");
    let spawned = std::thread::Builder::new()
        .name("riffra-desktop-startup-error".into())
        .spawn(move || {
            handle
                .dialog()
                .message(message)
                .title("Riffra")
                .kind(MessageDialogKind::Error)
                .blocking_show();
            handle.exit(1);
        });
    if let Err(error) = spawned {
        tracing::error!(%error, "startup failure dialog could not be shown");
        std::process::exit(1);
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let mut builder = tauri::Builder::default();
    // A development build runs beside the installed application.
    if !cfg!(debug_assertions) {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _, _| {
            tracing::info!("Riffra was started again");
            window_lifecycle::open(app);
        }));
    }
    let app = match builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(
            tauri_plugin_window_state::Builder::new()
                // Showing the window belongs to startup, never to a state
                // left behind by an earlier run.
                .with_state_flags(StateFlags::all() - StateFlags::VISIBLE)
                .build(),
        )
        .manage(WindowLifecycle::default())
        .on_window_event(window_lifecycle::on_window_event)
        .on_menu_event(|app, event| window_lifecycle::on_menu_event(app, &event))
        .on_tray_icon_event(|app, event| window_lifecycle::on_tray_icon_event(app, &event))
        .setup(|app| {
            match initialize(app) {
                Ok(()) => window_lifecycle::show_main_window(app.handle()),
                Err(error) => {
                    tracing::error!(%error, "Riffra Desktop could not start");
                    report_startup_failure(app, &error);
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_bootstrap_state,
            dispatch_control,
            host_commands::get_host_connection_state,
            host_commands::reconnect_host,
            asset::commands::import_midi_bytes,
            browser_access::commands::get_browser_access_state,
            browser_access::commands::start_browser_access,
            browser_access::commands::stop_browser_access,
            browser_access::commands::set_browser_access_port,
            update_commands::check_for_app_update,
            update_commands::install_app_update
        ])
        .build(tauri::generate_context!())
    {
        Ok(app) => app,
        Err(error) => {
            tracing::error!(%error, "Riffra Desktop could not be built");
            eprintln!("Riffra could not start: {error}");
            std::process::exit(1);
        }
    };
    app.run(|app, event| match event {
        RunEvent::ExitRequested { code, api, .. } => {
            window_lifecycle::on_exit_requested(app, code, &api);
        }
        RunEvent::Exit => {
            if let Some(state) = app.try_state::<AppState>() {
                state.shutdown();
            }
        }
        _ => {}
    });
}
