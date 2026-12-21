//! Process conventions shared by a Host and the processes that start it.

use std::time::Duration;

/// Exit code of a Host that could not start because another Host still owns
/// its Data Root.
pub const EXIT_DATA_ROOT_IN_USE: i32 = 3;

/// Longest time a Host takes to shut down, including saving plugin state.
pub const HOST_SHUTDOWN_BUDGET: Duration = Duration::from_secs(60);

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
        let exists = exists || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
        if !exists {
            return false;
        }
        #[cfg(target_os = "linux")]
        {
            std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .map_or(true, |stat| !process_stat_is_zombie(&stat))
        }
        #[cfg(not(target_os = "linux"))]
        {
            true
        }
    }

    #[cfg(not(any(windows, unix)))]
    {
        let _ = pid;
        true
    }
}

#[cfg(target_os = "linux")]
fn process_stat_is_zombie(stat: &str) -> bool {
    stat.rsplit_once(')')
        .and_then(|(_, rest)| rest.trim_start().chars().next())
        .is_some_and(|state| state == 'Z')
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

    #[cfg(target_os = "linux")]
    #[test]
    fn zombie_process_state_is_recognized() {
        assert!(process_stat_is_zombie("123 (riffra host) Z 1 2 3"));
        assert!(!process_stat_is_zombie("123 (riffra host) S 1 2 3"));
    }
}
