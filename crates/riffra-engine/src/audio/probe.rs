use super::AudioSupervisor;
use super::wire::ProbeMessage;
use riffra_api::output::{AudioDeviceProbe, DeviceChannels};
use std::io::Read;
use std::process::{Output, Stdio};
use std::sync::{Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const PROBE_TTL: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct ProbeCoordinator {
    state: Mutex<ProbeState>,
    changed: Condvar,
}

#[derive(Default)]
struct ProbeState {
    busy: bool,
    running: bool,
    generation: u64,
    last: Option<(u64, Result<AudioDeviceProbe, String>)>,
    cache: Option<CachedProbe>,
}

struct CachedProbe {
    probe: AudioDeviceProbe,
    fetched_at: Instant,
}

struct ProbePermit<'a> {
    coordinator: &'a ProbeCoordinator,
}

struct DeviceFlightGuard<'a> {
    coordinator: &'a ProbeCoordinator,
    id: u64,
    active: bool,
}

impl ProbeCoordinator {
    fn lock_state(&self) -> Result<std::sync::MutexGuard<'_, ProbeState>, String> {
        self.state
            .lock()
            .map_err(|_| "audio probe coordinator lock was poisoned".to_owned())
    }

    fn wait_until<'a>(
        &self,
        mut state: std::sync::MutexGuard<'a, ProbeState>,
        deadline: Instant,
        mut ready: impl FnMut(&ProbeState) -> bool,
    ) -> Result<std::sync::MutexGuard<'a, ProbeState>, String> {
        loop {
            if ready(&state) {
                return Ok(state);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(probe_timeout_error());
            }
            let (guard, result) = self
                .changed
                .wait_timeout(state, remaining)
                .map_err(|_| "audio probe coordinator lock was poisoned".to_owned())?;
            state = guard;
            if ready(&state) {
                return Ok(state);
            }
            if result.timed_out() {
                return Err(probe_timeout_error());
            }
        }
    }

    fn acquire(&self, timeout: Duration) -> Result<ProbePermit<'_>, String> {
        let deadline = Instant::now() + timeout;
        let state = self.lock_state()?;
        let mut state = self.wait_until(state, deadline, |state| !state.busy)?;
        state.busy = true;
        Ok(ProbePermit { coordinator: self })
    }

    fn probe_devices(
        &self,
        timeout: Duration,
        refresh: bool,
        run: impl FnOnce(Duration) -> Result<AudioDeviceProbe, String>,
    ) -> Result<AudioDeviceProbe, String> {
        let deadline = Instant::now() + timeout;
        let mut state = self.lock_state()?;
        loop {
            if state.running {
                let expected = state.generation;
                let state = self.wait_until(state, deadline, |state| {
                    state
                        .last
                        .as_ref()
                        .is_some_and(|(generation, _)| *generation >= expected)
                })?;
                return state
                    .last
                    .as_ref()
                    .map(|(_, outcome)| outcome.clone())
                    .ok_or_else(|| {
                        "audio probe coordinator finished without a result".to_owned()
                    })?;
            }
            if !refresh
                && let Some(cache) = &state.cache
                && Instant::now().saturating_duration_since(cache.fetched_at) < PROBE_TTL
            {
                return Ok(cache.probe.clone());
            }
            if state.busy {
                state = self.wait_until(state, deadline, |state| !state.busy)?;
                continue;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(probe_timeout_error());
            }
            let id = state.generation;
            state.busy = true;
            state.running = true;
            drop(state);
            let guard = DeviceFlightGuard {
                coordinator: self,
                id,
                active: true,
            };
            let outcome = run(remaining);
            return guard.finish(outcome);
        }
    }

    fn complete_device_probe(&self, id: u64, outcome: Result<AudioDeviceProbe, String>) {
        match self.state.lock() {
            Ok(mut state) => {
                if let Ok(probe) = &outcome {
                    state.cache = Some(CachedProbe {
                        probe: probe.clone(),
                        fetched_at: Instant::now(),
                    });
                }
                state.last = Some((id, outcome));
                state.running = false;
                state.busy = false;
                state.generation = state.generation.wrapping_add(1);
                self.changed.notify_all();
            }
            Err(_) => tracing::warn!("audio probe coordinator lock was poisoned"),
        }
    }
}

impl Drop for ProbePermit<'_> {
    fn drop(&mut self) {
        match self.coordinator.state.lock() {
            Ok(mut state) => {
                state.busy = false;
                self.coordinator.changed.notify_all();
            }
            Err(_) => tracing::warn!("audio probe coordinator lock was poisoned"),
        }
    }
}

impl DeviceFlightGuard<'_> {
    fn finish(
        mut self,
        outcome: Result<AudioDeviceProbe, String>,
    ) -> Result<AudioDeviceProbe, String> {
        self.active = false;
        self.coordinator
            .complete_device_probe(self.id, outcome.clone());
        outcome
    }
}

impl Drop for DeviceFlightGuard<'_> {
    fn drop(&mut self) {
        if self.active {
            self.coordinator
                .complete_device_probe(self.id, Err("audio probe was interrupted".to_owned()));
        }
    }
}

fn probe_timeout_error() -> String {
    "audio probe coordinator timed out waiting for another probe".to_owned()
}

impl AudioSupervisor {
    /// Probes devices through the same native executable used by the live runtime.
    pub(crate) fn probe_devices(
        &self,
        timeout: Duration,
        refresh: bool,
    ) -> Result<AudioDeviceProbe, String> {
        self.probe_coordinator
            .probe_devices(timeout, refresh, |remaining| {
                let output = run_probe(&self.binaries.engine, ["--probe"], remaining)?;
                if !output.status.success() {
                    return Err(format_probe_failure(&output));
                }
                match parse_probe(&output.stdout, "audioDeviceProbe")? {
                    ProbeMessage::AudioDeviceProbe {
                        drivers,
                        refreshed_at_ms,
                        message,
                        ..
                    } => Ok(AudioDeviceProbe {
                        drivers,
                        refreshed_at_ms,
                        message,
                    }),
                    ProbeMessage::DeviceChannels(_) => {
                        unreachable!("probe response type is checked")
                    }
                }
            })
    }

    /// Probes channel layouts through the live native executable.
    pub(crate) fn probe_device_channels(
        &self,
        driver: &str,
        input_device: &str,
        output_device: &str,
        timeout: Duration,
    ) -> Result<DeviceChannels, String> {
        let deadline = Instant::now() + timeout;
        let _permit = self.probe_coordinator.acquire(timeout)?;
        let output = run_probe(
            &self.binaries.engine,
            [
                "--probe-channels",
                "--audio-driver",
                driver,
                "--input-device",
                input_device,
                "--output-device",
                output_device,
            ],
            deadline.saturating_duration_since(Instant::now()),
        )?;
        if !output.status.success() {
            return Err(format_probe_failure(&output));
        }
        match parse_probe(&output.stdout, "deviceChannels")? {
            ProbeMessage::DeviceChannels(channels) => Ok(channels),
            ProbeMessage::AudioDeviceProbe { .. } => unreachable!("probe response type is checked"),
        }
    }
}

fn run_probe<'a, I>(
    executable: &std::path::Path,
    args: I,
    timeout: Duration,
) -> Result<Output, String>
where
    I: IntoIterator<Item = &'a str>,
{
    let mut command = std::process::Command::new(executable);
    command
        .args(args)
        .arg("--parent-pid")
        .arg(std::process::id().to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = riffra_host::spawn_managed_sidecar(command)
        .map_err(|error| format!("audio probe could not start: {error}"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "audio probe stdout was not piped".to_owned())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "audio probe stderr was not piped".to_owned())?;
    let stdout_reader = thread::spawn(move || read_pipe(stdout));
    let stderr_reader = thread::spawn(move || read_pipe(stderr));
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return join_probe_output(status, stdout_reader, stderr_reader);
            }
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_reader.join();
                let _ = stderr_reader.join();
                return Err(format!(
                    "audio probe timed out after {} ms",
                    timeout.as_millis()
                ));
            }
            Ok(None) => thread::sleep(Duration::from_millis(5)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_reader.join();
                let _ = stderr_reader.join();
                return Err(format!("audio probe status could not be read: {error}"));
            }
        }
    }
}

fn read_pipe(mut pipe: impl Read) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    pipe.read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn join_probe_output(
    status: std::process::ExitStatus,
    stdout_reader: thread::JoinHandle<std::io::Result<Vec<u8>>>,
    stderr_reader: thread::JoinHandle<std::io::Result<Vec<u8>>>,
) -> Result<Output, String> {
    let stdout = stdout_reader
        .join()
        .map_err(|_| "audio probe stdout reader panicked".to_owned())?
        .map_err(|error| format!("audio probe stdout could not be read: {error}"))?;
    let stderr = stderr_reader
        .join()
        .map_err(|_| "audio probe stderr reader panicked".to_owned())?
        .map_err(|error| format!("audio probe stderr could not be read: {error}"))?;
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

fn parse_probe(bytes: &[u8], expected: &str) -> Result<ProbeMessage, String> {
    let mut invalid_response = None;
    for line in bytes
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
    {
        match serde_json::from_slice::<ProbeMessage>(line) {
            Ok(response) => {
                let matches = matches!(
                    (&response, expected),
                    (ProbeMessage::AudioDeviceProbe { .. }, "audioDeviceProbe")
                        | (ProbeMessage::DeviceChannels(_), "deviceChannels")
                );
                if matches {
                    return Ok(response);
                }
            }
            Err(error) => invalid_response = Some(error),
        }
    }
    if let Some(error) = invalid_response {
        Err(format!(
            "audio probe returned no {expected} response: {error}"
        ))
    } else {
        Err(format!("audio probe returned no {expected} response"))
    }
}

fn format_probe_failure(output: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if stderr.is_empty() {
        format!("audio probe exited with status {}", output.status)
    } else {
        format!("audio probe failed: {stderr}")
    }
}

#[cfg(test)]
mod tests {
    use super::{PROBE_TTL, ProbeCoordinator, ProbeMessage, parse_probe};
    use riffra_api::output::{AudioDevicePairing, AudioDeviceProbe};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, mpsc};
    use std::time::{Duration, Instant};

    #[test]
    fn parses_audio_probe_with_unicode_device_names() {
        let ProbeMessage::AudioDeviceProbe { drivers, .. } = parse_probe(
            br#"{"type":"audioDeviceProbe","drivers":[{"name":"ASIO","accessMode":"driverManaged","devicePairing":"sameDevice","inputs":[{"name":"Focusrite","channels":[{"index":0,"name":"Input 1"}]}],"outputs":[{"name":"Focusrite","channels":[{"index":0,"name":"Output 1"}]}]},{"name":"WASAPI","accessMode":"shared","devicePairing":"independent","inputs":[],"outputs":[]}],"refreshedAtMs":1,"message":"","muteReasons":0,"limiterCeiling":0.98}"#,
            "audioDeviceProbe",
        )
        .unwrap() else { panic!("device probe expected") };

        assert_eq!(drivers[0].name, "ASIO");
        assert_eq!(drivers[0].inputs[0].name, "Focusrite");
        assert_eq!(drivers[0].inputs[0].channels[0].name, "Input 1");
        assert_eq!(drivers[0].outputs[0].channels[0].index, 0);
        assert_eq!(drivers[0].outputs[0].channels[0].name, "Output 1");
        assert_eq!(drivers[1].device_pairing, AudioDevicePairing::Independent);
        assert!(drivers[1].inputs.is_empty());
        assert!(drivers[1].outputs.is_empty());
    }

    #[test]
    fn parses_device_channels_detail() {
        let ProbeMessage::DeviceChannels(detail) = parse_probe(
            br#"{"type":"deviceChannels","driver":"ASIO","inputDevice":"Focusrite","inputChannels":[{"index":0,"name":"Analogue 1"}],"outputDevice":"Focusrite","outputChannels":[{"index":0,"name":"Output 1"}]}"#,
            "deviceChannels",
        )
        .unwrap() else { panic!("channel probe expected") };

        assert_eq!(detail.driver, "ASIO");
        assert_eq!(detail.input_channels[0].name, "Analogue 1");
        assert_eq!(detail.output_channels[0].name, "Output 1");
    }

    #[test]
    fn rejects_non_probe_messages() {
        let error = parse_probe(br#"{"type":"audioStatus"}"#, "deviceChannels").unwrap_err();

        assert!(error.contains("no deviceChannels response"));
    }

    #[test]
    fn probe_coordinator_times_out_while_busy_and_releases_after_drop() {
        let coordinator = ProbeCoordinator::default();
        let permit = coordinator.acquire(Duration::from_millis(10)).unwrap();

        let error = match coordinator.acquire(Duration::from_millis(1)) {
            Ok(_) => panic!("a second probe must wait for the first probe"),
            Err(error) => error,
        };
        assert!(error.contains("timed out waiting"));

        drop(permit);
        assert!(coordinator.acquire(Duration::from_millis(10)).is_ok());
    }

    #[test]
    fn probe_coordinator_caches_successes_within_ttl_and_honors_refresh_and_expiry() {
        let coordinator = ProbeCoordinator::default();
        let calls = AtomicUsize::new(0);
        let produce = || {
            let number = calls.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(AudioDeviceProbe {
                refreshed_at_ms: number as u64,
                message: format!("probe {number}"),
                ..Default::default()
            })
        };

        let first = coordinator
            .probe_devices(Duration::from_secs(1), false, |_| produce())
            .unwrap();
        let second = coordinator
            .probe_devices(Duration::from_secs(1), false, |_| produce())
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(second.refreshed_at_ms, first.refreshed_at_ms);

        let refreshed = coordinator
            .probe_devices(Duration::from_secs(1), true, |_| produce())
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(refreshed.refreshed_at_ms, 2);

        coordinator
            .state
            .lock()
            .unwrap()
            .cache
            .as_mut()
            .unwrap()
            .fetched_at = Instant::now() - PROBE_TTL;
        let expired = coordinator
            .probe_devices(Duration::from_secs(1), false, |_| produce())
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert_eq!(expired.refreshed_at_ms, 3);
    }

    #[test]
    fn probe_coordinator_does_not_cache_failures() {
        let coordinator = ProbeCoordinator::default();
        let calls = AtomicUsize::new(0);
        let fail = || {
            calls.fetch_add(1, Ordering::SeqCst);
            Err("probe failed".to_owned())
        };

        assert!(
            coordinator
                .probe_devices(Duration::from_secs(1), false, |_| fail())
                .is_err()
        );
        assert!(
            coordinator
                .probe_devices(Duration::from_secs(1), false, |_| fail())
                .is_err()
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn probe_coordinator_singleflights_concurrent_probe_requests() {
        let coordinator = Arc::new(ProbeCoordinator::default());
        let calls = Arc::new(AtomicUsize::new(0));
        let (entered_sender, entered_receiver) = mpsc::channel();
        let (release_sender, release_receiver) = mpsc::channel();

        let leader = {
            let coordinator = Arc::clone(&coordinator);
            let calls = Arc::clone(&calls);
            std::thread::spawn(move || {
                coordinator.probe_devices(Duration::from_secs(5), false, |_| {
                    calls.fetch_add(1, Ordering::SeqCst);
                    entered_sender.send(()).unwrap();
                    release_receiver
                        .recv_timeout(Duration::from_secs(5))
                        .unwrap();
                    Ok(AudioDeviceProbe {
                        refreshed_at_ms: 41,
                        message: "shared".into(),
                        ..Default::default()
                    })
                })
            })
        };
        entered_receiver
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            release_sender.send(()).unwrap();
        });

        let follower = coordinator
            .probe_devices(Duration::from_secs(5), false, |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(AudioDeviceProbe {
                    refreshed_at_ms: 99,
                    message: "follower".into(),
                    ..Default::default()
                })
            })
            .unwrap();
        let leader = leader.join().unwrap().unwrap();
        releaser.join().unwrap();

        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(leader.message, "shared");
        assert_eq!(follower.message, "shared");
        assert_eq!(follower.refreshed_at_ms, 41);
    }
}
