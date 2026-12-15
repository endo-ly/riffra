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

/// Replaces a file without deleting the old file first. Windows does not let
/// `std::fs::rename` overwrite an existing destination, so use the native
/// replace primitive there; the fallback platforms already provide an atomic
/// same-filesystem rename.
///
/// # Errors
///
/// Returns the operating system error when the replacement fails.
pub fn replace_file(temporary: &Path, destination: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
        };
        let mut source = temporary.as_os_str().encode_wide().collect::<Vec<_>>();
        source.push(0);
        let mut target = destination.as_os_str().encode_wide().collect::<Vec<_>>();
        target.push(0);
        let success = unsafe {
            MoveFileExW(
                source.as_ptr(),
                target.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if success == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        fs::rename(temporary, destination)
    }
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
