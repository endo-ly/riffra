//! Atomic file replacement shared by durable host stores.

use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

static TEMPORARY_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TemporaryFile(PathBuf);

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Replaces `path` with `payload` through a synced temporary file in the same
/// folder. The temporary file is removed on failure.
///
/// # Errors
///
/// Returns an error when the folder cannot be created, the payload cannot be
/// written, or the temporary file cannot replace `path`.
pub fn write_atomic(path: &Path, payload: &[u8]) -> io::Result<()> {
    let directory = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "file has no folder"))?;
    fs::create_dir_all(directory)?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    let counter = TEMPORARY_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temporary = directory.join(format!(
        ".{name}-{}-{counter}-{}.tmp",
        std::process::id(),
        now_ms()
    ));
    let _guard = TemporaryFile(temporary.clone());
    {
        let mut file = File::create(&temporary)?;
        file.write_all(payload)?;
        file.sync_all()?;
    }
    replace_file(&temporary, path)
}

/// Replaces a file without deleting the old file first. `std::fs::rename`
/// overwrites an existing file on every supported platform and applies the
/// Windows long-path conversion, so deep DataRoots keep working.
///
/// # Errors
///
/// Returns the operating system error when the replacement fails.
pub fn replace_file(temporary: &Path, destination: &Path) -> io::Result<()> {
    fs::rename(temporary, destination)
}

/// Returns the current Unix timestamp in milliseconds.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}
