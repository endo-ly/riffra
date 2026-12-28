//! Launching and stopping the `riffra web` child process.

use super::failure::BrowserAccessFailure;
use crate::child_process::{hidden_command, terminate_child, wait_for_exit_within};
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, ChildStderr, ChildStdin, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// The loopback port `riffra web` listens on and Tailscale Serve forwards to.
pub(super) const WEB_PORT: u16 = 4820;
const READY_TIMEOUT: Duration = Duration::from_secs(10);
const STOP_TIMEOUT: Duration = Duration::from_secs(7);
const READY_LINE: &str = "riffra web ready";

/// The command values needed to launch `riffra web`.
pub(super) struct WebLaunch {
    pub(super) instance_id: String,
    pub(super) origin: String,
    pub(super) login: String,
}

/// Launches and monitors the `riffra web` child process.
pub(super) trait WebLauncher: Send + Sync + 'static {
    /// Starts `riffra web` and waits until it reports readiness.
    fn launch(&self, launch: &WebLaunch) -> Result<Arc<dyn RunningWeb>, BrowserAccessFailure>;
}

/// A running `riffra web` child process.
pub(super) trait RunningWeb: Send + Sync + 'static {
    /// Blocks until the process exits and returns its last non-empty stderr line.
    fn wait_for_exit(&self) -> Option<String>;
    /// Stops the process, forcing it after the shutdown deadline.
    fn stop(&self);
}

/// Runs the bundled `riffra web` as a child process.
pub(super) struct WebProcessLauncher {
    riffra_binary: PathBuf,
    web_root: PathBuf,
}

impl WebProcessLauncher {
    /// Creates a launcher that runs the bundled `riffra` executable.
    pub(super) fn new(riffra_binary: PathBuf, web_root: PathBuf) -> Self {
        Self {
            riffra_binary,
            web_root,
        }
    }
}

impl WebLauncher for WebProcessLauncher {
    fn launch(&self, launch: &WebLaunch) -> Result<Arc<dyn RunningWeb>, BrowserAccessFailure> {
        let mut command = hidden_command(&self.riffra_binary);
        command
            .arg("--host")
            .arg(&launch.instance_id)
            .arg("web")
            .arg("--origin")
            .arg(&launch.origin)
            .arg("--allow-user")
            .arg(&launch.login)
            .arg("--port")
            .arg(WEB_PORT.to_string())
            .arg("--managed-by-stdin")
            .env("RIFFRA_WEB_ROOT", &self.web_root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|error| {
            BrowserAccessFailure::WebStopped(format!("riffra web could not be started: {error}"))
        })?;
        let stdin = child.stdin.take().expect("riffra web stdin is piped");
        let stdout = child.stdout.take().expect("riffra web stdout is piped");
        let stderr = child.stderr.take().expect("riffra web stderr is piped");
        let web = RiffraWebProcess {
            child: Mutex::new(child),
            stdin: Mutex::new(Some(stdin)),
            stderr_reader: Mutex::new(Some(thread::spawn(move || log_stderr(stderr)))),
        };
        let (first_line_sender, first_line) = mpsc::channel();
        thread::spawn(move || {
            let mut line = String::new();
            let read = BufReader::new(stdout).read_line(&mut line);
            // The launch may already have given up waiting.
            let _ = first_line_sender.send(read.map(|_| line));
        });
        let problem = match first_line.recv_timeout(READY_TIMEOUT) {
            Ok(Ok(line)) if line.trim_end() == READY_LINE => return Ok(Arc::new(web)),
            Ok(Ok(_)) => "riffra web stopped before it was ready".to_owned(),
            Ok(Err(error)) => format!("riffra web output could not be read: {error}"),
            Err(_) => format!(
                "riffra web was not ready within {} seconds",
                READY_TIMEOUT.as_secs()
            ),
        };
        terminate_child(&mut web.lock_child());
        Err(BrowserAccessFailure::WebStopped(
            web.wait_for_exit().unwrap_or(problem),
        ))
    }
}

struct RiffraWebProcess {
    child: Mutex<Child>,
    /// Closing it asks `riffra web` to stop.
    stdin: Mutex<Option<ChildStdin>>,
    stderr_reader: Mutex<Option<JoinHandle<Option<String>>>>,
}

impl RiffraWebProcess {
    fn lock_child(&self) -> MutexGuard<'_, Child> {
        self.child
            .lock()
            .expect("riffra web process lock was poisoned")
    }
}

impl RunningWeb for RiffraWebProcess {
    fn wait_for_exit(&self) -> Option<String> {
        let reader = self
            .stderr_reader
            .lock()
            .expect("riffra web stderr reader lock was poisoned")
            .take()?;
        // The pipe closes when the process ends.
        reader.join().unwrap_or_else(|_| {
            tracing::warn!("riffra web stderr reader panicked");
            None
        })
    }

    fn stop(&self) {
        drop(
            self.stdin
                .lock()
                .expect("riffra web stdin lock was poisoned")
                .take(),
        );
        let mut child = self.lock_child();
        match wait_for_exit_within(&mut child, STOP_TIMEOUT) {
            Ok(Some(_)) => return,
            Ok(None) => tracing::warn!("riffra web did not stop in time; terminating it"),
            Err(error) => {
                tracing::warn!(%error, "riffra web process status could not be read");
            }
        }
        terminate_child(&mut child);
    }
}

impl Drop for RiffraWebProcess {
    fn drop(&mut self) {
        terminate_child(&mut self.lock_child());
    }
}

/// Copies stderr to the log until the process ends and returns its last
/// non-empty line.
fn log_stderr(stderr: ChildStderr) -> Option<String> {
    let mut last = None;
    for line in BufReader::new(stderr).split(b'\n') {
        let line = match line {
            Ok(line) => String::from_utf8_lossy(&line).trim().to_owned(),
            Err(error) => {
                tracing::warn!(%error, "riffra web stderr could not be read");
                break;
            }
        };
        if !line.is_empty() {
            tracing::info!(line, "riffra web stderr");
            last = Some(line);
        }
    }
    last
}
