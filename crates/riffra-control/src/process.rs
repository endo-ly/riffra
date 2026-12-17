//! Operating-system process inspection helpers.

/// Returns whether the operating system still has a live process for `pid`.
pub fn process_is_alive(pid: u32) -> bool {
    if pid == 0 || pid > i32::MAX as u32 {
        return false;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };

        // SAFETY: OpenProcess only reads the pid and the access mask. The
        // process handle is released before returning, and GetExitCodeProcess
        // writes only to the local exit-code variable.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            false
        } else {
            let mut exit_code = 0;
            let running = unsafe { GetExitCodeProcess(handle, &mut exit_code) != 0 }
                && exit_code == STILL_ACTIVE as u32;
            unsafe {
                let _ = CloseHandle(handle);
            }
            running
        }
    }

    #[cfg(unix)]
    {
        // SAFETY: kill with signal 0 only probes for process existence.
        let exists = unsafe { libc::kill(pid as libc::pid_t, 0) == 0 };
        exists || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }

    #[cfg(not(any(windows, unix)))]
    {
        let _ = pid;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_current_process_is_reported_as_alive() {
        // Arrange
        let pid = std::process::id();

        // Act
        let alive = process_is_alive(pid);

        // Assert
        assert!(alive);
    }
}
