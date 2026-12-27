use super::AudioSupervisor;
use super::StartupState;
use super::command_bus::{CommandBus, fail_pending_requests};
use super::error::{NativeAudioError, NativeAudioResult};
use super::protocol::{set_faulted, set_starting};
use super::recovery::RecoveryState;
use super::sidecar_process::{ChildProcess, SidecarProcess};
use crate::model::RuntimeRestarted;
use crate::preferences::AudioPreferences;
use crate::{HostEvent, RuntimeBinaries, SharedHostEventSink};
use riffra_api::output::{AudioState, AudioStatus, RecordingStatus};
use std::io::{BufRead, BufReader};
use std::process::{ChildStderr, ChildStdout, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub(super) fn remaining_timeout(
    deadline: Instant,
    maximum: Duration,
) -> NativeAudioResult<Duration> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        Err(NativeAudioError::DeadlineExpired)
    } else {
        Ok(remaining.min(maximum))
    }
}

struct SpawnedSidecar {
    child: ChildProcess,
    stdout: ChildStdout,
    stderr: ChildStderr,
}

impl AudioSupervisor {
    /// Creates a supervisor that never starts a sidecar and reports Offline.
    #[cfg(any(test, feature = "test-support"))]
    pub fn offline(message: impl Into<String>) -> Self {
        Self::offline_with_events(message, Arc::new(crate::NoopHostEventSink))
    }

    pub fn offline_with_events(message: impl Into<String>, events: SharedHostEventSink) -> Self {
        let process = Arc::new(SidecarProcess::new(true));
        let startup_transition_gate = Arc::clone(&process.startup_transition_gate);
        Self {
            status: Arc::new(Mutex::new(AudioStatus {
                state: AudioState::Offline,
                driver: None,
                input_device: None,
                input_channel: None,
                input_channels: Vec::new(),
                active_input_channels: Vec::new(),
                output_device: None,
                output_channels: Vec::new(),
                active_output_channels: Vec::new(),
                sample_rate: None,
                buffer_size: None,
                round_trip_ms: None,
                timeline_tick: None,
                recording: RecordingStatus::default(),
                midi_inputs: Vec::new(),
                midi_outputs: Vec::new(),
                midi_input_active: false,
                midi_messages: 0,
                last_midi_note: None,
                input_peak: 0.0,
                output_peak: 0.0,
                invalid_samples: 0,
                feedback_suspected: false,
                previewing: false,
                instrument_previewing: false,
                mute_reasons: 0,
                device_silenced: false,
                internal_effect_meters: Vec::new(),
                diagnostics: Default::default(),
                message: message.into(),
            })),
            command_bus: Arc::new(CommandBus::new()),
            process,
            recovery: Arc::new(RecoveryState::new(AudioPreferences::default())),
            startup_state: Arc::new(std::sync::atomic::AtomicU8::new(
                StartupState::Completed as u8,
            )),
            startup_transition_gate,
            probe_coordinator: Arc::new(super::probe::ProbeCoordinator::default()),
            binaries: Arc::new(RuntimeBinaries::new(
                std::path::PathBuf::new(),
                std::path::PathBuf::from("sonalloy"),
            )),
            data_root: None,
            events,
            #[cfg(any(test, feature = "test-support"))]
            simulated_commands: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            audio_environment_revision: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            projection_duration_ms: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            protocol_errors: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            recording_completion: Arc::new((Mutex::new(None), std::sync::Condvar::new())),
            recording_finalization_pending: Arc::new(Mutex::new(None)),
            crash_breadcrumb_path: None,
            quarantine: Arc::new(Mutex::new(super::crash::RuntimeQuarantine::default())),
            restart_breaker: Arc::new(Mutex::new(super::crash::SidecarRestartBreaker::default())),
        }
    }

    /// Creates an offline supervisor whose status commands succeed locally.
    #[cfg(any(test, feature = "test-support"))]
    pub fn offline_with_simulated_status_commands(
        message: impl Into<String>,
        events: SharedHostEventSink,
    ) -> Self {
        let supervisor = Self::offline_with_events(message, events);
        supervisor
            .simulated_commands
            .store(true, std::sync::atomic::Ordering::Release);
        supervisor
    }

    pub fn start(
        binaries: &RuntimeBinaries,
        preferences: AudioPreferences,
        events: SharedHostEventSink,
        crash_breadcrumb_path: Option<std::path::PathBuf>,
        data_root: &std::path::Path,
    ) -> Self {
        let status = Arc::new(Mutex::new(AudioStatus {
            state: AudioState::Starting,
            driver: None,
            input_device: None,
            input_channel: None,
            input_channels: Vec::new(),
            active_input_channels: Vec::new(),
            output_device: None,
            output_channels: Vec::new(),
            active_output_channels: Vec::new(),
            sample_rate: None,
            buffer_size: None,
            round_trip_ms: None,
            timeline_tick: None,
            recording: RecordingStatus::default(),
            midi_inputs: Vec::new(),
            midi_outputs: Vec::new(),
            midi_input_active: false,
            midi_messages: 0,
            last_midi_note: None,
            input_peak: 0.0,
            output_peak: 0.0,
            invalid_samples: 0,
            feedback_suspected: false,
            previewing: false,
            instrument_previewing: false,
            mute_reasons: 0,
            device_silenced: false,
            internal_effect_meters: Vec::new(),
            diagnostics: Default::default(),
            message: "Native audio sidecar is starting with the startup guard active.".into(),
        }));
        let process = Arc::new(SidecarProcess::new(false));
        let startup_transition_gate = Arc::clone(&process.startup_transition_gate);
        let supervisor = Self {
            status: Arc::clone(&status),
            command_bus: Arc::new(CommandBus::new()),
            process,
            recovery: Arc::new(RecoveryState::new(preferences)),
            startup_state: Arc::new(std::sync::atomic::AtomicU8::new(
                StartupState::Pending as u8,
            )),
            startup_transition_gate,
            probe_coordinator: Arc::new(super::probe::ProbeCoordinator::default()),
            binaries: Arc::new(binaries.clone()),
            data_root: Some(data_root.to_path_buf()),
            events,
            #[cfg(any(test, feature = "test-support"))]
            simulated_commands: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            audio_environment_revision: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            projection_duration_ms: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            protocol_errors: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            recording_completion: Arc::new((Mutex::new(None), std::sync::Condvar::new())),
            recording_finalization_pending: Arc::new(Mutex::new(None)),
            crash_breadcrumb_path: crash_breadcrumb_path.map(Arc::new),
            quarantine: Arc::new(Mutex::new(super::crash::RuntimeQuarantine::default())),
            restart_breaker: Arc::new(Mutex::new(super::crash::SidecarRestartBreaker::default())),
        };
        let generation = supervisor.next_sidecar_generation();
        if let Err(error) = supervisor.start_sidecar(generation) {
            supervisor.abort_sidecar_start(generation);
            set_faulted(
                &supervisor.status,
                format!(
                    "Native audio sidecar could not start; the session and saved data remain available: {error}"
                ),
            );
        }

        supervisor
    }

    /// Starts one sidecar generation and its readers while the command gate
    /// keeps command writes from observing a half-started process.
    fn start_sidecar(&self, generation: u64) -> NativeAudioResult<()> {
        let _command =
            self.process
                .command_gate
                .lock()
                .map_err(|_| NativeAudioError::LockPoisoned {
                    resource: "Audio command gate",
                })?;
        let SpawnedSidecar {
            child,
            stdout,
            stderr,
        } = self.spawn_sidecar()?;
        let mut slot = self
            .process
            .child
            .lock()
            .map_err(|_| NativeAudioError::LockPoisoned {
                resource: "Audio child",
            })?;
        *slot = Some(child);
        drop(slot);
        self.start_sidecar_readers(generation, stdout, stderr)
    }

    fn abort_sidecar_start(&self, generation: u64) {
        self.process.mark_planned_termination(generation);
        if let Ok(mut slot) = self.process.child.lock()
            && let Some(child) = slot.take()
        {
            let _ = child.kill();
        }
        self.process.mark_terminated(generation);
    }

    fn next_sidecar_generation(&self) -> u64 {
        self.advance_audio_environment();
        self.process.next_generation()
    }

    pub(crate) fn sidecar_generation(&self) -> u64 {
        self.process.current_generation()
    }

    pub(crate) fn sidecar_is_ready(&self) -> bool {
        let generation = self.sidecar_generation();
        generation != 0 && self.process.is_ready(generation)
    }

    /// Emits the latest audio status through the Host event sink.
    pub(crate) fn emit_status(&self) {
        if let Ok(mut status) = self.status.lock() {
            self.overlay_diagnostics(&mut status);
            self.events
                .emit(HostEvent::AudioStatus(Box::new(status.clone())));
        }
    }

    pub(crate) fn wait_until_ready(
        &self,
        generation: u64,
        timeout: Duration,
    ) -> NativeAudioResult<()> {
        if self.process.is_shutting_down() {
            return Err(NativeAudioError::ShuttingDown);
        }
        if self.process.wait_for_ready(generation, timeout) {
            return Ok(());
        }
        let actual = self.sidecar_generation();
        if actual != generation {
            return Err(NativeAudioError::GenerationChanged {
                expected: generation,
                actual,
            });
        }
        if let Some(error) = self.process.startup_failure(generation) {
            return Err(error);
        }
        if self.process.is_terminated(generation) {
            return Err(NativeAudioError::transport_lost(
                "Native audio sidecar terminated before it became ready.",
            ));
        }
        if self.process.is_shutting_down() {
            return Err(NativeAudioError::ShuttingDown);
        }
        Err(NativeAudioError::Timeout {
            message: format!(
                "Native audio sidecar did not become ready within {} seconds.",
                timeout.as_secs().max(1)
            ),
        })
    }

    pub(crate) fn wait_for_next_generation(
        &self,
        generation: u64,
        timeout: Duration,
    ) -> NativeAudioResult<u64> {
        if self.process.is_shutting_down() {
            return Err(NativeAudioError::ShuttingDown);
        }
        if let Some(next_generation) = self.process.wait_for_next_generation(generation, timeout) {
            return Ok(next_generation);
        }
        if self.process.is_shutting_down() {
            return Err(NativeAudioError::ShuttingDown);
        }
        Err(NativeAudioError::Timeout {
            message: format!(
                "Native audio sidecar did not start a replacement generation within {} seconds.",
                timeout.as_secs().max(1)
            ),
        })
    }

    pub(crate) fn sidecar_terminated(&self, generation: u64) -> bool {
        self.process.is_terminated(generation)
    }

    fn spawn_sidecar(&self) -> NativeAudioResult<SpawnedSidecar> {
        let parent_pid = std::process::id().to_string();
        let preferences = self
            .recovery
            .restart_preferences
            .lock()
            .map_err(|_| NativeAudioError::LockPoisoned {
                resource: "Audio preference",
            })?
            .clone();
        let mut arguments = vec![
            "--serve".to_string(),
            "--parent-pid".to_string(),
            parent_pid,
            "--audio-driver".to_string(),
            preferences.driver,
        ];
        if let Some(input_device) = preferences.input_device {
            arguments.extend(["--input-device".to_string(), input_device]);
        }
        arguments.extend([
            "--input-channel".to_string(),
            preferences.input_channel.to_string(),
        ]);
        if let Some(output_device) = preferences.output_device {
            arguments.extend(["--output-device".to_string(), output_device]);
        }
        if let Some(sample_rate) = preferences.sample_rate {
            arguments.extend(["--sample-rate".to_string(), sample_rate.to_string()]);
        }
        if let Some(buffer_size) = preferences.buffer_size {
            arguments.extend(["--buffer-size".to_string(), buffer_size.to_string()]);
        }
        self.clear_crash_breadcrumb();
        if let Some(path) = self.crash_breadcrumb_path.as_deref() {
            arguments.extend([
                "--crash-breadcrumb".to_string(),
                path.to_string_lossy().into_owned(),
            ]);
        }
        let data_root = self.data_root.as_deref().ok_or_else(|| {
            NativeAudioError::process("Native audio sidecar has no runtime state directory.")
        })?;
        let state_dir = riffra_host::runtime_state::incoming_dir(data_root, std::process::id());
        arguments.extend([
            "--state-dir".to_string(),
            state_dir.to_string_lossy().into_owned(),
        ]);
        let mut command = std::process::Command::new(&self.binaries.engine);
        command
            .args(arguments)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = riffra_host::spawn_managed_sidecar(command)
            .map_err(|error| NativeAudioError::process(error.to_string()))?;
        let stdin = child.stdin.take().ok_or_else(|| {
            let _ = child.kill();
            let _ = child.wait();
            NativeAudioError::process("Native audio process stdin is unavailable")
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            let _ = child.kill();
            let _ = child.wait();
            NativeAudioError::process("Native audio process stdout is unavailable")
        })?;
        let stderr = child.stderr.take().ok_or_else(|| {
            let _ = child.kill();
            let _ = child.wait();
            NativeAudioError::process("Native audio process stderr is unavailable")
        })?;
        Ok(SpawnedSidecar {
            child: ChildProcess { child, stdin },
            stdout,
            stderr,
        })
    }

    fn start_sidecar_readers(
        &self,
        generation: u64,
        stdout: ChildStdout,
        stderr: ChildStderr,
    ) -> NativeAudioResult<()> {
        let event_process = Arc::clone(&self.process);
        let event_supervisor = self.clone();
        if let Err(error) = thread::Builder::new()
            .name("riffra-engine-stdout".into())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                let mut buffer = Vec::new();
                loop {
                    buffer.clear();
                    match reader.read_until(b'\n', &mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                    if event_process.current_generation() != generation {
                        break;
                    }
                    event_supervisor.handle_sidecar_line(generation, buffer.trim_ascii_end());
                }
                if event_process.current_generation() == generation {
                    event_supervisor.handle_sidecar_exit(
                        generation,
                        NativeAudioError::transport_lost(
                            "Native audio transport lost: process stopped; saved data remains safe.",
                        ),
                    );
                }
                event_process.mark_terminated(generation);
            })
        {
            return Err(NativeAudioError::process(format!(
                "audio stdout reader could not start: {error}"
            )));
        }

        let diagnostic_process = Arc::clone(&self.process);
        if let Err(error) = thread::Builder::new()
            .name("riffra-engine-stderr".into())
            .spawn(move || {
                let mut reader = BufReader::new(stderr);
                let mut buffer = Vec::new();
                loop {
                    buffer.clear();
                    match reader.read_until(b'\n', &mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                    if diagnostic_process.current_generation() != generation {
                        break;
                    }
                    tracing::warn!(
                        line = %String::from_utf8_lossy(&buffer).trim_end(),
                        "native audio diagnostic"
                    );
                }
            })
        {
            return Err(NativeAudioError::process(format!(
                "audio stderr reader could not start: {error}"
            )));
        }
        Ok(())
    }
    fn handle_sidecar_exit(&self, generation: u64, error: NativeAudioError) {
        self.process.mark_terminated(generation);
        let planned = self.process.take_planned_termination(generation);
        let shutting_down = self.process.is_shutting_down();
        let unexpected = !planned && !shutting_down;
        let offender = if unexpected {
            self.crash_offender()
        } else {
            None
        };
        let quarantined = offender.clone().is_some_and(|plugin| {
            let newly = self.quarantine_plugin(plugin.clone());
            if newly {
                tracing::warn!(
                    plugin_path = %plugin.plugin_path,
                    plugin_name = plugin.plugin_name.as_deref().unwrap_or_default(),
                    stage = plugin.stage.as_deref().unwrap_or_default(),
                    "a plugin crashed the audio engine and was quarantined for this Runtime session"
                );
            }
            newly
        });
        let burst = unexpected
            && self
                .restart_breaker
                .lock()
                .map(|mut breaker| breaker.record_unexpected_exit(Instant::now()))
                .unwrap_or(false);
        let message = if burst {
            sidecar_restart_paused_message(offender.as_ref(), quarantined)
        } else {
            error.to_string()
        };
        set_faulted(&self.status, message);
        self.fail_recording_completion(error.clone());
        fail_pending_requests(&self.command_bus.pending, error);
        self.emit_status();

        if planned || shutting_down || burst {
            return;
        }

        let supervisor = self.clone();
        thread::Builder::new()
            .name("riffra-engine-recovery".into())
            .spawn(move || {
                if let Err(error) = supervisor
                    .restart_sidecar_for_runtime(generation, Duration::from_secs(20))
                {
                    set_faulted(
                        &supervisor.status,
                        format!(
                            "Native audio sidecar could not auto-restart: {error}. Saved data remains safe."
                        ),
                    );
                    supervisor.emit_status();
                }
            })
            .ok();
    }

    pub(super) fn restart_sidecar(
        &self,
        starting_message: &str,
        expected_generation: u64,
    ) -> NativeAudioResult<()> {
        self.restart_sidecar_with_timeout(
            starting_message,
            Duration::from_secs(15),
            Some(expected_generation),
            false,
        )
    }

    fn restart_sidecar_with_timeout(
        &self,
        starting_message: &str,
        timeout: Duration,
        expected_generation: Option<u64>,
        notify_runtime_restart: bool,
    ) -> NativeAudioResult<()> {
        let _restart_gate =
            self.recovery
                .restart_gate
                .lock()
                .map_err(|_| NativeAudioError::LockPoisoned {
                    resource: "Audio restart gate",
                })?;
        if self.process.is_shutting_down() {
            return Err(NativeAudioError::ShuttingDown);
        }

        let _native_command =
            self.process
                .command_gate
                .lock()
                .map_err(|_| NativeAudioError::LockPoisoned {
                    resource: "Audio command gate",
                })?;
        let current_generation = self.sidecar_generation();
        if let Some(expected_generation) = expected_generation
            && current_generation != expected_generation
        {
            return match self.completed_restart_outcome(expected_generation) {
                Some(result) => result,
                None => Err(NativeAudioError::GenerationChanged {
                    expected: expected_generation,
                    actual: current_generation,
                }),
            };
        }

        let deadline = Instant::now() + timeout;
        let previous_generation = current_generation;
        let generation = self.next_sidecar_generation();
        let result = (|| {
            fail_pending_requests(
                &self.command_bus.pending,
                NativeAudioError::transport_lost(
                    "Native audio sidecar is restarting; the command will be retried.",
                ),
            );
            let mut had_child = false;
            let mut kill_error = None;
            let mut slot =
                self.process
                    .child
                    .lock()
                    .map_err(|_| NativeAudioError::LockPoisoned {
                        resource: "Audio child",
                    })?;
            if let Some(child) = slot.take() {
                had_child = true;
                self.process.mark_planned_termination(previous_generation);
                kill_error = child.kill().err().map(|error| error.to_string());
            }
            drop(slot);
            if had_child {
                let termination_timeout = remaining_timeout(deadline, Duration::from_millis(1500))
                    .unwrap_or(Duration::from_millis(1));
                if !self
                    .process
                    .wait_for_termination(previous_generation, termination_timeout)
                {
                    let detail = kill_error
                        .map(|error| format!(" Kill error: {error}."))
                        .unwrap_or_default();
                    let message = format!(
                        "Native audio sidecar termination was not confirmed; a replacement was not started.{detail}"
                    );
                    set_faulted(&self.status, message.clone());
                    return Err(NativeAudioError::process(message));
                }
            }
            if self.process.is_shutting_down() {
                return Err(NativeAudioError::ShuttingDown);
            }
            set_starting(&self.status, starting_message);
            let SpawnedSidecar { child, stdout, stderr } =
                self.spawn_sidecar().map_err(|spawn_error| {
                    self.process.mark_terminated(generation);
                    set_faulted(
                        &self.status,
                        format!(
                            "Native audio sidecar could not restart: {spawn_error}. Saved data remains safe."
                        ),
                    );
                    NativeAudioError::process(format!(
                        "Native audio sidecar could not restart: {spawn_error}"
                    ))
                })?;
            let mut slot =
                self.process
                    .child
                    .lock()
                    .map_err(|_| NativeAudioError::LockPoisoned {
                        resource: "Audio child",
                    })?;
            if self.process.is_shutting_down() {
                self.process.mark_planned_termination(generation);
                let _ = child.kill();
                return Err(NativeAudioError::ShuttingDown);
            }
            *slot = Some(child);
            drop(slot);
            if let Err(error) = self.start_sidecar_readers(generation, stdout, stderr) {
                self.abort_sidecar_start(generation);
                return Err(error);
            }
            drop(_native_command);
            if let Err(error) = self.restore_runtime_controls(deadline) {
                set_faulted(
                    &self.status,
                    format!(
                        "Native audio sidecar restarted but runtime controls could not be restored: {error}"
                    ),
                );
                return Err(error);
            }
            Ok(())
        })();
        self.record_restart_outcome(previous_generation, &result);
        drop(_restart_gate);
        if notify_runtime_restart && result.is_ok() && self.startup_completed() {
            if let Some(handler) = self.runtime_restart_handler() {
                handler(self, self.sidecar_generation());
            }
            self.events
                .emit(HostEvent::RuntimeRestarted(RuntimeRestarted {
                    generation: self.sidecar_generation(),
                }));
        }
        result
    }

    /// Terminates the sidecar at an explicit application lifecycle boundary.
    ///
    /// `AudioSupervisor` is cloned by the event monitor, recovery worker, and
    /// Runtime ports. Shutdown therefore must not be tied to `Drop`: releasing
    /// any one of those clones must not stop a sidecar still owned by the app.
    pub(crate) fn force_shutdown(&self) {
        self.cancel_waits_for_shutdown();
        let _native_command = self.process.command_gate.lock().ok();
        if let Ok(mut slot) = self.process.child.lock()
            && let Some(child) = slot.take()
        {
            self.process
                .mark_planned_termination(self.sidecar_generation());
            let _ = child.kill();
        }
        self.clear_crash_breadcrumb();
    }

    pub(crate) fn cancel_waits_for_shutdown(&self) {
        self.process.begin_shutdown();
        self.fail_recording_completion(NativeAudioError::ShuttingDown);
        fail_pending_requests(&self.command_bus.pending, NativeAudioError::ShuttingDown);
    }

    pub(crate) fn restart_sidecar_for_runtime(
        &self,
        expected_generation: u64,
        timeout: Duration,
    ) -> NativeAudioResult<()> {
        self.restart_sidecar_with_timeout(
            "The isolated audio runtime exceeded its lifecycle deadline and is restarting.",
            timeout,
            Some(expected_generation),
            true,
        )
    }

    /// Resets the crash breaker, ensures the sidecar is running, and restores
    /// the current graph through the installed Runtime restart handler.
    ///
    /// # Errors
    ///
    /// Returns the restart failure when a terminated sidecar cannot be
    /// replaced. A sidecar that has not finished starting is left to the
    /// startup transaction.
    pub(crate) fn ensure_running_and_reproject(
        &self,
        starting_message: &str,
    ) -> NativeAudioResult<()> {
        self.reset_sidecar_restart_breaker();
        if self.process.is_shutting_down() {
            return Ok(());
        }
        let generation = self.sidecar_generation();
        if self.process.is_terminated(generation) {
            return self.restart_sidecar_with_timeout(
                starting_message,
                Duration::from_secs(20),
                Some(generation),
                true,
            );
        }
        if self.process.is_ready(generation)
            && self.startup_completed()
            && let Some(handler) = self.runtime_restart_handler()
        {
            handler(self, generation);
        }
        Ok(())
    }
}

/// Explains why automatic restarts stopped after repeated sidecar crashes.
fn sidecar_restart_paused_message(
    offender: Option<&super::crash::QuarantinedPlugin>,
    quarantined: bool,
) -> String {
    let cause = match (offender, quarantined) {
        (Some(plugin), true) => format!(
            "{} crashed the audio engine and is bypassed for this session. ",
            plugin.label()
        ),
        _ => String::new(),
    };
    format!(
        "Native audio engine stopped {} times within {} seconds; automatic restart is paused. {cause}Run audio.recover or switch Projects to restart it. Saved data remains safe.",
        super::crash::SIDECAR_CRASH_LIMIT,
        super::crash::SIDECAR_CRASH_WINDOW.as_secs()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NoopHostEventSink;
    use std::path::PathBuf;

    #[test]
    fn failed_initial_spawn_is_marked_terminated_and_retry_attempts_a_new_generation() {
        let missing = PathBuf::from("missing-riffra-engine-binary-for-retry-test");
        let binaries = RuntimeBinaries::new(missing, PathBuf::new());
        let supervisor = AudioSupervisor::start(
            &binaries,
            AudioPreferences::default(),
            Arc::new(NoopHostEventSink),
            None,
            std::path::Path::new("data-root"),
        );
        let failed_generation = supervisor.sidecar_generation();

        assert!(supervisor.process.is_terminated(failed_generation));
        let result = supervisor.ensure_running_and_reproject("retrying audio");
        assert!(result.is_err());
        let retried_generation = supervisor.sidecar_generation();
        assert!(retried_generation > failed_generation);
        assert!(supervisor.process.is_terminated(retried_generation));
    }
}
