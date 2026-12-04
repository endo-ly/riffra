//! Atomic filesystem operations shared by exports.

use std::io;
use std::path::Path;

/// Renames `source` to `destination` without replacing an existing destination.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn rename_without_replace(source: &Path, destination: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};

    renameat_with(CWD, source, CWD, destination, RenameFlags::NOREPLACE).map_err(io::Error::from)
}

/// Renames `source` to `destination` without replacing an existing destination.
#[cfg(windows)]
pub(crate) fn rename_without_replace(source: &Path, destination: &Path) -> io::Result<()> {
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
pub(crate) fn rename_without_replace(_source: &Path, _destination: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "atomic no-replace file finalization is unavailable on this platform",
    ))
}
