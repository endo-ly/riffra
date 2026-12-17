//! Atomic file replacement and process construction shared by durable host stores.

use std::ffi::OsStr;
use std::process::Command;
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime},
};

static TEMPORARY_COUNTER: AtomicU64 = AtomicU64::new(0);
const TEMPORARY_FILE_GRACE: Duration = Duration::from_secs(60);

/// Reports whether an interrupted write's temporary file is old enough to be
/// collected without racing a live writer.
pub(crate) fn temporary_file_is_stale(metadata: &fs::Metadata) -> bool {
    metadata.modified().is_ok_and(|modified| {
        SystemTime::now()
            .duration_since(modified)
            .is_ok_and(|age| age >= TEMPORARY_FILE_GRACE)
    })
}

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
        riffra_core::now_ms()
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
    #[cfg(not(windows))]
    {
        fs::rename(temporary, destination)
    }
    #[cfg(windows)]
    {
        const RETRY_DELAYS_MS: [u64; 5] = [5, 10, 20, 40, 80];
        let mut attempt = 0;
        loop {
            match fs::rename(temporary, destination) {
                Ok(()) => return Ok(()),
                Err(error) if replace_is_retryable(&error) && attempt < RETRY_DELAYS_MS.len() => {
                    std::thread::sleep(std::time::Duration::from_millis(RETRY_DELAYS_MS[attempt]));
                    attempt += 1;
                }
                Err(error) => return Err(error),
            }
        }
    }
}

#[cfg(windows)]
fn replace_is_retryable(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied || error.raw_os_error() == Some(32)
}

/// Starts building a [`Command`] for a bundled sidecar process.
///
/// Windows gives every console-subsystem child of a GUI-subsystem parent its
/// own console window, and piping the standard streams does not suppress it.
/// All sidecar stdio is piped or null, so detaching them from any console
/// changes no observable behavior.
pub fn sidecar_command(program: impl AsRef<OsStr>) -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// Renames `source` to `destination` without replacing an existing destination.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn rename_without_replace(source: &Path, destination: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};

    renameat_with(CWD, source, CWD, destination, RenameFlags::NOREPLACE).map_err(io::Error::from)
}

/// Renames `source` to `destination` without replacing an existing destination.
#[cfg(windows)]
pub fn rename_without_replace(source: &Path, destination: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    let source = source.as_os_str().encode_wide().collect::<Vec<_>>();
    let destination = destination.as_os_str().encode_wide().collect::<Vec<_>>();
    if source.contains(&0) || destination.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path contains a null character",
        ));
    }
    let source = source
        .into_iter()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let destination = destination
        .into_iter()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let moved = unsafe {
        windows_sys::Win32::Storage::FileSystem::MoveFileW(source.as_ptr(), destination.as_ptr())
    };
    if moved == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Renames `source` to `destination` without replacing an existing destination.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn rename_without_replace(_source: &Path, _destination: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "atomic no-replace file finalization is unavailable on this platform",
    ))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn replace_retries_only_permission_and_sharing_violations() {
        // Arrange
        let permission_denied = io::Error::new(io::ErrorKind::PermissionDenied, "denied");
        let sharing_violation = io::Error::from_raw_os_error(32);
        let missing = io::Error::from_raw_os_error(2);

        // Act
        let retries_permission = replace_is_retryable(&permission_denied);
        let retries_sharing = replace_is_retryable(&sharing_violation);
        let retries_missing = replace_is_retryable(&missing);

        // Assert
        assert!(retries_permission);
        assert!(retries_sharing);
        assert!(!retries_missing);
    }
}
