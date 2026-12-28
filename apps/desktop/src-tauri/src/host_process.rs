//! Launching the Desktop-owned Riffra Host process.

use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const PROCESS_POLL_INTERVAL: Duration = Duration::from_millis(20);

/// Waits for the child to exit before the deadline.
pub(crate) fn wait_for_exit_within(
    child: &mut Child,
    timeout: Duration,
) -> std::io::Result<Option<ExitStatus>> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        thread::sleep(PROCESS_POLL_INTERVAL);
    }
}

/// Terminates the child and reaps its exit status.
pub(crate) fn terminate_child(child: &mut Child) {
    if let Err(error) = child.kill()
        && !matches!(child.try_wait(), Ok(Some(_)))
    {
        tracing::warn!(%error, "child process could not be terminated");
    }
    if let Err(error) = child.wait() {
        tracing::warn!(%error, "child process could not be reaped");
    }
}

/// Builds a command that runs without opening a console window on Windows.
pub(crate) fn hidden_command(program: &Path) -> Command {
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// Builds the command for a Desktop-owned `riffra serve` process.
///
/// The Host is intentionally not attached to the Desktop's managed-sidecar Job
/// Object: when the Desktop is forced to stop, the Host must keep running long
/// enough to observe its client PID disappear and shut down gracefully.
pub(crate) fn detached_host_command(program: &Path) -> Command {
    let mut command = hidden_command(program);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

/// Rejects an update while another process runs from the installation
/// directory, because the installer must replace those binaries on Windows.
///
/// The Desktop and the processes it started are not counted: they stop before
/// the installer runs.
///
/// # Errors
/// Fails with the names of the processes to close, or when the running
/// processes cannot be listed.
pub(crate) fn ensure_installation_unused() -> Result<(), String> {
    #[cfg(not(windows))]
    {
        Ok(())
    }
    #[cfg(windows)]
    {
        let current_executable = std::env::current_exe()
            .map_err(|error| format!("Riffra executable path could not be resolved: {error}"))?;
        let install_directory = current_executable
            .parent()
            .ok_or_else(|| "Riffra executable has no parent directory".to_string())?;
        let users = installation_users(
            &running_processes()?,
            std::process::id(),
            install_directory,
            |pid| process_executable(pid).ok(),
        );
        if users.is_empty() {
            return Ok(());
        }
        Err(format!(
            "Other programs are using Riffra: {}. Close them, including AI clients connected to Riffra, then install the update again",
            users.join(", ")
        ))
    }
}

#[cfg(windows)]
#[derive(Clone, Copy)]
struct RunningProcess {
    pid: u32,
    parent_pid: u32,
}

#[cfg(windows)]
fn installation_users(
    processes: &[RunningProcess],
    desktop_pid: u32,
    install_directory: &Path,
    executable: impl Fn(u32) -> Option<std::path::PathBuf>,
) -> Vec<String> {
    let mut own = std::collections::HashSet::from([desktop_pid]);
    loop {
        let known = own.len();
        for process in processes {
            if own.contains(&process.parent_pid) {
                own.insert(process.pid);
            }
        }
        if own.len() == known {
            break;
        }
    }
    processes
        .iter()
        .filter(|process| !own.contains(&process.pid))
        .filter_map(|process| {
            // A process this user cannot inspect does not run from the
            // per-user installation directory.
            let path = executable(process.pid)?;
            let in_directory = path.parent().is_some_and(|directory| {
                directory
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&install_directory.to_string_lossy())
            });
            in_directory.then(|| {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                format!("{name} (PID {})", process.pid)
            })
        })
        .collect()
}

#[cfg(windows)]
fn running_processes() -> Result<Vec<RunningProcess>, String> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    // SAFETY: the snapshot handle is checked before use and released before
    // returning. The process functions write only to the local entry, whose
    // size field is set as they require.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(format!(
                "Running processes could not be listed: {}",
                std::io::Error::last_os_error()
            ));
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut processes = Vec::new();
        let mut found = Process32FirstW(snapshot, &mut entry) != 0;
        while found {
            processes.push(RunningProcess {
                pid: entry.th32ProcessID,
                parent_pid: entry.th32ParentProcessID,
            });
            found = Process32NextW(snapshot, &mut entry) != 0;
        }
        let _ = CloseHandle(snapshot);
        Ok(processes)
    }
}

#[cfg(windows)]
fn process_executable(pid: u32) -> Result<std::path::PathBuf, String> {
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

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn only_processes_outside_the_desktop_tree_block_an_update() {
        // Arrange
        let install = Path::new(r"C:\Apps\Riffra");
        let process = |pid, parent_pid| RunningProcess { pid, parent_pid };
        // An engine (12) below the managed Host (11), an MCP server (20), and
        // an unrelated program (30).
        let processes = [
            process(12, 11),
            process(11, 10),
            process(10, 1),
            process(20, 2),
            process(30, 2),
        ];
        let executable = |pid| {
            Some(PathBuf::from(match pid {
                30 => r"C:\Other\riffra.exe",
                10 => r"C:\Apps\Riffra\riffra-desktop.exe",
                12 => r"C:\Apps\Riffra\riffra-engine.exe",
                _ => r"c:\apps\riffra\riffra.exe",
            }))
        };

        // Act
        let users = installation_users(&processes, 10, install, executable);

        // Assert
        assert_eq!(users, ["riffra.exe (PID 20)"]);
    }

    #[test]
    fn the_running_process_is_listed_with_its_executable() {
        // Act
        let processes = running_processes().unwrap();

        // Assert
        let pid = std::process::id();
        assert!(processes.iter().any(|process| process.pid == pid));
        assert_eq!(
            process_executable(pid).unwrap(),
            std::env::current_exe().unwrap()
        );
    }
}
