use super::control::{audio_error, command_error};
use super::*;
use riffra_engine::NativeAudioError;
use riffra_engine::RuntimeStartupFinished;
use riffra_engine::audio::AudioSupervisor;
use serde_json::Value;
use std::sync::Arc;

impl HostState {
    pub(super) fn set_audio_driver(
        &self,
        config: AudioDriverConfig,
    ) -> Result<AudioStatus, ProtocolError> {
        let requested = AudioPreferences {
            driver: config.driver,
            input_device: config.input_device,
            input_channel: config.input_channel,
            output_device: config.output_device,
            sample_rate: config.sample_rate,
            buffer_size: config.buffer_size,
        }
        .validate_and_normalize()
        .map_err(|error| ProtocolError::new(ErrorCode::InvalidRequest, error))?;
        let previous = self
            .audio_preferences
            .lock()
            .map_err(|_| command_error("audio preferences lock was poisoned"))?
            .clone();

        let effective = self.run_audio_transition(|host| {
            let outcome = match host
                .audio
                .lifecycle()
                .set_audio_driver(&requested.as_driver_config())
            {
                Ok(outcome) => outcome,
                Err(error) if native_restored_previous_device(&error) => {
                    host.reproject_after_audio_device_change()
                        .map_err(graph_failed)?;
                    return Err(native_audio_error(error));
                }
                Err(error) => return Err(native_audio_error(error)),
            };

            let status = match outcome {
                AudioDeviceReopenOutcome::ReopenedInPlace(status) => *status,
                AudioDeviceReopenOutcome::RestoredPrevious { error, .. } => {
                    host.reproject_after_audio_device_change()
                        .map_err(graph_failed)?;
                    return Err(native_audio_error(error));
                }
            };
            if !active_device_matches_preferences(&status, &requested) {
                host.reproject_after_audio_device_change()
                    .map_err(graph_failed)?;
                return Err(native_audio_error(NativeAudioError::structured(
                    "deviceRejected",
                    format!(
                        "requested audio device was not activated: {}",
                        status.message
                    ),
                    "audioDevice.activate",
                    active_device_matches_preferences(&status, &previous)
                        .then(|| serde_json::json!({ "restoredPreviousDevice": true })),
                )));
            }

            let effective = AudioPreferences::from_effective_status(&status)
                .map_err(|error| command_error(error.to_string()))?;
            host.reproject_after_audio_device_change()
                .map_err(graph_failed)?;
            host.audio
                .lifecycle()
                .set_restart_preferences(effective.clone())
                .map_err(|error| command_error(error.to_string()))?;
            Ok(effective)
        })?;

        let mut status = self.audio.query().refresh_status().map_err(command_error)?;
        status.diagnostics.audio_environment_revision =
            self.audio.query().audio_environment_revision();
        AudioPreferencesStore::new(&self.data_root)
            .save(&effective)
            .map_err(|error| {
                command_error(format!("audio preferences could not be saved: {error}"))
            })?;
        *self
            .audio_preferences
            .lock()
            .map_err(|_| command_error("audio preferences lock was poisoned"))? = effective;

        let access_message = match riffra_engine::access_mode_for_driver(
            status.driver.as_deref().unwrap_or(&requested.driver),
        ) {
            riffra_api::output::AudioAccessMode::Shared => None,
            riffra_api::output::AudioAccessMode::Exclusive => Some(
                "Exclusive audio is active; other applications using this device will be paused.",
            ),
            riffra_api::output::AudioAccessMode::DriverManaged => Some(
                "Audio sharing is controlled by this driver; other applications may be paused.",
            ),
        };
        if let Some(access_message) = access_message {
            status.message = if status.message.is_empty() {
                access_message.into()
            } else {
                format!("{access_message} {}", status.message)
            };
        }
        Ok(status)
    }

    pub(super) fn run_audio_transition<T>(
        &self,
        operation: impl FnOnce(&Self) -> Result<T, ProtocolError>,
    ) -> Result<T, ProtocolError> {
        self.begin_audio_transition().map_err(command_error)?;
        let operation_result = operation(self);
        if operation_result.as_ref().is_err_and(is_graph_failed) {
            return operation_result;
        }
        let finish_result = self.end_audio_transition();
        match (operation_result, finish_result) {
            (Ok(value), Ok(())) => Ok(value),
            (Err(error), Ok(())) => Err(error),
            (Ok(_), Err(error)) => Err(command_error(error)),
            (Err(operation_error), Err(finish_error)) => Err(command_error(format!(
                "{}; {finish_error}",
                operation_error.message
            ))),
        }
    }

    pub(super) fn begin_audio_transition(&self) -> Result<(), String> {
        self.audio
            .lifecycle()
            .set_engine_transition_mute(true)
            .map_err(|error| format!("audio transition could not be muted: {error}"))?;
        if let Err(error) = self.runtime.stop_and_discard_play_intent() {
            let finish_error = self.end_audio_transition().err();
            return Err(match finish_error {
                Some(finish_error) => format!(
                    "transport could not be stopped for the new audio environment: {error}; {finish_error}"
                ),
                None => {
                    format!("transport could not be stopped for the new audio environment: {error}")
                }
            });
        }
        Ok(())
    }

    pub(super) fn end_audio_transition(&self) -> Result<(), String> {
        self.audio
            .lifecycle()
            .set_engine_transition_mute(false)
            .map(|_| ())
            .map_err(|error| format!("audio transition could not be completed: {error}"))
    }

    pub(super) fn reproject_after_audio_device_change(&self) -> Result<(), String> {
        self.end_audition();
        self.audio.lifecycle().advance_audio_environment();
        self.runtime.advance_audio_environment();
        let project = self.project_for_audio_environment();
        // The rig plays its own input through its own chain; a Project that
        // cannot follow the new device must not silence it.
        if let Err(error) = self.reopen_active_rig() {
            tracing::warn!(%error, "playing rig could not be restored for the new audio environment");
        }
        project
    }

    /// Re-exchanges the canonical Project with the sidecar after its audio
    /// environment changed.
    fn project_for_audio_environment(&self) -> Result<(), String> {
        let snapshot = self.canonical().map_err(|error| error.to_string())?;
        let project_id = snapshot.project_id.clone();
        self.runtime
            .apply_and_wait(
                Arc::new(self.project_live_session(
                    &project_id,
                    &snapshot.session,
                    &snapshot.work,
                )?),
                riffra_core::ProjectionKey {
                    sequence: snapshot.sequence,
                    session_revision: snapshot.session.arrangement.revision,
                },
            )
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    pub(super) fn audio_diagnostics(
        &self,
        include_debug: bool,
    ) -> Result<riffra_api::output::AudioDiagnosticsReport, ProtocolError> {
        let status = self.audio.query().status().map_err(audio_error)?;
        let mut report = audio_diagnostics_report(&status);
        let projection = self.runtime.status();
        report.preparation = projection.load_progress.clone();
        if include_debug {
            let debug = riffra_api::output::AudioDiagnosticsDebug {
                projection: riffra_api::output::AudioDiagnosticsProjection {
                    state: projection.state,
                    target_sequence: projection.target_projection_sequence,
                    active_sequence: projection.active_projection_sequence,
                    session_revision: projection.active_session_revision,
                    audio_environment_revision: projection.audio_environment_revision,
                    generation: projection.runtime_generation,
                    last_error: projection.last_error,
                    last_projection_duration_ms: status.diagnostics.projection_duration_ms,
                },
                timeline: riffra_api::output::AudioDiagnosticsTimeline {
                    track_count: status.diagnostics.track_count,
                    instrument_runtime_count: status.diagnostics.instrument_runtime_count,
                    plugin_count: status.diagnostics.plugin_count,
                    maximum_latency_samples: status.diagnostics.maximum_latency_samples,
                    graph_revision: status.diagnostics.graph_revision,
                    graph_publish_count: status.diagnostics.graph_publish_count,
                    live_midi_drops: status.diagnostics.live_midi_drops,
                },
            };
            report.debug = Some(debug);
        }
        Ok(report)
    }

    pub(super) fn recover_audio_device(&self) -> Result<AudioStatus, HostError> {
        if self.safe_mode {
            return Err(HostError::State(
                "Safe Mode keeps external audio devices isolated".into(),
            ));
        }
        self.run_audio_transition(|host| {
            let outcome = match host.audio.lifecycle().recover_audio_device() {
                Ok(outcome) => outcome,
                Err(error) if native_restored_previous_device(&error) => {
                    host.reproject_after_audio_device_change()
                        .map_err(graph_failed)?;
                    return Err(native_audio_error(error));
                }
                Err(error) => return Err(native_audio_error(error)),
            };
            match outcome {
                AudioDeviceReopenOutcome::ReopenedInPlace(_) => host
                    .reproject_after_audio_device_change()
                    .map_err(graph_failed),
                AudioDeviceReopenOutcome::RestoredPrevious { error, .. } => {
                    host.reproject_after_audio_device_change()
                        .map_err(graph_failed)?;
                    Err(native_audio_error(error))
                }
            }
        })
        .map_err(|error| HostError::State(error.message))?;
        self.audio
            .query()
            .refresh_status()
            .map_err(|error| HostError::State(error.to_string()))
    }

    pub(super) fn retry_runtime_startup(&self) -> Result<AudioStatus, HostError> {
        if self.safe_mode {
            return Err(HostError::State(
                "Safe Mode keeps external audio devices isolated".into(),
            ));
        }
        let _startup = self
            .startup_gate
            .lock()
            .map_err(|_| HostError::State("Host startup gate was poisoned".into()))?;
        self.audio
            .lifecycle()
            .ensure_running_and_reproject(
                "The audio engine is restarting after an explicit recovery request.",
            )
            .map_err(|error| HostError::State(error.to_string()))?;
        if self.audio.lifecycle().startup_completed() {
            return self
                .audio
                .query()
                .refresh_status()
                .map_err(|error| HostError::State(error.to_string()));
        }
        self.audio.lifecycle().mark_startup_pending();
        let initialized = startup::initialize_runtime(
            &self.audio,
            &self.runtime,
            &self.library_db,
            self.built_in_instruments.as_ref(),
            || self.capture_startup_target(),
            &self.lifecycle.shutting_down,
        );
        let succeeded = initialized
            .as_ref()
            .is_ok_and(|initialization| initialization.runtime_error.is_none());
        self.events
            .emit(HostEvent::RuntimeStartupFinished(RuntimeStartupFinished {
                succeeded,
            }));
        match initialized {
            Ok(initialization) => initialization
                .runtime_error
                .map_or(Ok(initialization.status), |error| {
                    Err(HostError::State(error))
                }),
            Err(error) => Err(HostError::State(error)),
        }
    }
}

fn audio_diagnostics_report(status: &AudioStatus) -> riffra_api::output::AudioDiagnosticsReport {
    riffra_api::output::AudioDiagnosticsReport {
        preparation: None,
        automation_warnings: status.diagnostics.automation_warnings.clone(),
        device: riffra_api::output::AudioDiagnosticsDevice {
            state: status.state,
            driver: status.driver.clone(),
            input_device: status.input_device.clone(),
            output_device: status.output_device.clone(),
            sample_rate: status.sample_rate,
            buffer_size: status.buffer_size,
            round_trip_ms: status.round_trip_ms,
            active_input_channels: status.active_input_channels.clone(),
            active_output_channels: status.active_output_channels.clone(),
        },
        mute: riffra_api::output::AudioDiagnosticsMute {
            state: status.state,
            raw_reasons: status.mute_reasons,
            user_emergency: status.mute_reasons & 1 != 0,
            engine_transition: status.mute_reasons & 2 != 0,
            device_fault: status.mute_reasons & 4 != 0,
            feedback_protection: status.mute_reasons & 8 != 0,
        },
        realtime: status.diagnostics.realtime.clone(),
        track_loads: status.diagnostics.track_loads.clone(),
        output: riffra_api::output::AudioDiagnosticsOutput {
            pre_limiter_peak: status.diagnostics.pre_limiter_peak,
            limiter_gain_reduction_db: status.diagnostics.limiter_gain_reduction_db,
            hard_clip_samples: status.diagnostics.hard_clip_samples,
            output_peak: status.output_peak,
            invalid_samples: status.invalid_samples,
        },
        instrument_faults: status.diagnostics.instrument_faults.clone(),
        debug: None,
    }
}

pub(super) fn graph_failed(error: String) -> ProtocolError {
    ProtocolError::new(ErrorCode::CommandFailed, error.clone()).with_details(serde_json::json!({
        "domain": "audioRuntime",
        "kind": "graphFailed",
        "message": error,
    }))
}

fn is_graph_failed(error: &ProtocolError) -> bool {
    error
        .details
        .as_ref()
        .and_then(|details| details.get("kind"))
        .and_then(Value::as_str)
        == Some("graphFailed")
}

fn native_restored_previous_device(error: &NativeAudioError) -> bool {
    let descriptor = error.descriptor();
    descriptor
        .details
        .as_ref()
        .and_then(|details| details.get("restoredPreviousDevice"))
        .and_then(serde_json::Value::as_bool)
        == Some(true)
}

fn native_audio_error(error: NativeAudioError) -> ProtocolError {
    let descriptor = error.descriptor();
    let restored_previous_device = native_restored_previous_device(&error);
    let code = match descriptor.kind.as_str() {
        "deviceLost" | "transportLost" | "process" | "safeMode" | "deviceRejected"
            if !restored_previous_device =>
        {
            ErrorCode::RuntimeUnavailable
        }
        _ => ErrorCode::CommandFailed,
    };
    crate::protocol::native_error_protocol(code, descriptor)
}

impl crate::dispatcher::LiveDeviceInspector for AudioSupervisor {
    fn inspect_device(
        &self,
        owner: &riffra_core::EffectOwner,
        device_id: &riffra_core::DeviceId,
    ) -> Result<riffra_api::output::DeviceInspection, String> {
        self.query()
            .inspect_device(owner, device_id)
            .map_err(|error| error.to_string())
    }

    fn device_parameter_value_for_text(
        &self,
        owner: &riffra_core::EffectOwner,
        device_id: &riffra_core::DeviceId,
        parameter_id: &str,
        display: &str,
    ) -> Result<f64, String> {
        self.query()
            .device_parameter_value_for_text(owner, device_id, parameter_id, display, false)
            .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graph_failed_errors_are_distinguished_from_other_transition_errors() {
        let error = graph_failed("projection failed".into());

        assert!(is_graph_failed(&error));
        assert!(!is_graph_failed(&ProtocolError::new(
            ErrorCode::CommandFailed,
            "device failed",
        )));
    }
}
