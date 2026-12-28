//! Tauri Application Composition Root.
//!
//! `lib.rs` deliberately hosts only:
//!
//! - `mod` declarations,
//! - the `AppState` struct containing the Host connection manager,
//! - the Tauri `setup` hook that creates and registers the shared Host,
//! - the `invoke_handler` registration that wires Tauri commands to their
//!   feature-level implementations,
//! - startup state construction and the invoke registration table.
//!
//! The Runtime crate owns the live DAW services. This crate contains only
//! Tauri command adapters, Desktop bootstrap DTOs, resource-path resolution,
//! Host process startup, and the Host event bridge that forwards active Host
//! events to the WebView.

mod asset;
mod browser_access;
mod host_commands;
mod host_connection;
mod host_process;
mod model;
#[cfg(test)]
mod types;
mod update_commands;

use browser_access::BrowserAccessManager;
use host_commands::*;
use host_connection::{DesktopHostSettings, HostConnectionManager, NativeCommandError};
use model::BootstrapState;
use riffra_control::{LoggedProcess, start_process_log};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Once};
use tauri::{AppHandle, Manager, RunEvent, WindowEvent};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tauri_plugin_window_state::StateFlags;

/// Set while a close request waits for the Host or for the user's answer.
/// Starting Riffra again clears it, which keeps the window open.
static CLOSE_PENDING: AtomicBool = AtomicBool::new(false);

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
    let host_connection = HostConnectionManager::open(
        app.handle().clone(),
        DesktopHostSettings {
            data_root,
            built_in_instruments_root: resources_root.join("instruments").join("builtin"),
            showcase_resources_root: resources_root.join("showcase"),
            safe_mode,
            riffra_binary: riffra_binary.clone(),
            engine_binary: engine_binary_path()?,
        },
    )?;
    let browser_access = BrowserAccessManager::open(
        app.handle().clone(),
        riffra_binary,
        resources_root.join("web"),
    );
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

/// Brings the main window to the front, whatever state it was left in.
fn show_main_window(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    for result in [window.show(), window.unminimize(), window.set_focus()] {
        if let Err(error) = result {
            tracing::warn!(%error, "main window could not be brought to the front");
        }
    }
}

/// Closes the window once the user accepts losing the work its Host is still
/// doing. Runs on its own thread because it waits for the Host and the user.
fn close_after_confirmation(window: tauri::Window, host: Arc<HostConnectionManager>) {
    if CLOSE_PENDING.swap(true, Ordering::AcqRel) {
        return;
    }
    let closing = window.clone();
    let spawned = std::thread::Builder::new()
        .name("riffra-desktop-close".into())
        .spawn(move || {
            if let Some(work) = host.interrupted_work() {
                let confirmed = closing
                    .dialog()
                    .message(format!("{work} in progress. Closing Riffra stops it."))
                    .title("Close Riffra?")
                    .kind(MessageDialogKind::Warning)
                    .buttons(MessageDialogButtons::OkCancelCustom(
                        "Close Riffra".into(),
                        "Keep open".into(),
                    ))
                    .parent(&closing)
                    .blocking_show();
                // The answer outweighs a start requested while it was awaited.
                CLOSE_PENDING.store(confirmed, Ordering::Release);
            }
            finish_close(&closing);
        });
    if let Err(error) = spawned {
        tracing::error!(%error, "running work could not be checked before closing");
        finish_close(&window);
    }
}

/// Closes the window unless the close request was withdrawn. The decision and
/// the release of the single-instance lock share the main thread with incoming
/// start requests, so a new start either keeps this window or opens its own.
fn finish_close(window: &tauri::Window) {
    let closing = window.clone();
    let scheduled = window.run_on_main_thread(move || {
        if !CLOSE_PENDING.swap(false, Ordering::AcqRel) {
            return;
        }
        tracing::info!("Riffra is closing");
        // The lock belongs to the application, not to the window.
        tauri_plugin_single_instance::destroy(closing.app_handle());
        if let Err(error) = closing.destroy() {
            tracing::error!(%error, "main window could not be closed");
        }
    });
    if let Err(error) = scheduled {
        tracing::error!(%error, "main window could not be closed");
    }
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
            let kept_open = CLOSE_PENDING.swap(false, Ordering::AcqRel);
            tracing::info!(kept_open, "Riffra was started again");
            show_main_window(app);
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
        .on_window_event(|window, event| {
            let WindowEvent::CloseRequested { api, .. } = event else {
                return;
            };
            let Some(state) = window.try_state::<AppState>() else {
                return;
            };
            let Some(services) = state.services.as_ref() else {
                return;
            };
            api.prevent_close();
            close_after_confirmation(window.clone(), Arc::clone(&services.host_connection));
        })
        .setup(|app| {
            match initialize(app) {
                Ok(()) => show_main_window(app.handle()),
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
    app.run(|app, event| {
        if matches!(event, RunEvent::Exit)
            && let Some(state) = app.try_state::<AppState>()
        {
            state.shutdown();
        }
    });
}
