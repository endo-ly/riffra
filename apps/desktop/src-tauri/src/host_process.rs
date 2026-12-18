//! Launching the Desktop-owned Riffra Host process.

use std::path::Path;
use std::process::{Command, Stdio};

/// Builds the command for a Desktop-owned `riffra serve` process.
///
/// The Host is intentionally not attached to the Desktop's managed-sidecar Job
/// Object: when the Desktop is forced to stop, the Host must keep running long
/// enough to observe its client PID disappear and shut down gracefully.
pub(crate) fn detached_host_command(program: &Path) -> Command {
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

#[cfg(windows)]
pub(crate) fn process_executable(pid: u32) -> Result<std::path::PathBuf, String> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };

    if pid == 0 || pid > i32::MAX as u32 {
        return Err("process id is invalid".into());
    }
    // SAFETY: OpenProcess only reads the pid and access mask. The process
    // handle is released before returning. QueryFullProcessImageNameW writes
    // at most `size` UTF-16 units into the local buffer.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return Err(format!(
            "process executable for PID {pid} could not be opened: {}",
            std::io::Error::last_os_error()
        ));
    }
    let mut buffer = vec![0u16; 32 * 1024];
    let mut size = buffer.len() as u32;
    let resolved = unsafe { QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut size) };
    let error = std::io::Error::last_os_error();
    unsafe {
        let _ = CloseHandle(handle);
    }
    if resolved == 0 {
        return Err(format!(
            "process executable for PID {pid} could not be resolved: {error}"
        ));
    }
    buffer.truncate(size as usize);
    Ok(std::path::PathBuf::from(OsString::from_wide(&buffer)))
}
