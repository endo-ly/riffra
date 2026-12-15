//! Messages written by `riffra-audio` and the response of `riffra-render`.
//!
//! Every struct denies unknown keys and every `Option` key is mandatory, so a
//! change in the native encoder fails decoding instead of degrading silently.

use super::commands::ExpectedResponse;
use super::nullable;
use riffra_core::{DeviceId, TrackId};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One line written by the realtime sidecar.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum SidecarMessage {
    /// The successful completion of one request.
    Response {
        request_id: u64,
        response: SidecarResponse,
    },
    /// The failed completion of one request.
    Error {
        request_id: u64,
        error: SidecarError,
    },
    /// A notification that belongs to no request.
    Event { event: SidecarEvent },
}

/// Successful completion payload of one request.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum SidecarResponse {
    AudioStatus(Box<WireAudioStatus>),
    /// The command entered the realtime queue and will be reported as applied in a later status.
    TransportAccepted {
        command_sequence: u64,
    },
    TimelineAck {},
    TimelineIdleAck {},
    MidiAck {},
    MixAck {},
    DeviceAck {},
    RigAck {},
    DeviceStatus(WireDeviceStatus),
    DeviceParameters(WireDeviceParameters),
    DevicePrograms(WireDevicePrograms),
    PluginState(WirePluginStateResponse),
    /// State of a device after it loaded the requested program.
    DeviceProgramChanged(WirePluginStateResponse),
}

impl SidecarResponse {
    /// Returns the response type used to match the pending request.
    pub(crate) fn kind(&self) -> ExpectedResponse {
        match self {
            Self::AudioStatus(_) => ExpectedResponse::AudioStatus,
            Self::TransportAccepted { .. } => ExpectedResponse::TransportAccepted,
            Self::TimelineAck {} => ExpectedResponse::TimelineAck,
            Self::TimelineIdleAck {} => ExpectedResponse::TimelineIdleAck,
            Self::MidiAck {} => ExpectedResponse::MidiAck,
            Self::MixAck {} => ExpectedResponse::MixAck,
            Self::DeviceAck {} => ExpectedResponse::DeviceAck,
            Self::RigAck {} => ExpectedResponse::RigAck,
            Self::DeviceStatus(_) => ExpectedResponse::DeviceStatus,
            Self::DeviceParameters(_) => ExpectedResponse::DeviceParameters,
            Self::DevicePrograms(_) => ExpectedResponse::DevicePrograms,
            Self::PluginState(_) => ExpectedResponse::PluginState,
            Self::DeviceProgramChanged(_) => ExpectedResponse::DeviceProgramChanged,
        }
    }
}

/// A structured sidecar failure.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SidecarError {
    pub(crate) kind: String,
    pub(crate) message: String,
    pub(crate) operation: String,
    /// Kind-specific diagnostic values.
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<Value>")]
    pub(crate) details: Option<Value>,
}

/// A notification written independently of any request.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum SidecarEvent {
    TimelineLoadProgress {
        request_id: u64,
        progress: crate::api::output::RuntimeLoadStep,
    },
    /// The first message of a sidecar generation.
    Ready {
        protocol_version: u32,
        status: Box<WireAudioStatus>,
    },
    AudioStatus(Box<WireAudioStatus>),
    AudioMeters(WireAudioMeters),
    TransportStatus(WireTransportStatus),
    RecordingComplete(WireRecordingComplete),
    PluginStateChanged(WirePluginStateChanged),
    PluginStateFinal(WirePluginStateChanged),
    PluginParameterChanged(WirePluginParameterChanged),
    RigPluginStateChanged(WireRigPluginStateChanged),
    RigPluginStateFinal(WireRigPluginStateFinal),
    /// A failure that is not tied to a request, such as a lost device.
    Fault(SidecarError),
}

/// Output state computed by the native safety chain.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) enum WireAudioState {
    Ready,
    Muted,
    Faulted,
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireAudioStatus {
    pub(crate) state: WireAudioState,
    pub(crate) message: String,
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<String>")]
    pub(crate) driver: Option<String>,
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<String>")]
    pub(crate) input_device: Option<String>,
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<u32>")]
    pub(crate) input_channel: Option<u32>,
    pub(crate) input_channels: Vec<WireAudioChannel>,
    pub(crate) active_input_channels: Vec<u32>,
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<String>")]
    pub(crate) output_device: Option<String>,
    pub(crate) output_channels: Vec<WireAudioChannel>,
    pub(crate) active_output_channels: Vec<u32>,
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<f64>")]
    pub(crate) sample_rate: Option<f64>,
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<u32>")]
    pub(crate) buffer_size: Option<u32>,
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<f64>")]
    pub(crate) round_trip_ms: Option<f64>,
    /// Transport position of the active graph; `null` when no graph could be read.
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<u64>")]
    pub(crate) timeline_tick: Option<u64>,
    pub(crate) recording: WireRecordingStatus,
    pub(crate) midi_inputs: Vec<WireMidiDevice>,
    pub(crate) midi_outputs: Vec<WireMidiDevice>,
    pub(crate) midi_input_active: bool,
    pub(crate) midi_messages: u64,
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<u8>")]
    pub(crate) last_midi_note: Option<u8>,
    pub(crate) input_peak: f64,
    pub(crate) output_peak: f64,
    pub(crate) invalid_samples: u64,
    pub(crate) feedback_suspected: bool,
    pub(crate) previewing: bool,
    pub(crate) instrument_previewing: bool,
    pub(crate) mute_reasons: u32,
    pub(crate) internal_effect_meters: Vec<WireInternalEffectMeter>,
    pub(crate) diagnostics: WireAudioDiagnostics,
}

/// Gain reduction of one native compressor in the active graph.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireInternalEffectMeter {
    pub(crate) device_id: DeviceId,
    pub(crate) gr_db_peak: f64,
    pub(crate) gr_db_avg: f64,
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireAudioChannel {
    pub(crate) index: u32,
    pub(crate) name: String,
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireMidiDevice {
    pub(crate) id: String,
    pub(crate) name: String,
}

/// Whether a capture lost any audio block or MIDI event.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) enum WireRecoveryStatus {
    Clean,
    Partial,
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireRecordingStatus {
    pub(crate) active: bool,
    pub(crate) processing: bool,
    pub(crate) cancelled: bool,
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<String>")]
    pub(crate) directory: Option<String>,
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<f64>")]
    pub(crate) sample_rate: Option<f64>,
    pub(crate) samples_written: u64,
    pub(crate) dropped_midi_events: u64,
    pub(crate) dropped_blocks: u64,
    pub(crate) missing_samples: u64,
    pub(crate) raw_attempted_samples: u64,
    pub(crate) processed_attempted_samples: u64,
    pub(crate) raw_dropped_blocks: u64,
    pub(crate) processed_dropped_blocks: u64,
    pub(crate) raw_missing_samples: u64,
    pub(crate) processed_missing_samples: u64,
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<u64>")]
    pub(crate) raw_dropout_start_sample: Option<u64>,
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<u64>")]
    pub(crate) raw_dropout_end_sample: Option<u64>,
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<u64>")]
    pub(crate) processed_dropout_start_sample: Option<u64>,
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<u64>")]
    pub(crate) processed_dropout_end_sample: Option<u64>,
    pub(crate) recovery_status: WireRecoveryStatus,
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<String>")]
    pub(crate) error: Option<String>,
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireAudioDiagnostics {
    pub(crate) realtime: crate::api::output::AudioDiagnosticsRealtime,
    pub(crate) track_loads: Vec<crate::api::output::AudioTrackLoad>,
    pub(crate) pre_limiter_peak: f64,
    pub(crate) limiter_gain_reduction_db: f64,
    pub(crate) hard_clip_samples: u64,
    pub(crate) live_midi_drops: u64,
    pub(crate) graph_revision: u64,
    pub(crate) graph_publish_count: u64,
    pub(crate) track_count: u64,
    pub(crate) instrument_runtime_count: u64,
    pub(crate) plugin_count: u64,
    pub(crate) maximum_latency_samples: u64,
    pub(crate) automation_warnings: Vec<String>,
    pub(crate) instrument_faults: Vec<WireInstrumentFault>,
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireInstrumentFault {
    pub(crate) track_id: TrackId,
    pub(crate) instrument_type: String,
    pub(crate) fault_code: u32,
    pub(crate) dropped_midi_events: u64,
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireAudioMeters {
    /// Project that owns the metered graph; `null` before a graph exists.
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<String>")]
    pub(crate) project_id: Option<String>,
    pub(crate) input_peak: f64,
    pub(crate) output_peak: f64,
    pub(crate) output_peak_left: f64,
    pub(crate) output_peak_right: f64,
    pub(crate) invalid_samples: u64,
    pub(crate) pre_limiter_peak: f64,
    pub(crate) limiter_gain_reduction_db: f64,
    pub(crate) hard_clip_samples: u64,
    pub(crate) mute_reasons: u32,
    pub(crate) feedback_suspected: bool,
    pub(crate) previewing: bool,
    pub(crate) instrument_previewing: bool,
    pub(crate) track_meters: Vec<WireTrackMeter>,
    pub(crate) bus_meters: Vec<crate::model::BusAudioMeter>,
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireTrackMeter {
    pub(crate) track_id: TrackId,
    pub(crate) peak_left: f64,
    pub(crate) peak_right: f64,
    pub(crate) rms_left: f64,
    pub(crate) rms_right: f64,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) enum WireTransportState {
    Stopped,
    Starting,
    Playing,
    Paused,
    Faulted,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) enum WireRecordingPhase {
    Idle,
    CountingIn,
    Recording,
    Stopping,
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireTransportStatus {
    pub(crate) state: WireTransportState,
    /// Revision of the active graph; `null` when no graph could be read.
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<u64>")]
    pub(crate) revision: Option<u64>,
    pub(crate) timeline_tick: u64,
    pub(crate) timeline_sample: i64,
    pub(crate) audio_clock_sample: u64,
    /// Output sample rate of the active graph; `null` when no graph could be read.
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<f64>")]
    pub(crate) sample_rate: Option<f64>,
    pub(crate) applied_command_sequence: u64,
    pub(crate) recording_phase: WireRecordingPhase,
    pub(crate) recording_start_tick: u64,
    pub(crate) recording_pass_ordinal: u32,
    pub(crate) armed_track_ids: Vec<TrackId>,
    pub(crate) instrument_faults: Vec<WireInstrumentFault>,
    pub(crate) clock_generation: u64,
    pub(crate) discontinuity: u64,
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireRecordingComplete {
    pub(crate) directory: String,
    pub(crate) success: bool,
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<String>")]
    pub(crate) message: Option<String>,
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WirePluginState {
    pub(crate) parameter_values: Vec<f32>,
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<String>")]
    pub(crate) state_data: Option<String>,
    pub(crate) bypassed: bool,
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WirePluginStateResponse {
    pub(crate) state: WirePluginState,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireDeviceSidechainCapability {
    pub(crate) available: bool,
    pub(crate) mono: bool,
    pub(crate) stereo: bool,
    pub(crate) channels: u32,
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<String>")]
    pub(crate) reason: Option<String>,
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireDeviceCapabilities {
    pub(crate) parameters: bool,
    pub(crate) state: bool,
    pub(crate) presets: bool,
    pub(crate) editor: bool,
    pub(crate) sidechain: WireDeviceSidechainCapability,
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireDeviceStatus {
    pub(crate) name: String,
    pub(crate) bypassed: bool,
    pub(crate) parameter_count: u32,
    pub(crate) capabilities: WireDeviceCapabilities,
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireDeviceParameterChoice {
    pub(crate) value: f32,
    pub(crate) display_value: String,
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireDeviceParameter {
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<String>")]
    pub(crate) parameter_id: Option<String>,
    pub(crate) index: u32,
    pub(crate) name: String,
    pub(crate) value: f32,
    pub(crate) default_value: f32,
    pub(crate) automatable: bool,
    pub(crate) display_value: String,
    pub(crate) label: String,
    pub(crate) discrete: bool,
    pub(crate) step_count: u32,
    pub(crate) choices: Vec<WireDeviceParameterChoice>,
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireDeviceParameters {
    pub(crate) parameters: Vec<WireDeviceParameter>,
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireDeviceProgram {
    pub(crate) index: u32,
    pub(crate) name: String,
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireDevicePrograms {
    /// Selected program; `null` when the plugin reports none.
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<u32>")]
    pub(crate) current_index: Option<u32>,
    pub(crate) programs: Vec<WireDeviceProgram>,
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WirePluginStateChanged {
    pub(crate) project_id: String,
    pub(crate) owner: riffra_core::EffectOwner,
    pub(crate) device_id: DeviceId,
    pub(crate) state: WirePluginState,
    pub(crate) arrangement_revision: u64,
    #[serde(default)]
    pub(crate) source_plugin_path: Option<String>,
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireRigPluginStateChanged {
    pub(crate) rig_id: String,
    pub(crate) device_id: DeviceId,
    pub(crate) state: WirePluginState,
    pub(crate) revision: u64,
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireRigPluginStateFinal {
    pub(crate) rig_id: String,
    pub(crate) device_id: DeviceId,
    pub(crate) state: WirePluginState,
    pub(crate) revision: u64,
    pub(crate) source_plugin_path: String,
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WirePluginParameterChanged {
    pub(crate) project_id: String,
    pub(crate) owner: riffra_core::EffectOwner,
    pub(crate) device_id: DeviceId,
    pub(crate) parameter_index: u32,
    pub(crate) value: f32,
}

/// The one line written by `riffra-render`.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum RenderMessage {
    OfflineRenderComplete {
        frames: u64,
        sample_rate: u32,
        automation_warnings: Vec<String>,
    },
    Error(SidecarError),
}

/// Standalone audio device discovery responses.
#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum ProbeMessage {
    AudioDeviceProbe {
        drivers: Vec<crate::api::output::AudioDriverInfo>,
        refreshed_at_ms: u64,
        message: String,
        mute_reasons: u32,
        limiter_ceiling: f64,
    },
    DeviceChannels(crate::api::output::DeviceChannels),
}

/// Standalone scanner responses, decoded independently of plugin output.
#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum PluginScanMessage {
    #[serde(rename = "pluginScanResult")]
    Result {
        path: String,
        plugins: Vec<PluginScanMetadata>,
        load_tested: bool,
        load_test_message: String,
        load_test_duration_ms: f64,
        scan_duration_ms: f64,
    },
    #[serde(rename = "pluginScanError")]
    Error {
        kind: String,
        path: String,
        message: String,
        operation: String,
        details: PluginScanErrorDetails,
    },
    #[serde(rename = "pluginLoadTestResult")]
    LoadTestResult {
        path: String,
        success: bool,
        message: String,
        duration_ms: f64,
    },
    #[serde(rename = "pluginSidechainCapability")]
    SidechainCapability {
        path: String,
        sidechain: WireDeviceSidechainCapability,
    },
    #[serde(rename = "pluginParameters")]
    Parameters {
        path: String,
        parameters: Vec<PluginParameterDescription>,
        parameter_values: Vec<f32>,
        #[serde(deserialize_with = "nullable")]
        #[schemars(with = "super::schema::RequiredNullable<String>")]
        state_data: Option<String>,
        conversions: Vec<Vec<PluginParameterDisplayConversion>>,
    },
}

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PluginParameterChoice {
    pub(crate) value: f32,
    pub(crate) display_value: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PluginParameterDescription {
    pub(crate) index: u32,
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<String>")]
    pub(crate) parameter_id: Option<String>,
    pub(crate) name: String,
    pub(crate) default_value: f32,
    pub(crate) automatable: bool,
    pub(crate) discrete: bool,
    pub(crate) choices: Vec<PluginParameterChoice>,
}

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PluginParameterDisplayConversion {
    pub(crate) index: u32,
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<f32>")]
    pub(crate) value: Option<f32>,
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<String>")]
    pub(crate) error: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PluginScanMetadata {
    pub(crate) name: String,
    pub(crate) descriptive_name: String,
    pub(crate) vendor: String,
    pub(crate) version: String,
    pub(crate) category: String,
    pub(crate) format: String,
    pub(crate) path: String,
    pub(crate) identifier: String,
    pub(crate) unique_id: i64,
    pub(crate) deprecated_uid: i64,
    pub(crate) num_inputs: u32,
    pub(crate) num_outputs: u32,
    pub(crate) is_instrument: bool,
    pub(crate) has_shared_container: bool,
    pub(crate) last_file_modified_ms: i64,
    pub(crate) last_info_updated_ms: i64,
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PluginScanErrorDetails {
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "super::schema::RequiredNullable<String>")]
    pub(crate) path: Option<String>,
}
