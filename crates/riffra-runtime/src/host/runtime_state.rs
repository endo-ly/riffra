//! Cleanup and lifetime of the files exchanged with the native engine.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const INCOMING_STALE_AGE: Duration = Duration::from_secs(60);
const BLOB_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
const INCOMING_DIRECTORY: &str = "incoming";
const BLOB_DIRECTORY: &str = "blobs";
const STATE_FILE_EXTENSION: &str = "vststate";

/// Removes this Host process's incoming directory when the Host is dropped.
pub(super) struct HostRuntimeState {
    incoming_dir: PathBuf,
}

impl HostRuntimeState {
    /// Cleans stale runtime-state files from other processes and prepares the
    /// incoming directory for this Host process.
    pub(super) fn prepare(data_root: &Path) -> Self {
        let root = riffra_host::runtime_state::runtime_state_root(data_root);
        cleanup_stale_incoming(&root.join(INCOMING_DIRECTORY));
        cleanup_stale_blobs(&root.join(BLOB_DIRECTORY));
        let incoming_dir = riffra_host::runtime_state::incoming_dir(data_root, std::process::id());
        if let Err(error) = fs::create_dir_all(&incoming_dir) {
            tracing::warn!(
                error = %error,
                path = %incoming_dir.display(),
                "runtime state incoming directory could not be created"
            );
        }
        Self { incoming_dir }
    }
}

impl Drop for HostRuntimeState {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.incoming_dir)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(
                error = %error,
                path = %self.incoming_dir.display(),
                "runtime state incoming directory could not be removed"
            );
        }
    }
}

fn cleanup_stale_incoming(root: &Path) {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            tracing::warn!(
                error = %error,
                path = %root.display(),
                "stale runtime state incoming directories could not be listed"
            );
            return;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                tracing::warn!(error = %error, "runtime state incoming entry could not be read");
                continue;
            }
        };
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        if riffra_control::process_is_alive(pid) {
            continue;
        }
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(error) => {
                tracing::warn!(error = %error, "runtime state incoming entry metadata could not be read");
                continue;
            }
        };
        if !metadata.is_dir() || !older_than(&metadata, INCOMING_STALE_AGE) {
            continue;
        }
        if let Err(error) = fs::remove_dir_all(entry.path())
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(
                error = %error,
                path = %entry.path().display(),
                "stale runtime state incoming directory could not be removed"
            );
        }
    }
}

fn cleanup_stale_blobs(root: &Path) {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            tracing::warn!(
                error = %error,
                path = %root.display(),
                "runtime state blobs could not be listed"
            );
            return;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                tracing::warn!(error = %error, "runtime state blob entry could not be read");
                continue;
            }
        };
        let is_state_file = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.ends_with(&format!(".{STATE_FILE_EXTENSION}")));
        if !is_state_file {
            continue;
        }
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(error) => {
                tracing::warn!(error = %error, "runtime state blob metadata could not be read");
                continue;
            }
        };
        if !metadata.is_file() || !older_than(&metadata, BLOB_MAX_AGE) {
            continue;
        }
        if let Err(error) = fs::remove_file(entry.path())
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(
                error = %error,
                path = %entry.path().display(),
                "stale runtime state blob could not be removed"
            );
        }
    }
}

fn older_than(metadata: &fs::Metadata, age: Duration) -> bool {
    metadata.modified().is_ok_and(|modified| {
        SystemTime::now()
            .duration_since(modified)
            .is_ok_and(|elapsed| elapsed > age)
    })
}
