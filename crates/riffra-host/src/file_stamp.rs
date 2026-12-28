//! File system evidence that a file was not written since it was read.

use std::fs::File;
use std::io;
use std::time::{Duration, SystemTime};

/// Coarsest timestamp step among the supported file systems. Two writes inside
/// one step leave the same timestamps.
const TIMESTAMP_STEP: Duration = Duration::from_secs(2);

/// The size and timestamps of one file version.
///
/// Besides the modification time it holds the time the file system last changed
/// the file entry, which programs that restore a modification time still move.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FileStamp {
    bytes: u64,
    modified: SystemTime,
    changed: SystemTime,
}

impl FileStamp {
    /// Returns the stamp of an open file, or `None` when a later write could
    /// leave the same stamp, because the file changed only just now or its file
    /// system does not report entry changes.
    ///
    /// # Errors
    /// Fails when the file system does not return the metadata.
    pub fn settled(file: &File) -> io::Result<Option<Self>> {
        let metadata = file.metadata()?;
        let Some(changed) = entry_changed(file, &metadata)? else {
            return Ok(None);
        };
        let settled = SystemTime::now()
            .duration_since(changed)
            .is_ok_and(|age| age > TIMESTAMP_STEP);
        Ok(settled.then_some(Self {
            bytes: metadata.len(),
            modified: metadata.modified()?,
            changed,
        }))
    }
}

#[cfg(unix)]
fn entry_changed(_file: &File, metadata: &std::fs::Metadata) -> io::Result<Option<SystemTime>> {
    use std::os::unix::fs::MetadataExt;

    let (Ok(seconds), Ok(nanos)) = (
        u64::try_from(metadata.ctime()),
        u32::try_from(metadata.ctime_nsec()),
    ) else {
        return Ok(None);
    };
    Ok(SystemTime::UNIX_EPOCH.checked_add(Duration::new(seconds, nanos)))
}

#[cfg(windows)]
fn entry_changed(file: &File, _metadata: &std::fs::Metadata) -> io::Result<Option<SystemTime>> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_BASIC_INFO, FileBasicInfo, GetFileInformationByHandleEx,
    };

    const UNIX_EPOCH_IN_FILE_TIME: u64 = 116_444_736_000_000_000;
    let mut info = FILE_BASIC_INFO::default();
    // SAFETY: `info` is a writable FILE_BASIC_INFO of the size passed, and the
    // handle stays open for the call because `file` is borrowed.
    let read = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle() as _,
            FileBasicInfo,
            (&raw mut info).cast(),
            std::mem::size_of::<FILE_BASIC_INFO>() as u32,
        )
    };
    if read == 0 {
        return Err(io::Error::last_os_error());
    }
    let Some(ticks) = u64::try_from(info.ChangeTime)
        .ok()
        .and_then(|ticks| ticks.checked_sub(UNIX_EPOCH_IN_FILE_TIME))
    else {
        return Ok(None);
    };
    Ok(SystemTime::UNIX_EPOCH.checked_add(Duration::new(
        ticks / 10_000_000,
        (ticks % 10_000_000) as u32 * 100,
    )))
}
