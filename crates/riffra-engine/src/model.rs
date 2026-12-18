use riffra_api::output::AudioInstrumentFault;
use riffra_core::{DeviceId, TrackId};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Transport state of the native timeline.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum TransportState {
    Stopped,
    Starting,
    Playing,
    Paused,
    Faulted,
}

/// Arrange-recording phase of the native timeline.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum RecordingPhase {
    Idle,
    CountingIn,
    Recording,
    Stopping,
}

/// Live transport snapshot published by the native timeline.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TransportStatus {
    pub state: TransportState,
    /// Revision of the active graph; `None` when no graph could be read.
    pub revision: Option<u64>,
    pub timeline_tick: u64,
    /// Timeline position in output samples, including a pending seek.
    pub timeline_sample: i64,
    /// Samples processed by the audio device since the clock generation began.
    pub audio_clock_sample: u64,
    /// Output sample rate of the active graph; `None` when no graph could be read.
    pub sample_rate: Option<f64>,
    /// Sequence of the last transport or recording command applied by the audio thread.
    pub applied_command_sequence: u64,
    pub recording_phase: RecordingPhase,
    pub recording_start_tick: u64,
    pub recording_pass_ordinal: u32,
    pub armed_track_ids: Vec<TrackId>,
    pub instrument_faults: Vec<AudioInstrumentFault>,
    pub clock_generation: u64,
    pub discontinuity: u64,
}

/// Post-fader stereo meter of one Track.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TrackAudioMeter {
    pub track_id: TrackId,
    pub peak_left: f64,
    pub peak_right: f64,
    pub rms_left: f64,
    pub rms_right: f64,
}

/// Post-effect and post-fader stereo meter of a Group or Return.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BusAudioMeter {
    pub bus_id: String,
    pub peak_left: f64,
    pub peak_right: f64,
    pub rms_left: f64,
    pub rms_right: f64,
}

/// Meter frame of the Project that owns the active graph.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AudioMeterFrame {
    pub project_id: String,
    pub input_peak: f64,
    pub output_peak: f64,
    pub output_peak_left: f64,
    pub output_peak_right: f64,
    pub pre_limiter_peak: f64,
    pub limiter_gain_reduction_db: f64,
    pub hard_clip_samples: u64,
    pub invalid_samples: u64,
    pub feedback_suspected: bool,
    pub track_meters: Vec<TrackAudioMeter>,
    pub bus_meters: Vec<BusAudioMeter>,
}

/// Plugin state exchanged with the live native engine in the canonical
/// Base64 representation.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimePluginState {
    pub parameter_values: Vec<f32>,
    pub state_data: Option<String>,
    pub bypassed: bool,
}

/// Plugin state captured from an open native plugin editor.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PluginStateChanged {
    pub project_id: String,
    pub owner: riffra_core::EffectOwner,
    pub device_id: DeviceId,
    pub parameter_values: Vec<f32>,
    pub state_data: Option<String>,
    pub bypassed: bool,
    /// Arrangement revision of the graph used to capture this snapshot.
    pub arrangement_revision: u64,
    /// Plugin path captured when the editor was opened, for final state events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_plugin_path: Option<String>,
}

/// One rig's plugin state captured from its native editor.
///
/// Bypass is not part of it: the Host owns bypass and sends it with every
/// projection.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RigPluginStateChanged {
    pub rig_id: String,
    pub device_id: DeviceId,
    pub parameter_values: Vec<f32>,
    pub state_data: Option<String>,
    /// Rig projection revision used to capture this snapshot.
    pub revision: u64,
    /// Plugin path captured when the editor was opened, for final state events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_plugin_path: Option<String>,
}

/// One parameter changed in an open native plugin editor.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PluginParameterChanged {
    pub project_id: String,
    pub owner: riffra_core::EffectOwner,
    pub device_id: DeviceId,
    pub parameter_index: u32,
    pub value: f32,
}

/// Result of the Host runtime startup handshake.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeStartupFinished {
    pub succeeded: bool,
}

/// Canonical recording finalization after native offline processing.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RecordingFinalized {
    pub directory: String,
    pub succeeded: bool,
    pub message: Option<String>,
}

/// A replaced native runtime generation.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeRestarted {
    pub generation: u64,
}
