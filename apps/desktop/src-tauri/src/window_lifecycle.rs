//! Closing, reopening, and exiting: how long the Desktop outlives its window.
//!
//! Every change of [`Presence`] happens on the main thread. Waiting for the
//! Host or the user, and building a window, happen on their own threads.

use crate::AppState;
use crate::browser_access::BrowserAccessMode;
use std::sync::{Mutex, MutexGuard};
use std::thread;
use tauri::menu::{MenuBuilder, MenuEvent};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, ExitRequestApi, Manager, WebviewWindowBuilder, Window, WindowEvent};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

const WINDOW_LABEL: &str = "main";
const TRAY_ID: &str = "riffra";
const OPEN_MENU_ID: &str = "tray-open";
const QUIT_MENU_ID: &str = "tray-quit";

/// Where the Desktop currently shows itself.
#[derive(Default)]
enum Presence {
    #[default]
    Window,
    /// A close request is being checked. Starting Riffra again withdraws it.
    Closing {
        withdrawn: bool,
    },
    /// Only the tray icon is left. `busy` while a window is being built or the
    /// user is asked about quitting.
    Tray {
        icon: TrayIcon,
        busy: bool,
    },
    Exiting,
}

/// The single record of whether the Desktop has a window, a tray icon, or
/// neither.
#[derive(Default)]
pub(crate) struct WindowLifecycle {
    presence: Mutex<Presence>,
}

/// What a close request would do to the Host's running work.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CloseCheck {
    /// Browser access keeps the Host running.
    KeepsHost,
    NothingRunning,
    Accepted,
    Declined,
}

fn presence(app: &AppHandle) -> MutexGuard<'_, Presence> {
    app.state::<WindowLifecycle>()
        .inner()
        .presence
        .lock()
        .expect("window presence lock was poisoned")
}

fn on_main_thread(app: &AppHandle, action: impl FnOnce(&AppHandle) + Send + 'static) {
    let handle = app.clone();
    if let Err(error) = app.run_on_main_thread(move || action(&handle)) {
        tracing::error!(%error, "window change could not run on the main thread");
    }
}

/// Decides between the tray and exiting when the user closes the window.
pub(crate) fn on_window_event(window: &Window, event: &WindowEvent) {
    let WindowEvent::CloseRequested { api, .. } = event else {
        return;
    };
    let app = window.app_handle();
    // Without services, startup failed and there is nothing to keep or stop.
    if app
        .try_state::<AppState>()
        .is_some_and(|state| state.services.is_some())
    {
        api.prevent_close();
        request_close(app);
    }
}

fn request_close(app: &AppHandle) {
    {
        let mut presence = presence(app);
        if !matches!(*presence, Presence::Window) {
            return;
        }
        *presence = Presence::Closing { withdrawn: false };
    }
    let app = app.clone();
    thread::spawn(move || {
        let check = if serves_browsers(&app) {
            CloseCheck::KeepsHost
        } else {
            ask_to_stop_work(&app)
        };
        on_main_thread(&app, move |app| finish_close(app, check));
    });
}

fn finish_close(app: &AppHandle, check: CloseCheck) {
    let Presence::Closing { withdrawn } = *presence(app) else {
        return;
    };
    let closes = match check {
        CloseCheck::KeepsHost | CloseCheck::NothingRunning => !withdrawn,
        // The answer outweighs a start requested while it was awaited.
        CloseCheck::Accepted => true,
        CloseCheck::Declined => false,
    };
    if !closes {
        *presence(app) = Presence::Window;
    } else if serves_browsers(app) {
        move_to_tray(app);
    } else if check == CloseCheck::KeepsHost {
        // Browser access ended meanwhile, so closing now stops the Host.
        *presence(app) = Presence::Window;
        request_close(app);
    } else {
        tracing::info!("Riffra is closing");
        begin_exit(app);
        destroy_window(app);
    }
}

fn move_to_tray(app: &AppHandle) {
    match create_tray(app) {
        Ok(icon) => {
            tracing::info!("Riffra keeps running in the tray");
            *presence(app) = Presence::Tray { icon, busy: false };
            destroy_window(app);
        }
        Err(error) => {
            *presence(app) = Presence::Window;
            report_error(app, "Riffra could not move to the tray.", &error);
        }
    }
}

fn create_tray(app: &AppHandle) -> tauri::Result<TrayIcon> {
    let menu = MenuBuilder::new(app)
        .text(OPEN_MENU_ID, "Open Riffra")
        .text(QUIT_MENU_ID, "Stop browser access and quit")
        .build()?;
    let mut tray = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .tooltip(tray_tooltip(app));
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)
}

fn tray_tooltip(app: &AppHandle) -> &'static str {
    if serves_browsers(app) {
        "Riffra: browser access is on"
    } else {
        "Riffra: browser access stopped"
    }
}

/// Matches the tray tooltip to the current browser access state.
pub(crate) fn sync_tray_tooltip(app: &AppHandle) {
    on_main_thread(app, |app| {
        let icon = match &*presence(app) {
            Presence::Tray { icon, .. } => icon.clone(),
            Presence::Window | Presence::Closing { .. } | Presence::Exiting => return,
        };
        if let Err(error) = icon.set_tooltip(Some(tray_tooltip(app))) {
            tracing::warn!(%error, "tray tooltip could not be updated");
        }
    });
}

/// Opens the window when the tray icon is clicked.
pub(crate) fn on_tray_icon_event(app: &AppHandle, event: &TrayIconEvent) {
    if let TrayIconEvent::Click {
        button: MouseButton::Left,
        button_state: MouseButtonState::Up,
        ..
    } = event
    {
        open(app);
    }
}

/// Runs the chosen tray menu item.
pub(crate) fn on_menu_event(app: &AppHandle, event: &MenuEvent) {
    if event.id() == OPEN_MENU_ID {
        open(app);
    } else if event.id() == QUIT_MENU_ID {
        quit_from_tray(app);
    }
}

/// Brings the window to the front, building it again when only the tray icon
/// is left.
pub(crate) fn open(app: &AppHandle) {
    let builds_window = match &mut *presence(app) {
        Presence::Window => false,
        Presence::Closing { withdrawn } => {
            *withdrawn = true;
            false
        }
        Presence::Tray { busy: true, .. } | Presence::Exiting => return,
        Presence::Tray { busy, .. } => {
            *busy = true;
            true
        }
    };
    if !builds_window {
        show_main_window(app);
        return;
    }
    let app = app.clone();
    // On Windows, building a window inside an event handler deadlocks.
    thread::spawn(move || {
        let built = build_main_window(&app);
        on_main_thread(&app, move |app| match built {
            Ok(()) => {
                *presence(app) = Presence::Window;
                app.remove_tray_by_id(TRAY_ID);
                show_main_window(app);
            }
            Err(error) => {
                release_tray(app);
                report_error(app, "Riffra could not open its window.", &error);
            }
        });
    });
}

fn build_main_window(app: &AppHandle) -> tauri::Result<()> {
    let config = app
        .config()
        .app
        .windows
        .iter()
        .find(|window| window.label == WINDOW_LABEL)
        .ok_or(tauri::Error::WindowNotFound)?;
    WebviewWindowBuilder::from_config(app, config)?.build()?;
    Ok(())
}

/// Brings the existing window to the front, whatever state it was left in.
pub(crate) fn show_main_window(app: &AppHandle) {
    let Some(window) = app.get_webview_window(WINDOW_LABEL) else {
        return;
    };
    for result in [window.show(), window.unminimize(), window.set_focus()] {
        if let Err(error) = result {
            tracing::warn!(%error, "main window could not be brought to the front");
        }
    }
}

fn quit_from_tray(app: &AppHandle) {
    match &mut *presence(app) {
        Presence::Tray { busy, .. } if !*busy => *busy = true,
        Presence::Tray { .. } | Presence::Window | Presence::Closing { .. } | Presence::Exiting => {
            return;
        }
    }
    let app = app.clone();
    thread::spawn(move || {
        if ask_to_stop_work(&app) == CloseCheck::Declined {
            on_main_thread(&app, release_tray);
            return;
        }
        tracing::info!("Riffra is quitting from the tray");
        on_main_thread(&app, |app| {
            begin_exit(app);
            app.remove_tray_by_id(TRAY_ID);
        });
        app.state::<AppState>().shutdown();
        app.exit(0);
    });
}

fn release_tray(app: &AppHandle) {
    if let Presence::Tray { busy, .. } = &mut *presence(app) {
        *busy = false;
    }
}

/// Stops accepting requests to open the window. A later start becomes its own
/// Desktop, which waits for this one's Host to stop.
fn begin_exit(app: &AppHandle) {
    *presence(app) = Presence::Exiting;
    tauri_plugin_single_instance::destroy(app);
}

/// Keeps the Desktop running after its last window is gone while the tray icon
/// is left. An explicit exit carries a code and always proceeds.
pub(crate) fn on_exit_requested(app: &AppHandle, code: Option<i32>, api: &ExitRequestApi) {
    if code.is_none() && matches!(*presence(app), Presence::Tray { .. }) {
        api.prevent_exit();
    }
}

fn destroy_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(WINDOW_LABEL)
        && let Err(error) = window.destroy()
    {
        tracing::error!(%error, "main window could not be closed");
    }
}

fn serves_browsers(app: &AppHandle) -> bool {
    app.state::<AppState>()
        .browser_access()
        .is_ok_and(|manager| match manager.state().access {
            BrowserAccessMode::Starting | BrowserAccessMode::On { .. } => true,
            BrowserAccessMode::Off
            | BrowserAccessMode::Stopping
            | BrowserAccessMode::Failed { .. } => false,
        })
}

/// Asks before stopping a recording or a render. Waits for the Host and the
/// user, so it must not run on the main thread.
fn ask_to_stop_work(app: &AppHandle) -> CloseCheck {
    let state = app.state::<AppState>();
    let Some(work) = state
        .services
        .as_ref()
        .and_then(|services| services.host_connection.interrupted_work())
    else {
        return CloseCheck::NothingRunning;
    };
    let mut dialog = app
        .dialog()
        .message(format!("{work} in progress. Closing Riffra stops it."))
        .title("Close Riffra?")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Close Riffra".into(),
            "Keep open".into(),
        ));
    if let Some(window) = app.get_webview_window(WINDOW_LABEL) {
        dialog = dialog.parent(&window);
    }
    if dialog.blocking_show() {
        CloseCheck::Accepted
    } else {
        CloseCheck::Declined
    }
}

fn report_error(app: &AppHandle, summary: &str, error: &tauri::Error) {
    tracing::error!(%error, summary, "window change failed");
    app.dialog()
        .message(format!("{summary}\n\n{error}"))
        .title("Riffra")
        .kind(MessageDialogKind::Error)
        .show(|_| {});
}
