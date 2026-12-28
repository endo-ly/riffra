//! Tauri commands for browser access.

use super::BrowserAccessState;
use crate::NativeCommandError;
use crate::host_commands::run_blocking;
use tauri::AppHandle;

/// Returns the current browser access state.
#[tauri::command]
pub(crate) async fn get_browser_access_state(
    app: AppHandle,
) -> Result<BrowserAccessState, NativeCommandError> {
    run_blocking(app, |state| Ok(state.browser_access()?.state())).await
}

/// Starts browser access and returns the state when it finishes.
#[tauri::command]
pub(crate) async fn start_browser_access(
    app: AppHandle,
) -> Result<BrowserAccessState, NativeCommandError> {
    run_blocking(app, |state| {
        let host_instance_id = state.host_connection()?.attached_instance_id();
        state.browser_access()?.start(host_instance_id)
    })
    .await
}

/// Stops browser access and returns the state when it finishes.
#[tauri::command]
pub(crate) async fn stop_browser_access(
    app: AppHandle,
) -> Result<BrowserAccessState, NativeCommandError> {
    run_blocking(app, |state| state.browser_access()?.stop()).await
}

/// Changes the browser access publication port.
#[tauri::command]
pub(crate) async fn set_browser_access_port(
    app: AppHandle,
    port: u16,
) -> Result<BrowserAccessState, NativeCommandError> {
    run_blocking(app, move |state| state.browser_access()?.set_port(port)).await
}
