use super::error::{NativeAudioError, NativeAudioResult};
use super::output::OutputBlockQueue;
use super::recovery::{AudioDeviceReopenOutcome, OutputTapRequest};
use super::wire::{
    EphemeralCommand, LifecycleCommand, ProjectionCommand, QueryCommand, SidecarCommand,
    SidecarResponse, TakeComparisonVariant,
};
use super::{AUDIO_DEVICE_COMMAND_TIMEOUT, AudioSupervisor, COMMAND_ACK_TIMEOUT};
use crate::execution::{RigProjection, TimelineSnapshot};
use crate::model::CapturedPluginState;
use riffra_api::output::InstrumentPreviewDefinition;
use riffra_api::output::RuntimeLoadStep;
use riffra_api::output::{
    AudioStatus, DeviceCapabilities, DeviceInspection, DeviceParameterInfo,
    DeviceSidechainCapability, PluginPresetInfo,
};
use riffra_api::params::AudioDriverConfig;
use riffra_core::{AudioTakeVariant, DeviceId, TrackId};
use serde_json::Value;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

const TRACK_DEVICE_COMMAND_TIMEOUT: Duration = Duration::from_secs(10);
/// The sidecar's budget for loading a VST3, which is the slowest step of an audition.
const PLUGIN_AUDITION_TIMEOUT: Duration = Duration::from_secs(45);
/// The sidecar loads every rig effect before it answers.
const RIG_TIMEOUT: Duration = Duration::from_secs(45);

/// Programs exposed by a Track Device plugin.
#[derive(Clone, Debug)]
pub struct PluginPrograms {
    /// Selected program; `None` when the plugin reports none.
    pub current_index: Option<u32>,
    pub presets: Vec<PluginPresetInfo>,
}

fn device_command_requires_restart(error: &NativeAudioError) -> bool {
    error.requires_restart() || matches!(error, NativeAudioError::Timeout { .. })
}

fn restored_previous_device_error(error: NativeAudioError, operation: &str) -> NativeAudioError {
    let descriptor = error.descriptor();
    let kind = if descriptor.kind == "timeout" {
        "deviceTimeout"
    } else {
        "deviceRejected"
    };
    let mut details = match descriptor.details {
        Some(Value::Object(details)) => details,
        _ => serde_json::Map::new(),
    };
    details.insert("restoredPreviousDevice".into(), Value::Bool(true));
    NativeAudioError::structured(
        kind,
        format!(
            "{} The previous audio environment was restored.",
            descriptor.message
        ),
        operation,
        Some(Value::Object(details)),
    )
}

fn validate_midi_bytes(bytes: &[u8]) -> NativeAudioResult<()> {
    if bytes.is_empty() {
        return Err(NativeAudioError::native_rejected(
            "MIDI bytes must contain at least one status byte.",
        ));
    }
    if bytes.len() > 3 {
        return Err(NativeAudioError::native_rejected(
            "MIDI bytes must contain at most three bytes (status, data1, data2).",
        ));
    }
    if bytes[0] & 0x80 == 0 {
        return Err(NativeAudioError::native_rejected(
            "The first MIDI byte must be a status byte.",
        ));
    }
    if bytes.iter().skip(1).any(|byte| *byte & 0x80 != 0) {
        return Err(NativeAudioError::native_rejected(
            "MIDI data bytes must be below 128.",
        ));
    }
    Ok(())
}

fn unexpected(response: &SidecarResponse) -> NativeAudioError {
    NativeAudioError::protocol(format!(
        "unexpected response {:?} was accepted by the command bus",
        response.kind()
    ))
}

impl AudioSupervisor {
    /// Sends a command whose response is the full audio status and returns the
    /// retained status, optionally replacing its message.
    fn request_status(
        &self,
        command: SidecarCommand,
        message: &str,
        timeout: Duration,
    ) -> NativeAudioResult<AudioStatus> {
        self.request(command, timeout)?;
        let mut status = self
            .status
            .lock()
            .map_err(|_| NativeAudioError::LockPoisoned {
                resource: "Audio status",
            })?;
        if !message.is_empty() {
            status.message = message.into();
        }
        Ok(status.clone())
    }

    /// Sends a command that only needs its acknowledgement.
    pub(super) fn request_ack(
        &self,
        command: SidecarCommand,
        timeout: Duration,
    ) -> NativeAudioResult<()> {
        self.request(command, timeout).map(drop)
    }

    /// Sends a transport command. The audio thread applies it at its next block,
    /// and the transport status reports it by its sequence.
    fn request_transport(&self, command: SidecarCommand) -> NativeAudioResult<()> {
        match self.request(command, COMMAND_ACK_TIMEOUT)? {
            SidecarResponse::TransportAccepted { command_sequence } => {
                tracing::debug!(command_sequence, "native transport command accepted");
                Ok(())
            }
            response => Err(unexpected(&response)),
        }
    }

    pub(crate) fn open_output_tap(
        &self,
        silence_device: bool,
        queue: Arc<OutputBlockQueue>,
    ) -> NativeAudioResult<AudioStatus> {
        let generation = {
            let mut controls = self.recovery.runtime_controls.lock().map_err(|_| {
                NativeAudioError::LockPoisoned {
                    resource: "Runtime control",
                }
            })?;
            let generation = controls.next_output_tap_generation + 1;
            controls.next_output_tap_generation = generation;
            controls.output_tap = Some(OutputTapRequest {
                silence_device,
                queue: Arc::clone(&queue),
                generation,
            });
            generation
        };
        match self.request_status(
            SidecarCommand::Ephemeral(EphemeralCommand::OpenOutputTap {
                silence_device,
                listener_generation: generation,
            }),
            "",
            COMMAND_ACK_TIMEOUT,
        ) {
            Ok(status) => Ok(status),
            Err(error) => {
                let mut controls = self.recovery.runtime_controls.lock().map_err(|_| {
                    NativeAudioError::LockPoisoned {
                        resource: "Runtime control",
                    }
                })?;
                if controls
                    .output_tap
                    .as_ref()
                    .is_some_and(|request| Arc::ptr_eq(&request.queue, &queue))
                {
                    controls.output_tap = None;
                }
                Err(error)
            }
        }
    }

    pub(crate) fn close_output_tap(&self) -> NativeAudioResult<AudioStatus> {
        {
            let mut controls = self.recovery.runtime_controls.lock().map_err(|_| {
                NativeAudioError::LockPoisoned {
                    resource: "Runtime control",
                }
            })?;
            controls.output_tap = None;
        }
        self.request_status(
            SidecarCommand::Ephemeral(EphemeralCommand::CloseOutputTap),
            "",
            COMMAND_ACK_TIMEOUT,
        )
    }

    pub(crate) fn refresh_status(&self) -> NativeAudioResult<AudioStatus> {
        self.request_status(
            SidecarCommand::Query(QueryCommand::Status),
            "",
            COMMAND_ACK_TIMEOUT,
        )
    }

    pub(crate) fn prepare_timeline_snapshot(
        &self,
        snapshot: &TimelineSnapshot,
        progress: &dyn Fn(RuntimeLoadStep),
    ) -> NativeAudioResult<()> {
        match self.request_load(
            SidecarCommand::Projection(ProjectionCommand::PrepareTimelineSnapshot {
                snapshot: Box::new(snapshot.clone()),
            }),
            progress,
        )? {
            SidecarResponse::TimelineAck {} => Ok(()),
            response => Err(unexpected(&response)),
        }
    }

    pub(crate) fn commit_timeline_snapshot(&self, timeout: Duration) -> NativeAudioResult<()> {
        self.request_ack(
            SidecarCommand::Projection(ProjectionCommand::CommitTimelineSnapshot),
            timeout.min(COMMAND_ACK_TIMEOUT),
        )
    }

    pub(crate) fn discard_timeline_snapshot(&self, timeout: Duration) -> NativeAudioResult<()> {
        self.request_ack(
            SidecarCommand::Projection(ProjectionCommand::DiscardTimelineSnapshot),
            timeout.min(COMMAND_ACK_TIMEOUT),
        )
    }

    pub(crate) fn wait_for_timeline_idle(&self, timeout: Duration) -> NativeAudioResult<()> {
        self.request_ack(
            SidecarCommand::Projection(ProjectionCommand::WaitForTimelineIdle {
                timeout_ms: timeout.as_millis().min(u128::from(u64::MAX)) as u64,
            }),
            timeout,
        )
    }

    /// Captures the closing state of an open plugin editor before the sidecar
    /// stops. Without an open editor the sidecar answers without waiting for a
    /// running Graph load, whose result shutdown discards.
    pub(crate) fn close_editor_before_shutdown(&self, timeout: Duration) -> NativeAudioResult<()> {
        self.request_during_shutdown(
            SidecarCommand::Ephemeral(EphemeralCommand::ClosePluginEditor {
                timeout_ms: timeout.as_millis().min(u128::from(u64::MAX)) as u64,
            }),
            timeout,
        )
        .map(drop)
    }

    pub(crate) fn close_rig_before_shutdown(&self, timeout: Duration) -> NativeAudioResult<()> {
        self.request_during_shutdown(
            SidecarCommand::Projection(ProjectionCommand::CloseRig),
            timeout,
        )
        .map(drop)
    }

    pub(crate) fn close_editor_before_project_switch(
        &self,
        timeout: Duration,
    ) -> NativeAudioResult<()> {
        self.request_ack(
            SidecarCommand::Ephemeral(EphemeralCommand::ClosePluginEditor {
                timeout_ms: timeout.as_millis().min(u128::from(u64::MAX)) as u64,
            }),
            timeout,
        )
    }

    pub(crate) fn stop_timeline_before_shutdown(&self) -> NativeAudioResult<()> {
        self.request_during_shutdown(
            SidecarCommand::Ephemeral(EphemeralCommand::StopTimeline),
            COMMAND_ACK_TIMEOUT,
        )
        .map(drop)
    }

    pub(crate) fn play_timeline(&self) -> NativeAudioResult<()> {
        self.request_transport(SidecarCommand::Ephemeral(EphemeralCommand::PlayTimeline))
    }

    pub(crate) fn pause_timeline(&self) -> NativeAudioResult<()> {
        self.request_transport(SidecarCommand::Ephemeral(EphemeralCommand::PauseTimeline))
    }

    pub(crate) fn set_transport_starting(&self) -> NativeAudioResult<()> {
        self.request_transport(SidecarCommand::Ephemeral(
            EphemeralCommand::SetTransportStarting,
        ))
    }

    pub(crate) fn stop_timeline(&self) -> NativeAudioResult<()> {
        self.request_transport(SidecarCommand::Ephemeral(EphemeralCommand::StopTimeline))
    }

    pub(crate) fn seek_timeline(&self, tick: u64) -> NativeAudioResult<()> {
        self.request_transport(SidecarCommand::Ephemeral(EphemeralCommand::SeekTimeline {
            tick,
        }))
    }

    pub(crate) fn inspect_device(
        &self,
        owner: &riffra_core::EffectOwner,
        device_id: &DeviceId,
    ) -> NativeAudioResult<DeviceInspection> {
        let command = SidecarCommand::Query(QueryCommand::GetDeviceStatus {
            owner: owner.clone(),
            device_id: device_id.clone(),
        });
        match self.request(command, TRACK_DEVICE_COMMAND_TIMEOUT)? {
            SidecarResponse::DeviceStatus(status) => Ok(DeviceInspection {
                id: device_id.clone(),
                name: status.name,
                source: "vst3".into(),
                bypassed: status.bypassed,
                capabilities: DeviceCapabilities {
                    parameters: status.capabilities.parameters,
                    state: status.capabilities.state,
                    presets: status.capabilities.presets,
                    editor: status.capabilities.editor,
                    sidechain: DeviceSidechainCapability {
                        available: status.capabilities.sidechain.available,
                        mono: status.capabilities.sidechain.mono,
                        stereo: status.capabilities.sidechain.stereo,
                        channels: status.capabilities.sidechain.channels,
                        reason: status.capabilities.sidechain.reason,
                    },
                },
                parameter_count: status.parameter_count as usize,
                state_persisted: true,
            }),
            response => Err(unexpected(&response)),
        }
    }

    pub(crate) fn device_parameter_value_for_text(
        &self,
        owner: &riffra_core::EffectOwner,
        device_id: &DeviceId,
        parameter_id: &str,
        display: &str,
        nearest: bool,
    ) -> NativeAudioResult<f64> {
        let command = SidecarCommand::Query(QueryCommand::GetDeviceParameterValueForText {
            owner: owner.clone(),
            device_id: device_id.clone(),
            parameter_id: parameter_id.into(),
            display: display.into(),
            nearest,
        });
        match self.request(command, TRACK_DEVICE_COMMAND_TIMEOUT)? {
            SidecarResponse::DeviceParameters(status) if status.parameters.len() == 1 => {
                Ok(f64::from(status.parameters[0].value))
            }
            response => Err(unexpected(&response)),
        }
    }

    pub(crate) fn preview_automation_value(
        &self,
        target: &riffra_core::AutomationTarget,
        value: Option<f64>,
        preview_token: u64,
    ) -> NativeAudioResult<()> {
        match self.request(
            SidecarCommand::Ephemeral(EphemeralCommand::PreviewAutomationValue {
                target: target.clone(),
                value,
                preview_token,
            }),
            COMMAND_ACK_TIMEOUT,
        )? {
            SidecarResponse::MixAck {} => Ok(()),
            response => Err(unexpected(&response)),
        }
    }

    pub(crate) fn device_parameter_display_value(
        &self,
        owner: &riffra_core::EffectOwner,
        device_id: &DeviceId,
        parameter_index: u32,
        value: f32,
    ) -> NativeAudioResult<String> {
        match self.request(
            SidecarCommand::Query(QueryCommand::GetDeviceParameterDisplayValue {
                owner: owner.clone(),
                device_id: device_id.clone(),
                parameter_index,
                value,
            }),
            TRACK_DEVICE_COMMAND_TIMEOUT,
        )? {
            SidecarResponse::DeviceParameters(status) if status.parameters.len() == 1 => {
                Ok(status.parameters[0].display_value.clone())
            }
            response => Err(unexpected(&response)),
        }
    }

    pub(crate) fn list_device_parameters(
        &self,
        owner: &riffra_core::EffectOwner,
        device_id: &DeviceId,
    ) -> NativeAudioResult<Vec<DeviceParameterInfo>> {
        let command = SidecarCommand::Query(QueryCommand::GetDeviceParameters {
            owner: owner.clone(),
            device_id: device_id.clone(),
        });
        match self.request(command, TRACK_DEVICE_COMMAND_TIMEOUT)? {
            SidecarResponse::DeviceParameters(status) => Ok(status
                .parameters
                .into_iter()
                .map(|parameter| DeviceParameterInfo {
                    parameter_id: parameter.parameter_id,
                    index: parameter.index,
                    name: Some(parameter.name),
                    value: parameter.value,
                    default_value: parameter.default_value,
                    automatable: parameter.automatable,
                    display_value: parameter.display_value,
                    label: parameter.label,
                    discrete: parameter.discrete,
                    step_count: parameter.step_count,
                    choices: parameter
                        .choices
                        .into_iter()
                        .map(|choice| riffra_api::output::DeviceParameterChoice {
                            value: choice.value,
                            display_value: choice.display_value,
                        })
                        .collect(),
                    native_value: None,
                    unit: None,
                    min: None,
                    max: None,
                })
                .collect()),
            response => Err(unexpected(&response)),
        }
    }

    /// Captures the live plugin state together with the rack's latest edit token.
    pub(crate) fn get_plugin_state(
        &self,
        owner: &riffra_core::EffectOwner,
        device_id: &DeviceId,
    ) -> NativeAudioResult<CapturedPluginState> {
        let command = SidecarCommand::Query(QueryCommand::GetPluginState {
            owner: owner.clone(),
            device_id: device_id.clone(),
        });
        match self.request(command, TRACK_DEVICE_COMMAND_TIMEOUT)? {
            SidecarResponse::PluginState(response) => Ok(CapturedPluginState {
                state: super::protocol::decode_wire_plugin_state(response.state)?,
                edit_token: response.edit_token,
            }),
            response => Err(unexpected(&response)),
        }
    }

    pub(crate) fn list_plugin_programs(
        &self,
        owner: &riffra_core::EffectOwner,
        device_id: &DeviceId,
    ) -> NativeAudioResult<PluginPrograms> {
        let command = SidecarCommand::Query(QueryCommand::GetDevicePrograms {
            owner: owner.clone(),
            device_id: device_id.clone(),
        });
        match self.request(command, TRACK_DEVICE_COMMAND_TIMEOUT)? {
            SidecarResponse::DevicePrograms(programs) => Ok(PluginPrograms {
                current_index: programs.current_index,
                presets: programs
                    .programs
                    .into_iter()
                    .map(|program| PluginPresetInfo {
                        index: program.index,
                        name: program.name,
                    })
                    .collect(),
            }),
            response => Err(unexpected(&response)),
        }
    }

    pub(crate) fn open_plugin_editor(
        &self,
        project_id: &str,
        owner: &riffra_core::EffectOwner,
        device_id: &DeviceId,
        window_anchor: Option<riffra_api::params::EditorWindowAnchor>,
    ) -> NativeAudioResult<()> {
        self.request_ack(
            SidecarCommand::Ephemeral(EphemeralCommand::OpenPluginEditor {
                project_id: project_id.into(),
                owner: owner.clone(),
                device_id: device_id.clone(),
                window_anchor,
            }),
            TRACK_DEVICE_COMMAND_TIMEOUT,
        )
    }

    pub(crate) fn start_arrange_recording(
        &self,
        directory: &Path,
        count_in_beats: u8,
    ) -> NativeAudioResult<AudioStatus> {
        if self.recording_finalization_pending() {
            return Err(NativeAudioError::native_rejected(
                "The previous recording is still being finalized.",
            ));
        }
        self.request_status(
            SidecarCommand::Ephemeral(EphemeralCommand::StartArrangeRecording {
                directory: directory.to_string_lossy().into_owned(),
                count_in_beats,
            }),
            "Arrange recording scheduled on the Native Audio Clock.",
            COMMAND_ACK_TIMEOUT,
        )
    }

    pub(crate) fn stop_arrange_recording(&self) -> NativeAudioResult<AudioStatus> {
        self.request_status(
            SidecarCommand::Ephemeral(EphemeralCommand::StopArrangeRecording),
            "Arrange recording stop accepted on the Native Audio Clock.",
            COMMAND_ACK_TIMEOUT,
        )
    }

    pub(crate) fn preview_master_gain_db(&self, gain_db: f64) -> NativeAudioResult<()> {
        self.request_ack(
            SidecarCommand::Ephemeral(EphemeralCommand::PreviewMasterGainDb {
                gain_db: gain_db.clamp(-90.0, 0.0),
            }),
            COMMAND_ACK_TIMEOUT,
        )
    }

    /// Applies transient native effect parameters to the running instance.
    ///
    /// Canonical state is changed only by `effect.native.set`.
    pub(crate) fn preview_internal_effect_params(
        &self,
        owner: &riffra_core::EffectOwner,
        device_id: &DeviceId,
        parameter_values: Vec<f64>,
    ) -> NativeAudioResult<()> {
        if parameter_values.iter().any(|value| !value.is_finite()) {
            return Err(NativeAudioError::native_rejected(
                "Native effect parameters must be finite.",
            ));
        }
        match self.request(
            SidecarCommand::Ephemeral(EphemeralCommand::SetInternalEffectPreviewParams {
                owner: owner.clone(),
                device_id: device_id.clone(),
                parameter_values,
            }),
            TRACK_DEVICE_COMMAND_TIMEOUT,
        )? {
            SidecarResponse::DeviceAck {} => Ok(()),
            response => Err(unexpected(&response)),
        }
    }

    /// Sends a transient parameter value to the active plugin instance.
    pub(crate) fn preview_device_parameter(
        &self,
        owner: &riffra_core::EffectOwner,
        device_id: &DeviceId,
        parameter_index: u32,
        value: f32,
    ) -> NativeAudioResult<()> {
        if !value.is_finite() {
            return Err(NativeAudioError::native_rejected(
                "Plugin parameter value must be finite.",
            ));
        }
        self.request_ack(
            SidecarCommand::Ephemeral(EphemeralCommand::PreviewDeviceParameter {
                owner: owner.clone(),
                device_id: device_id.clone(),
                parameter_index,
                value: value.clamp(0.0, 1.0),
            }),
            COMMAND_ACK_TIMEOUT,
        )
    }

    /// Applies a transient Track mix change to the active Native graph.
    ///
    /// A sidecar restart must reconstruct the Track from the canonical
    /// projection instead of restoring an in-progress GUI drag.
    pub(crate) fn preview_channel_mix(
        &self,
        owner: &riffra_core::EffectOwner,
        gain_db: Option<f64>,
        pan: Option<f64>,
    ) -> NativeAudioResult<()> {
        if gain_db.is_none() && pan.is_none() {
            return Err(NativeAudioError::native_rejected(
                "At least one Track mix value is required.",
            ));
        }
        if gain_db.is_some_and(|value| !value.is_finite())
            || pan.is_some_and(|value| !value.is_finite())
        {
            return Err(NativeAudioError::native_rejected(
                "Track mix values must be finite.",
            ));
        }
        self.request_ack(
            SidecarCommand::Ephemeral(EphemeralCommand::PreviewChannelMix {
                owner: owner.clone(),
                gain_db: gain_db.map(|value| value.clamp(-90.0, 24.0)),
                pan: pan.map(|value| value.clamp(-1.0, 1.0)),
            }),
            COMMAND_ACK_TIMEOUT,
        )
    }

    pub(crate) fn preview_send_level(&self, send_id: &str, level_db: f64) -> NativeAudioResult<()> {
        if !level_db.is_finite() {
            return Err(NativeAudioError::native_rejected(
                "send level must be finite",
            ));
        }
        self.request_ack(
            SidecarCommand::Ephemeral(EphemeralCommand::PreviewSendLevel {
                send_id: send_id.into(),
                level_db: level_db.clamp(-90.0, 24.0),
            }),
            COMMAND_ACK_TIMEOUT,
        )
    }

    pub(crate) fn preview_sample(
        &self,
        path: &Path,
        start_ms: u64,
        end_ms: Option<u64>,
        looped: bool,
        gain: f32,
    ) -> NativeAudioResult<AudioStatus> {
        self.request_status(
            SidecarCommand::Ephemeral(EphemeralCommand::PreviewSample {
                path: path.to_string_lossy().into_owned(),
                start_ms,
                end_ms,
                gain: gain.clamp(0.0, 2.0),
                looped,
            }),
            "Sample preview queued; output remains muted until unmuted.",
            COMMAND_ACK_TIMEOUT,
        )
    }

    pub(crate) fn preview_instrument(
        &self,
        definition_json: &str,
        definition_base_dir: &Path,
        preview: &InstrumentPreviewDefinition,
    ) -> NativeAudioResult<AudioStatus> {
        self.request_status(
            SidecarCommand::Ephemeral(EphemeralCommand::PreviewInstrument {
                definition_json: definition_json.into(),
                definition_base_dir: definition_base_dir.to_string_lossy().into_owned(),
                preview: preview.clone(),
            }),
            "Instrument preview started through the realtime runtime.",
            COMMAND_ACK_TIMEOUT,
        )
    }

    /// Opens the editor of a VST3 played live outside the Project: an
    /// instrument by live MIDI, an effect on the selected audio input.
    /// Closing the window discards the instance.
    ///
    /// # Errors
    ///
    /// Returns an error when the sidecar cannot load the plug-in or show its editor.
    pub(crate) fn open_plugin_audition(
        &self,
        path: &Path,
        window_anchor: Option<riffra_api::params::EditorWindowAnchor>,
    ) -> NativeAudioResult<AudioStatus> {
        self.request_status(
            SidecarCommand::Ephemeral(EphemeralCommand::OpenPluginAudition {
                path: path.to_string_lossy().into_owned(),
                window_anchor,
            }),
            "",
            PLUGIN_AUDITION_TIMEOUT,
        )
    }

    /// Replaces the playing rig's realtime chain.
    ///
    /// # Errors
    ///
    /// Returns an error when the sidecar cannot prepare the projection.
    pub(crate) fn open_rig(&self, projection: &RigProjection) -> NativeAudioResult<()> {
        self.request_ack(
            SidecarCommand::Projection(ProjectionCommand::OpenRig {
                projection: projection.clone(),
            }),
            RIG_TIMEOUT,
        )
    }

    /// Stops the playing rig and closes its editor.
    ///
    /// # Errors
    ///
    /// Returns an error when the sidecar does not acknowledge the stop.
    pub(crate) fn close_rig(&self) -> NativeAudioResult<()> {
        self.request_ack(
            SidecarCommand::Projection(ProjectionCommand::CloseRig),
            TRACK_DEVICE_COMMAND_TIMEOUT,
        )
    }

    /// Captures the closing state of the playing rig's editor.
    ///
    /// # Errors
    ///
    /// Returns an error when the sidecar cannot capture the closing state.
    pub(crate) fn close_rig_editor(&self, timeout: Duration) -> NativeAudioResult<()> {
        self.request_ack(
            SidecarCommand::Ephemeral(EphemeralCommand::CloseRigEditor {
                timeout_ms: timeout.as_millis().min(u128::from(u64::MAX)) as u64,
            }),
            timeout,
        )
    }

    /// Shows the editor of one effect in the playing rig.
    ///
    /// # Errors
    ///
    /// Returns an error when the sidecar cannot open the editor.
    pub(crate) fn open_rig_editor(
        &self,
        device_id: &DeviceId,
        window_anchor: Option<riffra_api::params::EditorWindowAnchor>,
    ) -> NativeAudioResult<()> {
        self.request_ack(
            SidecarCommand::Ephemeral(EphemeralCommand::OpenRigEditor {
                device_id: device_id.clone(),
                window_anchor,
            }),
            TRACK_DEVICE_COMMAND_TIMEOUT,
        )
    }

    pub(crate) fn stop_preview(&self) -> NativeAudioResult<AudioStatus> {
        self.request_status(
            SidecarCommand::Ephemeral(EphemeralCommand::StopPreview),
            "Sample preview stopped; the source file remains unchanged.",
            COMMAND_ACK_TIMEOUT,
        )
    }

    pub(crate) fn stop_instrument_preview(&self) -> NativeAudioResult<AudioStatus> {
        self.request_status(
            SidecarCommand::Ephemeral(EphemeralCommand::StopInstrumentPreview),
            "Instrument preview stopped; other previews remain active.",
            COMMAND_ACK_TIMEOUT,
        )
    }

    pub(crate) fn start_take_comparison(
        &self,
        raw_path: &Path,
        processed_path: &Path,
        raw_start_frame: u64,
        raw_end_frame: u64,
        processed_start_frame: u64,
        processed_end_frame: u64,
    ) -> NativeAudioResult<AudioStatus> {
        self.request_status(
            SidecarCommand::Ephemeral(EphemeralCommand::StartTakeComparison {
                raw_path: raw_path.to_string_lossy().into_owned(),
                processed_path: processed_path.to_string_lossy().into_owned(),
                raw_start_frame,
                raw_end_frame,
                processed_start_frame,
                processed_end_frame,
            }),
            "Take comparison started with one synchronized audition voice.",
            COMMAND_ACK_TIMEOUT,
        )
    }

    pub(crate) fn switch_take_comparison_variant(
        &self,
        variant: AudioTakeVariant,
    ) -> NativeAudioResult<AudioStatus> {
        self.request_status(
            SidecarCommand::Ephemeral(EphemeralCommand::SwitchTakeComparisonVariant {
                variant: match variant {
                    AudioTakeVariant::Raw => TakeComparisonVariant::Raw,
                    AudioTakeVariant::Processed => TakeComparisonVariant::Processed,
                },
            }),
            "Take comparison variant switched without moving its audition cursor.",
            COMMAND_ACK_TIMEOUT,
        )
    }

    pub(crate) fn stop_take_comparison(&self) -> NativeAudioResult<AudioStatus> {
        self.request_status(
            SidecarCommand::Ephemeral(EphemeralCommand::StopTakeComparison),
            "Take comparison stopped.",
            COMMAND_ACK_TIMEOUT,
        )
    }

    pub(crate) fn enable_midi_listening(&self) -> NativeAudioResult<AudioStatus> {
        let status = self.request_status(
            SidecarCommand::Ephemeral(EphemeralCommand::EnableMidiListening),
            "MIDI listening enabled; all detected inputs are routed to instruments.",
            COMMAND_ACK_TIMEOUT,
        )?;
        self.recovery
            .runtime_controls
            .lock()
            .map_err(|_| NativeAudioError::LockPoisoned {
                resource: "Runtime control",
            })?
            .midi_listening = true;
        Ok(status)
    }

    pub(crate) fn disable_midi_listening(&self) -> NativeAudioResult<AudioStatus> {
        let status = self.request_status(
            SidecarCommand::Ephemeral(EphemeralCommand::DisableMidiListening),
            "MIDI listening disabled; no external MIDI device is being consumed.",
            COMMAND_ACK_TIMEOUT,
        )?;
        self.recovery
            .runtime_controls
            .lock()
            .map_err(|_| NativeAudioError::LockPoisoned {
                resource: "Runtime control",
            })?
            .midi_listening = false;
        Ok(status)
    }

    pub(crate) fn send_track_midi(
        &self,
        track_id: &TrackId,
        bytes: &[u8],
    ) -> NativeAudioResult<()> {
        if track_id.as_str().trim().is_empty() {
            return Err(NativeAudioError::native_rejected(
                "A target track is required for MIDI input.",
            ));
        }
        validate_midi_bytes(bytes)?;
        self.request_ack(
            SidecarCommand::Ephemeral(EphemeralCommand::SendTrackMidi {
                track_id: track_id.clone(),
                bytes: bytes.to_vec(),
            }),
            COMMAND_ACK_TIMEOUT,
        )
    }

    pub(crate) fn set_live_midi_target(&self, track_id: Option<&TrackId>) -> NativeAudioResult<()> {
        if track_id.is_some_and(|value| value.as_str().trim().is_empty()) {
            return Err(NativeAudioError::native_rejected(
                "A live MIDI target must be an Instrument Track.",
            ));
        }
        self.request_status(
            SidecarCommand::Ephemeral(EphemeralCommand::SetLiveMidiTarget {
                track_id: track_id.cloned(),
            }),
            "Live MIDI target updated.",
            COMMAND_ACK_TIMEOUT,
        )
        .map(drop)
    }

    pub(crate) fn panic_track_midi(&self, track_id: &TrackId) -> NativeAudioResult<()> {
        if track_id.as_str().trim().is_empty() {
            return Err(NativeAudioError::native_rejected(
                "A target track is required for MIDI panic.",
            ));
        }
        self.request_ack(
            SidecarCommand::Ephemeral(EphemeralCommand::PanicTrackMidi {
                track_id: track_id.clone(),
            }),
            COMMAND_ACK_TIMEOUT,
        )
    }

    pub(crate) fn recover_audio_device(&self) -> NativeAudioResult<AudioDeviceReopenOutcome> {
        self.reset_sidecar_restart_breaker();
        let expected_generation = self.sidecar_generation();
        match self.request_status(
            SidecarCommand::Lifecycle(LifecycleCommand::RecoverAudioDevice),
            "Audio device recovery requested; output remains muted until the device is ready.",
            AUDIO_DEVICE_COMMAND_TIMEOUT,
        ) {
            Ok(status) => Ok(AudioDeviceReopenOutcome::ReopenedInPlace(Box::new(status))),
            Err(error) if device_command_requires_restart(&error) => {
                self.restart_sidecar(
                    "Native audio sidecar is restarting with the startup guard active.",
                    expected_generation,
                )?;
                self.refresh_status()?;
                Ok(AudioDeviceReopenOutcome::RestoredPrevious {
                    error: restored_previous_device_error(error, "audioDevice.recover"),
                })
            }
            Err(error) => Err(error),
        }
    }

    pub(crate) fn set_audio_driver(
        &self,
        config: &AudioDriverConfig,
    ) -> NativeAudioResult<AudioDeviceReopenOutcome> {
        let command = SidecarCommand::Lifecycle(LifecycleCommand::SetAudioDriver {
            driver: config.driver.clone(),
            input_device: config.input_device.clone(),
            input_channel: config.input_channel,
            output_device: config.output_device.clone(),
            sample_rate: config.sample_rate,
            buffer_size: config.buffer_size,
        });
        let expected_generation = self.sidecar_generation();
        match self.request_status(
            command,
            "Audio driver switch requested; output remains muted until the new device is ready.",
            AUDIO_DEVICE_COMMAND_TIMEOUT,
        ) {
            Ok(status) => Ok(AudioDeviceReopenOutcome::ReopenedInPlace(Box::new(status))),
            Err(error) if device_command_requires_restart(&error) => {
                self.restart_sidecar(
                    "The audio driver switch stalled; the isolated engine is restarting.",
                    expected_generation,
                )?;
                self.refresh_status()?;
                Ok(AudioDeviceReopenOutcome::RestoredPrevious {
                    error: restored_previous_device_error(error, "audioDevice.activate"),
                })
            }
            Err(error) => Err(error),
        }
    }

    /// Applies a user-selected mute state and records only that user intent
    /// for future sidecar recovery.
    pub(crate) fn set_emergency_mute_from_user(
        &self,
        muted: bool,
    ) -> NativeAudioResult<AudioStatus> {
        let status = self.request_status(
            SidecarCommand::Lifecycle(LifecycleCommand::SetEmergencyMute { muted }),
            if muted {
                "User mute is engaged; saved and recorded data is unaffected."
            } else {
                "User mute was released."
            },
            COMMAND_ACK_TIMEOUT,
        )?;
        self.recovery
            .runtime_controls
            .lock()
            .map_err(|_| NativeAudioError::LockPoisoned {
                resource: "Runtime control",
            })?
            .user_emergency_muted = muted;
        Ok(status)
    }

    /// Explicitly releases the feedback detector's safety latch while
    /// preserving every other mute owner.
    pub(crate) fn reset_feedback_protection(&self) -> NativeAudioResult<AudioStatus> {
        self.request_status(
            SidecarCommand::Lifecycle(LifecycleCommand::SetFeedbackProtection { active: false }),
            "Feedback protection was released through the safety control.",
            COMMAND_ACK_TIMEOUT,
        )
    }

    /// Resets the playing devices and releases the output overload mute while
    /// preserving every other mute owner.
    pub(crate) fn reset_output_overload(&self) -> NativeAudioResult<AudioStatus> {
        self.request_status(
            SidecarCommand::Lifecycle(LifecycleCommand::ResetOutputOverload),
            "Output overload protection was reset.",
            COMMAND_ACK_TIMEOUT,
        )
    }

    pub(crate) fn set_engine_transition_mute(
        &self,
        active: bool,
    ) -> NativeAudioResult<AudioStatus> {
        self.request_status(
            SidecarCommand::Lifecycle(LifecycleCommand::SetEngineTransitionMute { active }),
            if active {
                "Audio engine transition started; output is muted until the graph is active."
            } else {
                "Audio engine transition completed."
            },
            COMMAND_ACK_TIMEOUT,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_timeout_becomes_a_failed_restore_result() {
        let error = restored_previous_device_error(
            NativeAudioError::Timeout {
                message: "device did not acknowledge".into(),
            },
            "audioDevice.activate",
        );
        let descriptor = error.descriptor();

        assert_eq!(descriptor.kind, "deviceTimeout");
        assert_eq!(
            descriptor
                .details
                .as_ref()
                .and_then(|details| details.get("restoredPreviousDevice"))
                .and_then(Value::as_bool),
            Some(true)
        );
    }
}
