//! Raw-binary plugin state files exchanged with the native audio engine.

use crate::blob_store::{BlobCache, sha256_hex};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::{
    fs::{self, OpenOptions},
    io,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::SystemTime,
};

const RUNTIME_STATE_DIRECTORY: &str = "runtime-state";
const BLOB_DIRECTORY: &str = "blobs";
const INCOMING_DIRECTORY: &str = "incoming";
const STATE_FILE_EXTENSION: &str = "vststate";

fn hash_cache() -> &'static BlobCache {
    static CACHE: OnceLock<BlobCache> = OnceLock::new();
    CACHE.get_or_init(BlobCache::default)
}

/// Returns the runtime-state directory shared by the Host and its sidecars.
pub fn runtime_state_root(data_root: &Path) -> PathBuf {
    data_root.join(RUNTIME_STATE_DIRECTORY)
}

/// Returns the directory where the sidecar of one process writes captured
/// plugin state.
pub fn incoming_dir(data_root: &Path, pid: u32) -> PathBuf {
    runtime_state_root(data_root)
        .join(INCOMING_DIRECTORY)
        .join(pid.to_string())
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
    let hash = hash_cache().memoized_hash(state_data, |encoded| {
        Ok(sha256_hex(&decode_state_data(encoded)?))
    })?;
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
