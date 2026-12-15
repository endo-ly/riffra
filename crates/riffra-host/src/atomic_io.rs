//! Atomic file replacement and process construction shared by durable host stores.

use std::ffi::OsStr;
use std::process::Command;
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

/// Generates a new unique identifier.
pub fn new_instance_id() -> String {
    uuid::Uuid::now_v7().to_string()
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
