//! Launching and supervising child processes.

use std::path::Path;
use std::process::{Child, Command, ExitStatus};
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
