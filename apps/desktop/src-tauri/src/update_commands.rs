//! Tauri boundary for the application update flow.
//!
//! The Windows updater terminates the process right after launching the
//! installer, so managed Host shutdown is injected through the
//! `on_before_exit` hook; the installer restarts the application afterwards.
//! Other platforms install in place and restart through the regular exit path.

use std::sync::{Arc, OnceLock};

use tauri::{AppHandle, Manager};
use tauri_plugin_updater::UpdaterExt;

use crate::host_process::ensure_installation_unused;
use crate::{AppState, NativeCommandError};

/// Returns the version published on the release endpoint, or null when the
/// application is current.
#[tauri::command]
pub(crate) async fn check_for_app_update(
    app: AppHandle,
) -> Result<Option<String>, NativeCommandError> {
    let updater = app
        .updater()
        .map_err(|error| NativeCommandError::command_failed(error.to_string()))?;
    let update = updater
        .check()
        .await
        .map_err(|error| NativeCommandError::command_failed(error.to_string()))?;
    Ok(update.map(|update| update.version))
}

/// Downloads and installs the update published on the release endpoint, then
/// restarts the application.
///
/// On Windows this call does not return: the updater runs the managed Host
/// shutdown hook, exits the process, and the installer applies the update and
/// relaunches the application.
#[tauri::command]
pub(crate) async fn install_app_update(app: AppHandle) -> Result<(), NativeCommandError> {
    let host_connection = Arc::clone(app.state::<AppState>().host_connection()?);
    let browser_access = Arc::clone(app.state::<AppState>().browser_access()?);
    // The hook is built before the check that finds the version.
    let found_version = Arc::new(OnceLock::<String>::new());
    let hook_version = Arc::clone(&found_version);
    let hook_browser_access = Arc::clone(&browser_access);
    let app_handle = app.clone();
    let updater = app
        .updater_builder()
        .on_before_exit(move || {
            if let Some(version) = hook_version.get() {
                hook_browser_access.record_resume(version);
            }
            app_handle.state::<AppState>().shutdown();
            app_handle.cleanup_before_exit();
        })
        .build()
        .map_err(|error| NativeCommandError::command_failed(error.to_string()))?;
    let update = updater
        .check()
        .await
        .map_err(|error| NativeCommandError::command_failed(error.to_string()))?;
    let Some(update) = update else {
        return Err(NativeCommandError::command_failed(
            "no application update is available",
        ));
    };
    found_version.get_or_init(|| update.version.clone());
    if let Some(work) = host_connection.interrupted_work() {
        return Err(NativeCommandError::command_failed(format!(
            "{work} in progress. Install the update when it has finished"
        )));
    }
    ensure_installation_unused().map_err(NativeCommandError::command_failed)?;
    update
        .download_and_install(|_, _| {}, || {})
        .await
        .map_err(|error| NativeCommandError::command_failed(error.to_string()))?;
    browser_access.record_resume(&update.version);
    app.request_restart();
    Ok(())
}
