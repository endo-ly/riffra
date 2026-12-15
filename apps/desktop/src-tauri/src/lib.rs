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
//! and the Host event bridge that forwards active Host events to the WebView.

mod asset;
mod host_commands;
mod host_connection;
mod model;
#[cfg(test)]
mod types;
mod update_commands;

use host_commands::*;
use host_connection::{EmbeddedHostSettings, HostConnectionManager, NativeCommandError};
use model::BootstrapState;
use riffra_runtime::RuntimeBinaries;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Manager, RunEvent};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

struct AppState {
    pub(crate) host_connection: Option<Arc<HostConnectionManager>>,
}

impl AppState {
    pub(crate) fn host_connection(
        &self,
    ) -> Result<&Arc<HostConnectionManager>, NativeCommandError> {
        self.host_connection.as_ref().ok_or_else(|| {
            NativeCommandError::host_unavailable(
                "The Host is unavailable because Desktop startup did not complete.",
            )
        })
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

fn monitor_shutdown_request(app: AppHandle) -> Result<(), String> {
    std::thread::Builder::new()
        .name("riffra-desktop-shutdown".into())
        .spawn(move || {
            loop {
                let requested = app.try_state::<AppState>().is_some_and(|state| {
                    state
                        .host_connection
                        .as_ref()
                        .is_some_and(|host| host.shutdown_requested())
                });
                if requested {
                    if let Some(state) = app.try_state::<AppState>()
                        && let Some(host) = state.host_connection.as_ref()
                    {
                        host.shutdown();
                    }
                    app.exit(0);
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        })
        .map(|_| ())
        .map_err(|error| {
            tracing::error!(%error, "Desktop shutdown monitor thread could not start");
            format!("Desktop shutdown monitor thread could not start: {error}")
        })
}

fn open_host_connection(app: &tauri::App) -> Result<Arc<HostConnectionManager>, String> {
    let safe_mode = safe_mode_requested();
    let data_root = app
        .path()
        .audio_dir()
        .map_err(|error| format!("User Music folder is unavailable: {error}"))?
        .join("Riffra");
    let resources_root = app
        .path()
        .resource_dir()
        .map_err(|error| format!("Application resources are unavailable: {error}"))?
        .join("riffra-resources");
    let built_in_instruments_root = resources_root.join("instruments").join("builtin");
    let showcase_resources_root = resources_root.join("showcase");
    let binaries = RuntimeBinaries::beside_current_executable()?;
    HostConnectionManager::open(
        app.handle().clone(),
        EmbeddedHostSettings {
            data_root,
            built_in_instruments_root,
            showcase_resources_root,
            safe_mode,
            binaries,
        },
    )
}

fn initialize(app: &mut tauri::App) -> Result<(), String> {
    let opened = open_host_connection(app);
    let host_connection = match opened {
        Ok(manager) => Some(manager),
        Err(error) => {
            app.manage(AppState {
                host_connection: None,
            });
            return Err(error);
        }
    };
    app.manage(AppState { host_connection });
    monitor_shutdown_request(app.handle().clone())
}

/// Reports a startup failure to the user and exits with a non-zero status
/// instead of panicking inside the event loop.
fn report_startup_failure(app: &tauri::App, error: &str) {
    eprintln!("Riffra could not start: {error}");
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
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
    let app = match tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_window_state::Builder::new().build())
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::Destroyed)
                && let Some(state) = window.try_state::<AppState>()
                && let Some(host) = state.host_connection.as_ref()
            {
                // The window is actually gone. The Host-owned persistence
                // coordinator has already received its shutdown opportunity;
                // attached Hosts remain alive because the manager only closes
                // the Desktop-side event connection.
                host.shutdown();
            }
        })
        .setup(|app| {
            if let Err(error) = initialize(app) {
                tracing::error!(%error, "Riffra Desktop could not open its Host");
                report_startup_failure(app, &error);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_bootstrap_state,
            dispatch_control,
            host_commands::get_host_connection_state,
            host_commands::list_local_hosts,
            host_commands::switch_host,
            host_commands::reconnect_host,
            asset::commands::import_midi_bytes,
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
            && let Some(host) = state.host_connection.as_ref()
        {
            // Covers exits that never destroy a window, such as a Host-requested
            // shutdown or an application update restart.
            host.shutdown();
        }
    });
}
