use crate::RunFailure;
use crate::args::ServeArgs;
use crate::resources;
use riffra_control::{LoggedProcess, read_endpoint, start_process_log};
use riffra_runtime::{DawHost, HostConfig, NoopHostEventSink};
use signal_hook::consts::SIGINT;
#[cfg(unix)]
use signal_hook::consts::SIGTERM;
use signal_hook::flag;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

struct ClientProcessWatch {
    #[cfg(windows)]
    handle: windows_sys::Win32::Foundation::HANDLE,
    #[cfg(unix)]
    pid: u32,
}

impl ClientProcessWatch {
    fn new(pid: u32) -> Result<Self, String> {
        if pid == 0 || pid > i32::MAX as u32 {
            return Err(format!("managed client process PID {pid} is invalid"));
        }
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE};

            // SAFETY: OpenProcess only reads the pid and access mask. The
            // returned handle is owned by this watch and closed in Drop.
            let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
            if handle.is_null() {
                return Err(format!("managed client process PID {pid} is not running"));
            }
            Ok(Self { handle })
        }
        #[cfg(unix)]
        {
            if !riffra_control::process_is_alive(pid) {
                return Err(format!("managed client process PID {pid} is not running"));
            }
            Ok(Self { pid })
        }
        #[cfg(not(any(windows, unix)))]
        {
            let _ = pid;
            Err("managed client process monitoring is unsupported on this platform".into())
        }
    }

    fn is_alive(&self) -> bool {
        #[cfg(windows)]
        {
            use windows_sys::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
            use windows_sys::Win32::System::Threading::WaitForSingleObject;

            // SAFETY: the handle was opened for synchronization and remains
            // valid until this watch is dropped.
            let result = unsafe { WaitForSingleObject(self.handle, 0) };
            if result == WAIT_TIMEOUT {
                true
            } else if result == WAIT_OBJECT_0 {
                false
            } else {
                tracing::warn!(
                    error = %std::io::Error::last_os_error(),
                    "managed client process wait failed"
                );
                false
            }
        }
        #[cfg(unix)]
        {
            riffra_control::process_is_alive(self.pid)
        }
        #[cfg(not(any(windows, unix)))]
        {
            false
        }
    }
}

#[cfg(windows)]
impl Drop for ClientProcessWatch {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::CloseHandle;

        // SAFETY: the handle was opened by this watch and is closed once.
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

/// Runs the foreground live Host until the process receives a termination
/// signal, a client asks it to stop, or its managed client process exits.
pub fn run(data_root: PathBuf, args: ServeArgs) -> Result<(), RunFailure> {
    if let Err(error) =
        start_process_log(&data_root, LoggedProcess::Host, env!("CARGO_PKG_VERSION"))
    {
        eprintln!("riffra: {error}");
    }
    tracing::info!(
        data_root = %data_root.display(),
        safe_mode = args.safe_mode,
        managed_by_client_pid = args.managed_by_client_pid,
        "Riffra Host is starting"
    );
    let result = serve(&data_root, &args);
    match &result {
        Ok(()) => tracing::info!("Riffra Host stopped"),
        Err(failure) => tracing::error!(%failure, "Riffra Host failed"),
    }
    result
}

fn serve(data_root: &Path, args: &ServeArgs) -> Result<(), RunFailure> {
    let client_watch = args
        .managed_by_client_pid
        .map(ClientProcessWatch::new)
        .transpose()?;
    let mut config = HostConfig::new(
        data_root.to_path_buf(),
        resources::built_in_instruments_root()?,
        resources::showcase_resources_root()?,
    )
    .map_err(|error| format!("serve configuration could not be created: {error}"))?;
    config.safe_mode = args.safe_mode;
    let host = DawHost::open(config, Arc::new(NoopHostEventSink))?;
    let descriptor = read_endpoint(data_root)?;
    eprintln!(
        "riffra serve ready: {} (instance {})",
        riffra_control::endpoint_path(data_root).display(),
        descriptor.instance_id
    );

    let stopped = Arc::new(AtomicBool::new(false));
    flag::register(SIGINT, Arc::clone(&stopped))
        .map_err(|error| format!("SIGINT handler could not be installed: {error}"))?;
    #[cfg(unix)]
    flag::register(SIGTERM, Arc::clone(&stopped))
        .map_err(|error| format!("SIGTERM handler could not be installed: {error}"))?;
    let reason = loop {
        if stopped.load(Ordering::Acquire) {
            break "termination signal";
        }
        if host.shutdown_requested() {
            break "client request";
        }
        if client_watch.as_ref().is_some_and(|watch| !watch.is_alive()) {
            break "managing client exited";
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    tracing::info!(reason, "Riffra Host is shutting down");
    host.shutdown();
    Ok(())
}
