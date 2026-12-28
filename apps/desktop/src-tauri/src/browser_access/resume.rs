//! Turning browser access back on after an application update.

use super::BrowserAccessMode;
use crate::AppState;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

/// Left behind by the version that installs an update for the version it
/// installs.
#[derive(Deserialize, Serialize)]
struct ResumeRecord {
    version: String,
}

/// Records that `version` turns browser access back on, if it is on now. A
/// failure is logged and never holds up the update.
pub(crate) fn record(app: &AppHandle, version: &str) {
    let is_on = app
        .state::<AppState>()
        .browser_access()
        .is_ok_and(|manager| matches!(manager.state().access, BrowserAccessMode::On { .. }));
    if !is_on {
        return;
    }
    let record = ResumeRecord {
        version: version.to_owned(),
    };
    let written = record_path(app).and_then(|path| {
        if let Some(directory) = path.parent() {
            std::fs::create_dir_all(directory)?;
        }
        std::fs::write(path, serde_json::to_vec(&record)?)
    });
    if let Err(error) = written {
        tracing::warn!(%error, "browser access will stay off after the update");
    }
}

/// Removes the record and returns whether it was left for this version.
pub(crate) fn take(app: &AppHandle) -> bool {
    let taken = record_path(app).and_then(|path| {
        let content = std::fs::read(&path)?;
        std::fs::remove_file(path)?;
        Ok(serde_json::from_slice::<ResumeRecord>(&content)?)
    });
    match taken {
        Ok(record) => record.version == env!("CARGO_PKG_VERSION"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => {
            tracing::warn!(%error, "browser access resume record could not be read");
            false
        }
    }
}

fn record_path(app: &AppHandle) -> io::Result<PathBuf> {
    app.path()
        .app_local_data_dir()
        .map(|directory| directory.join("browser-access-resume.json"))
        .map_err(io::Error::other)
}
