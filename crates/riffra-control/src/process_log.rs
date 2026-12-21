//! Diagnostic log files of the long-lived Riffra processes.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Size at which the previous log is set aside when a process starts.
const MAX_LOG_SIZE: u64 = 5 * 1024 * 1024;

/// The long-lived processes that keep a log below a Data Root.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LoggedProcess {
    Desktop,
    Host,
}

impl LoggedProcess {
    const fn file_name(self) -> &'static str {
        match self {
            Self::Desktop => "desktop.log",
            Self::Host => "host.log",
        }
    }
}

/// Returns the log file one process writes below `data_root`.
pub fn process_log_path(data_root: &Path, process: LoggedProcess) -> PathBuf {
    data_root.join("logs").join(process.file_name())
}

/// Sends this process's `tracing` output and panics to its log file.
///
/// # Errors
/// Fails when the log file cannot be opened or this process already has a
/// `tracing` subscriber.
pub fn start_process_log(
    data_root: &Path,
    process: LoggedProcess,
    version: &str,
) -> Result<(), String> {
    let path = process_log_path(data_root, process);
    let file = open_log(&path)
        .map_err(|error| format!("log file {} could not be opened: {error}", path.display()))?;
    tracing_subscriber::fmt()
        .with_writer(Mutex::new(file))
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .try_init()
        .map_err(|error| format!("process log could not start: {error}"))?;
    let report_to_stderr = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        tracing::error!(%panic, "process panicked");
        report_to_stderr(panic);
    }));
    tracing::info!(pid = std::process::id(), version, "process log started");
    Ok(())
}

fn open_log(path: &Path) -> io::Result<File> {
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory)?;
    }
    if fs::metadata(path).is_ok_and(|metadata| metadata.len() > MAX_LOG_SIZE) {
        fs::rename(path, path.with_extension("previous.log"))?;
    }
    OpenOptions::new().create(true).append(true).open(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn a_log_continues_across_starts_until_it_outgrows_its_limit() {
        // Arrange
        let root = std::env::temp_dir().join(format!("riffra-log-{}", crate::new_instance_id()));
        let path = process_log_path(&root, LoggedProcess::Host);

        // Act
        open_log(&path).unwrap().write_all(b"first\n").unwrap();
        open_log(&path).unwrap().write_all(b"second\n").unwrap();
        let continued = fs::read_to_string(&path).unwrap();
        fs::write(&path, vec![b'x'; MAX_LOG_SIZE as usize + 1]).unwrap();
        drop(open_log(&path).unwrap());

        // Assert
        assert_eq!(continued, "first\nsecond\n");
        assert_eq!(fs::metadata(&path).unwrap().len(), 0);
        assert!(path.with_extension("previous.log").exists());
        let _ = fs::remove_dir_all(root);
    }
}
