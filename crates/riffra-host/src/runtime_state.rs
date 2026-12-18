//! Raw-binary plugin state files exchanged with the native audio engine.

use crate::blob_store::{BlobCache, sha256_hex};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::{
    fs::{self, OpenOptions},
    io,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::{Duration, SystemTime},
};

const RUNTIME_STATE_DIRECTORY: &str = "runtime-state";
const BLOB_DIRECTORY: &str = "blobs";
const INCOMING_DIRECTORY: &str = "incoming";
const STATE_FILE_EXTENSION: &str = "vststate";
const INCOMING_STALE_AGE: Duration = Duration::from_secs(60);
const BLOB_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

fn hash_cache() -> &'static BlobCache {
    static CACHE: OnceLock<BlobCache> = OnceLock::new();
    CACHE.get_or_init(BlobCache::default)
}

fn runtime_state_root(data_root: &Path) -> PathBuf {
    data_root.join(RUNTIME_STATE_DIRECTORY)
}

/// Removes this process's incoming directory when dropped and cleans older
/// runtime-state files for other processes on creation.
pub struct RuntimeStateGuard {
    incoming_dir: PathBuf,
}

impl RuntimeStateGuard {
    /// Cleans stale incoming directories of dead processes and plugin state
    /// blobs older than 24 hours.
    pub fn prepare(data_root: &Path, is_alive: impl Fn(u32) -> bool) -> Self {
        let root = runtime_state_root(data_root);
        cleanup_stale_incoming(&root.join(INCOMING_DIRECTORY), is_alive);
        cleanup_stale_blobs(&root.join(BLOB_DIRECTORY));
        Self {
            incoming_dir: incoming_dir(data_root, std::process::id()),
        }
    }
}

impl Drop for RuntimeStateGuard {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.incoming_dir)
            && error.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!(
                error = %error,
                path = %self.incoming_dir.display(),
                "runtime state incoming directory could not be removed"
            );
        }
    }
}

fn cleanup_stale_incoming(root: &Path, is_alive: impl Fn(u32) -> bool) {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return,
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
        if is_alive(pid) {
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
            && error.kind() != io::ErrorKind::NotFound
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
        Err(error) if error.kind() == io::ErrorKind::NotFound => return,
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
            && error.kind() != io::ErrorKind::NotFound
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

/// Returns the directory where the sidecar of one process writes captured
/// plugin state.
pub fn incoming_dir(data_root: &Path, pid: u32) -> PathBuf {
    runtime_state_root(data_root)
        .join(INCOMING_DIRECTORY)
        .join(pid.to_string())
}

/// Returns the SHA-256 of the decoded raw bytes of canonical Base64 plugin state,
/// memoized by the identity of the shared state value.
///
/// # Errors
///
/// Returns an error when the state is not valid Base64 or the hash cache lock
/// was poisoned.
pub fn plugin_state_hash(state_data: &Arc<str>) -> io::Result<String> {
    hash_cache().memoized_hash(state_data, |encoded| {
        Ok(sha256_hex(&decode_state_data(encoded)?))
    })
}

/// Materializes one canonical Base64 plugin state as a raw-binary file under
/// `<data_root>/runtime-state/blobs/` and returns its path.
///
/// An existing content-addressed file receives only a modification-time
/// refresh so concurrent Hosts' age-based cleanup keeps it alive.
///
/// # Errors
///
/// Returns an error when the state is not valid Base64 or the file cannot be
/// written or refreshed.
pub fn materialize_plugin_state(data_root: &Path, state_data: &Arc<str>) -> io::Result<PathBuf> {
    let hash = plugin_state_hash(state_data)?;
    let path = runtime_state_root(data_root)
        .join(BLOB_DIRECTORY)
        .join(format!("{hash}.{STATE_FILE_EXTENSION}"));
    if path.is_file() {
        touch_file(&path)?;
        return Ok(path);
    }
    let raw = decode_state_data(state_data)?;
    crate::atomic_io::write_atomic(&path, &raw)?;
    Ok(path)
}

/// Reads one raw-binary plugin state file written by the sidecar, removes it,
/// and returns the canonical Base64 representation.
///
/// # Errors
///
/// Returns an error when the file cannot be read.
pub fn read_plugin_state_file(path: &Path) -> io::Result<String> {
    let bytes = fs::read(path).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!(
                "plugin state file could not be read ({}): {error}",
                path.display()
            ),
        )
    })?;
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            tracing::warn!(
                error = %error,
                path = %path.display(),
                "plugin state file could not be removed after reading"
            );
        }
    }
    Ok(STANDARD.encode(bytes))
}

fn decode_state_data(encoded: &str) -> io::Result<Vec<u8>> {
    STANDARD.decode(encoded).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("plugin state is not valid Base64: {error}"),
        )
    })
}

fn touch_file(path: &Path) -> io::Result<()> {
    let file = OpenOptions::new().write(true).open(path)?;
    file.set_modified(SystemTime::now())
}
