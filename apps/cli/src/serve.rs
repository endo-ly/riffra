use crate::args::ServeArgs;
use crate::resources;
use riffra_control::read_endpoint;
use riffra_runtime::{DawHost, HostConfig, NoopHostEventSink};
use signal_hook::consts::SIGINT;
#[cfg(unix)]
use signal_hook::consts::SIGTERM;
use signal_hook::flag;
use std::path::PathBuf;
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
/// signal or its managed client process exits.
pub fn run(data_root: PathBuf, args: ServeArgs) -> Result<(), String> {
    let ServeArgs {
        safe_mode,
        managed_by_client_pid,
    } = args;
    let client_watch = managed_by_client_pid
        .map(ClientProcessWatch::new)
        .transpose()?;
    let mut config = HostConfig::new(
        data_root.clone(),
        resources::built_in_instruments_root()?,
        resources::showcase_resources_root()?,
    )
    .map_err(|error| format!("serve configuration could not be created: {error}"))?;
    config.safe_mode = safe_mode;
    let host =
        DawHost::open(config, Arc::new(NoopHostEventSink)).map_err(|error| error.to_string())?;
    let descriptor = read_endpoint(&data_root)?;
    eprintln!(
        "riffra serve ready: {} (instance {})",
        riffra_control::endpoint_path(&data_root).display(),
        descriptor.instance_id
    );

    let stopped = Arc::new(AtomicBool::new(false));
    flag::register(SIGINT, Arc::clone(&stopped))
        .map_err(|error| format!("SIGINT handler could not be installed: {error}"))?;
    #[cfg(unix)]
    flag::register(SIGTERM, Arc::clone(&stopped))
        .map_err(|error| format!("SIGTERM handler could not be installed: {error}"))?;
    while !stopped.load(Ordering::Acquire)
        && !host.shutdown_requested()
        && client_watch
            .as_ref()
            .is_none_or(ClientProcessWatch::is_alive)
    {
        std::thread::sleep(Duration::from_millis(100));
    }
    host.shutdown();
    Ok(())
}
