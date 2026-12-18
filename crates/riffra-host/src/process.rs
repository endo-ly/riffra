//! Managed sidecar process spawning.

use std::io;
use std::process::{Child, Command, Stdio};

#[cfg(windows)]
use std::ffi::c_void;
#[cfg(windows)]
use std::os::windows::io::AsRawHandle;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
use std::sync::OnceLock;

#[cfg(windows)]
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
#[cfg(windows)]
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK, JOBOBJECT_BASIC_LIMIT_INFORMATION,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Returns whether the operating system still has a live process for `pid`.
pub(crate) fn process_is_alive(pid: u32) -> bool {
    if pid == 0 || pid > i32::MAX as u32 {
        return false;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };

        // SAFETY: OpenProcess only reads the pid and access mask. The handle
        // is closed before returning and the exit code is written to a local.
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

/// Spawns a bundled sidecar process with its standard input held as a pipe
/// and, on Windows, a managed Job Object attached for crash containment.
///
/// # Errors
///
/// Returns the operating system error when the process cannot be started.
pub fn spawn_managed_sidecar(mut command: Command) -> io::Result<Child> {
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    command.stdin(Stdio::piped());
    let child = command.spawn()?;
    #[cfg(windows)]
    assign_to_managed_job(&child);
    Ok(child)
}

#[cfg(windows)]
struct ManagedJob(HANDLE);

#[cfg(windows)]
unsafe impl Send for ManagedJob {}

#[cfg(windows)]
unsafe impl Sync for ManagedJob {}

#[cfg(windows)]
fn managed_job() -> Option<HANDLE> {
    static JOB: OnceLock<Option<ManagedJob>> = OnceLock::new();
    JOB.get_or_init(|| {
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if handle.is_null() {
            tracing::warn!(
                error = %io::Error::last_os_error(),
                "managed sidecar job object could not be created; sidecars will start without job containment"
            );
            return None;
        }
        let limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
            BasicLimitInformation: JOBOBJECT_BASIC_LIMIT_INFORMATION {
                LimitFlags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
                    | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK,
                ..Default::default()
            },
            ..Default::default()
        };
        let configured = unsafe {
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast::<c_void>(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if configured == 0 {
            tracing::warn!(
                error = %io::Error::last_os_error(),
                "managed sidecar job object could not be configured; sidecars will start without job containment"
            );
            unsafe { CloseHandle(handle) };
            return None;
        }
        Some(ManagedJob(handle))
    })
    .as_ref()
    .map(|job| job.0)
}

#[cfg(windows)]
fn assign_to_managed_job(child: &Child) {
    let Some(job) = managed_job() else {
        return;
    };
    let process = child.as_raw_handle() as HANDLE;
    if unsafe { AssignProcessToJobObject(job, process) } == 0 {
        tracing::warn!(
            error = %io::Error::last_os_error(),
            "sidecar could not be assigned to the managed job object; continuing without job containment"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::thread;
    use std::time::{Duration, Instant};

    const HELPER_ENV: &str = "RIFFRA_TEST_MANAGED_SIDECAR_HELPER";
    const PID_FILE_ENV: &str = "RIFFRA_TEST_MANAGED_SIDECAR_PID_FILE";

    struct HelperGuard(Child);

    impl Drop for HelperGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[cfg(windows)]
    fn long_lived_child() -> Command {
        let mut command = Command::new("ping");
        command
            .args(["-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    #[cfg(not(windows))]
    fn long_lived_child() -> Command {
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", "cat >/dev/null"])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    #[test]
    fn managed_sidecar_exits_after_its_parent_is_forced_to_stop() {
        let pid_file = std::env::temp_dir().join(format!(
            "riffra-managed-sidecar-{}-{}.pid",
            std::process::id(),
            riffra_core::new_instance_id()
        ));

        if std::env::var_os(HELPER_ENV).is_some() {
            let pid_file = PathBuf::from(
                std::env::var_os(PID_FILE_ENV).expect("helper pid file path is required"),
            );
            let mut child = spawn_managed_sidecar(long_lived_child())
                .expect("helper should spawn a managed sidecar");
            fs::write(&pid_file, child.id().to_string())
                .expect("helper should publish the managed sidecar pid");
            let _request_pipe = child.stdin.take();
            child
                .wait()
                .expect("helper should wait for its managed sidecar");
            return;
        }

        // Arrange
        let _ = fs::remove_file(&pid_file);
        let mut helper = HelperGuard(
            Command::new(std::env::current_exe().expect("test executable path"))
                .args([
                    "--exact",
                    "process::tests::managed_sidecar_exits_after_its_parent_is_forced_to_stop",
                    "--nocapture",
                ])
                .env(HELPER_ENV, "1")
                .env(PID_FILE_ENV, &pid_file)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("helper process should start"),
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        let managed_pid = loop {
            if let Ok(contents) = fs::read_to_string(&pid_file)
                && let Ok(pid) = contents.trim().parse::<u32>()
            {
                break pid;
            }
            assert!(
                Instant::now() < deadline,
                "helper did not publish the managed sidecar pid"
            );
            thread::sleep(Duration::from_millis(25));
        };
        assert!(
            process_is_alive(managed_pid),
            "managed sidecar exited before its parent was forced to stop"
        );

        // Act
        helper.0.kill().expect("helper process should be killed");
        helper.0.wait().expect("helper process should be reaped");

        // Assert
        let deadline = Instant::now() + Duration::from_secs(10);
        while process_is_alive(managed_pid) {
            assert!(
                Instant::now() < deadline,
                "managed sidecar {managed_pid} remained after its parent was forced to stop"
            );
            thread::sleep(Duration::from_millis(50));
        }
        let _ = fs::remove_file(&pid_file);
    }
}
