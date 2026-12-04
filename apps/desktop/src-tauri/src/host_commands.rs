use super::*;
use crate::host_connection::{
    HostConnectionBootstrap, HostConnectionState, HostTarget, LocalHostInfo,
};
use riffra_runtime::api::params::EditorWindowAnchor;
use riffra_runtime::api::{ControlCommand, RuntimeCommand};
use serde_json::Value;
use tauri::State;

fn window_center_anchor(x: i32, y: i32, width: u32, height: u32) -> Option<EditorWindowAnchor> {
    let half_width = i32::try_from(width / 2).ok()?;
    let half_height = i32::try_from(height / 2).ok()?;
    Some(EditorWindowAnchor {
        x: x.saturating_add(half_width),
        y: y.saturating_add(half_height),
    })
}

fn main_window_anchor(app: &AppHandle) -> Option<EditorWindowAnchor> {
    let window = app.get_webview_window("main")?;
    if window.is_minimized().unwrap_or(false) {
        return None;
    }
    let position = window.outer_position().ok()?;
    let size = window.outer_size().ok()?;
    window_center_anchor(position.x, position.y, size.width, size.height)
}

fn attach_editor_window_anchor(command: &mut ControlCommand, app: &AppHandle) {
    let anchor = match command {
        ControlCommand::Runtime(RuntimeCommand::PluginEditorOpen(params)) => {
            &mut params.window_anchor
        }
        ControlCommand::Runtime(RuntimeCommand::PluginAuditionOpen(params)) => {
            &mut params.window_anchor
        }
        ControlCommand::Runtime(RuntimeCommand::RigEditorOpen(params)) => &mut params.window_anchor,
        _ => return,
    };
    if anchor.is_none() {
        *anchor = main_window_anchor(app);
    }
}

/// Runs a synchronous Host operation without blocking the async worker pool.
async fn run_blocking<T, F>(app: AppHandle, operation: F) -> Result<T, NativeCommandError>
where
    T: Send + 'static,
    F: FnOnce(&AppState) -> Result<T, NativeCommandError> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(move || operation(&app.state::<AppState>()))
        .await
        .map_err(|error| {
            NativeCommandError::command_failed(format!("Native blocking operation failed: {error}"))
        })?
}

#[tauri::command]
pub(crate) async fn get_bootstrap_state(
    app: AppHandle,
) -> Result<BootstrapState, NativeCommandError> {
    run_blocking(app, |state| {
        state
            .host_connection
            .desktop_bootstrap()
            .map_err(NativeCommandError::command_failed)
    })
    .await
}

/// Runs one Control Command through the current Host and returns the value
/// of its result.
#[tauri::command]
pub(crate) async fn dispatch_control(
    command: String,
    params: Value,
    app: AppHandle,
) -> Result<Value, NativeCommandError> {
    let mut command = ControlCommand::decode(&command, params)?;
    attach_editor_window_anchor(&mut command, &app);
    run_blocking(app, move |state| {
        let output = state.host_connection.dispatch(command)?;
        let mut result = serde_json::to_value(output)
            .map_err(|error| NativeCommandError::command_failed(error.to_string()))?;
        Ok(result["value"].take())
    })
    .await
}

#[tauri::command]
pub(crate) fn get_host_connection_state(
    state: State<'_, crate::AppState>,
) -> Result<HostConnectionState, NativeCommandError> {
    Ok(state.host_connection.state())
}

#[tauri::command]
pub(crate) async fn list_local_hosts(
    app: AppHandle,
) -> Result<Vec<LocalHostInfo>, NativeCommandError> {
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<crate::AppState>()
            .host_connection
            .list_local_hosts()
    })
    .await
    .map_err(|error| {
        NativeCommandError::command_failed(format!("Local Host discovery failed: {error}"))
    })?
    .map_err(|error| NativeCommandError::host_unavailable(error.to_string()))
}

#[tauri::command]
pub(crate) async fn switch_host(
    target: HostTarget,
    app: AppHandle,
) -> Result<HostConnectionBootstrap, NativeCommandError> {
    let manager = Arc::clone(&app.state::<crate::AppState>().host_connection);
    tauri::async_runtime::spawn_blocking(move || manager.switch(target))
        .await
        .map_err(|error| {
            NativeCommandError::command_failed(format!("Host switch failed: {error}"))
        })?
        .map_err(|error| NativeCommandError::host_unavailable(error.to_string()))
}

#[tauri::command]
pub(crate) async fn reconnect_host(
    app: AppHandle,
) -> Result<HostConnectionBootstrap, NativeCommandError> {
    let manager = Arc::clone(&app.state::<crate::AppState>().host_connection);
    tauri::async_runtime::spawn_blocking(move || manager.reconnect())
        .await
        .map_err(|error| {
            NativeCommandError::command_failed(format!("Host reconnect failed: {error}"))
        })?
        .map_err(|error| NativeCommandError::host_unavailable(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_center_anchor_handles_negative_secondary_monitor_coordinates() {
        let anchor = window_center_anchor(-1920, -120, 1440, 900);

        assert_eq!(anchor, Some(EditorWindowAnchor { x: -1200, y: 330 }));
    }
}
