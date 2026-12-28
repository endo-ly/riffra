use riffra_core::{ClipId, DeviceId, TrackId};
use serde::{Deserialize, Serialize};
/// A complete versioned timeline snapshot sent to the native audio engine.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct TimelineSnapshot {
    pub project_id: String,
    /// Arrangement revision used for diagnostics and transport display.
    pub revision: u64,
    pub graph: ExecutionGraph,
}

/// Executable timeline state shared by live playback and offline rendering.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionGraph {
    pub mixdown: GraphMixdown,
    #[schemars(with = "crate::execution::schema::TimebaseSchema")]
    pub timebase: GraphTimebase,
    pub loop_range: GraphLoopRange,
    #[schemars(with = "crate::execution::schema::RequiredNullable<GraphTickRange>")]
    pub punch_range: Option<GraphTickRange>,
    pub metronome_enabled: bool,
    pub metronome_sound: riffra_core::MetronomeSound,
    pub master_gain_db: f64,
    pub tracks: Vec<GraphTrack>,
    pub mixer: GraphMixer,
    pub automation: Vec<GraphAutomationLane>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct GraphMixer {
    pub master_effects: Vec<GraphEffectDevice>,
    pub buses: Vec<GraphMixBus>,
    #[schemars(with = "Vec<crate::execution::schema::SendSchema>")]
    pub sends: Vec<riffra_core::Send>,
    #[schemars(with = "Vec<crate::execution::schema::SidechainSendSchema>")]
    pub sidechain_sends: Vec<riffra_core::SidechainSend>,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct GraphMixBus {
    pub id: String,
    pub kind: riffra_core::MixBusKind,
    pub gain_db: f64,
    pub pan: f64,
    pub pan_law: riffra_core::PanLaw,
    pub muted: bool,
    pub solo: bool,
    pub effects: Vec<GraphEffectDevice>,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct GraphMixdown {
    /// Tick the song ends at. The fade-out ends `tail_seconds` after it.
    pub musical_end_tick: u64,
    pub tail_seconds: f64,
    pub fade_out_seconds: f64,
    pub plugin_warm_up_seconds: f64,
}

impl Default for GraphMixdown {
    fn default() -> Self {
        Self {
            musical_end_tick: 0,
            tail_seconds: 0.0,
            fade_out_seconds: 0.0,
            plugin_warm_up_seconds: 0.0,
        }
    }
}

pub type GraphTimebase = riffra_core::ProjectTimebase;

/// Disabled loop ranges retain their endpoints for recording status.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct GraphLoopRange {
    pub enabled: bool,
    pub start_tick: u64,
    pub end_tick: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct GraphTickRange {
    pub start_tick: u64,
    pub end_tick: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct GraphTrack {
    pub id: TrackId,
    pub kind: GraphTrackKind,
    pub gain_db: f64,
    pub pan: f64,
    pub pan_law: riffra_core::PanLaw,
    pub external_audio_source_track_ids: Vec<TrackId>,
    #[schemars(with = "crate::execution::schema::RequiredNullable<String>")]
    pub output_bus_id: Option<String>,
    pub muted: bool,
    pub solo: bool,
    pub armed: bool,
    /// Whether the physical audio input is monitored through the Track.
    pub monitor_input: bool,
    #[schemars(with = "crate::execution::schema::RequiredNullable<GraphAudioInput>")]
    pub audio_input: Option<GraphAudioInput>,
    pub midi_input: GraphMidiInput,
    pub effects: Vec<GraphEffectDevice>,
    #[schemars(with = "crate::execution::schema::RequiredNullable<GraphInstrument>")]
    pub instrument: Option<GraphInstrument>,
    pub audio_clips: Vec<GraphAudioClip>,
    pub midi_clips: Vec<GraphMidiClip>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub enum GraphTrackKind {
    Audio,
    Instrument,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct GraphAudioInput {
    pub channel_index: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct GraphMidiInput {
    #[schemars(with = "crate::execution::schema::RequiredNullable<String>")]
    pub device_id: Option<String>,
    #[schemars(with = "crate::execution::schema::RequiredNullable<u8>")]
    pub channel: Option<u8>,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct GraphAutomationLane {
    pub target: riffra_core::AutomationTarget,
    pub interpolation: riffra_core::AutomationInterpolation,
    pub points: Vec<GraphAutomationPoint>,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct GraphAutomationPoint {
    pub tick: u64,
    pub value: f64,
}

/// One effect device of a channel chain in execution order.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum GraphEffectDevice {
    Vst3 {
        id: DeviceId,
        path: String,
        #[schemars(with = "crate::execution::schema::RequiredNullable<String>")]
        plugin_identifier: Option<String>,
        state: GraphPluginState,
    },
    /// A native effect. It is projected even while bypassed so that restoring
    /// it never reloads the VST3 plugins beside it.
    Internal {
        id: DeviceId,
        effect_type: riffra_core::InternalEffectType,
        bypassed: bool,
        /// Physical values in catalog index order.
        parameter_values: Vec<f64>,
    },
}

impl GraphEffectDevice {
    /// Returns the canonical identity of this device.
    pub fn id(&self) -> &str {
        match self {
            Self::Vst3 { id, .. } | Self::Internal { id, .. } => id.as_str(),
        }
    }

    /// Returns the identity of the implementation this device runs.
    ///
    /// A prepared chain is reusable while every device keeps its implementation
    /// identity: the plugin path of a VST3 device, or the catalog identity of a
    /// native effect.
    pub fn implementation(&self) -> String {
        match self {
            Self::Vst3 {
                path,
                plugin_identifier,
                ..
            } => format!(
                "{}#{}",
                path,
                plugin_identifier.as_deref().unwrap_or_default()
            ),
            Self::Internal { effect_type, .. } => format!("internal:{}", effect_type.identifier()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct GraphPluginState {
    #[schemars(with = "crate::execution::schema::RequiredNullable<String>")]
    pub state_file_path: Option<String>,
    pub parameter_values: Vec<f32>,
    #[schemars(with = "crate::execution::schema::RequiredNullable<u32>")]
    pub program_index: Option<u32>,
    pub bypassed: bool,
    /// Last native edit token accepted into canonical state.
    /// Cleared to `None` by non-editor changes (API / Undo / Redo).
    #[schemars(with = "crate::execution::schema::RequiredNullable<u64>")]
    pub acknowledged_edit_token: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum GraphInstrument {
    Vst3 {
        id: DeviceId,
        path: String,
        #[schemars(with = "crate::execution::schema::RequiredNullable<String>")]
        plugin_identifier: Option<String>,
        state: GraphPluginState,
        #[schemars(with = "crate::execution::schema::InstrumentMidiSettingsSchema")]
        midi: riffra_core::InstrumentMidiSettings,
        plays_own_score: bool,
    },
    Internal {
        id: DeviceId,
        definition_json: String,
        definition_base_dir: String,
        #[schemars(with = "crate::execution::schema::InstrumentMidiSettingsSchema")]
        midi: riffra_core::InstrumentMidiSettings,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct GraphAudioClip {
    pub id: ClipId,
    pub path: String,
    pub source_sample_rate: u32,
    pub source_start_frame: u64,
    pub source_end_frame: u64,
    pub duration_frames: u64,
    pub duration_sample_rate: u32,
    pub start_tick: u64,
    pub fade_in_frames: u64,
    pub fade_out_frames: u64,
    pub fade_shape: GraphFadeShape,
    pub gain_db: f64,
    pub pan: f64,
    pub take_variant: GraphTakeVariant,
    pub loop_enabled: bool,
    pub muted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub enum GraphFadeShape {
    Linear,
    EqualPower,
    Smooth,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub enum GraphTakeVariant {
    Raw,
    Processed,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct GraphMidiClip {
    pub id: ClipId,
    pub start_tick: u64,
    pub duration_ticks: u64,
    pub loop_enabled: bool,
    pub muted: bool,
    pub notes: Vec<GraphMidiNote>,
    pub events: Vec<GraphMidiEvent>,
    pub instrument_control_events: Vec<riffra_core::InstrumentControlEvent>,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct GraphMidiNote {
    pub start_tick: u64,
    pub duration_ticks: u64,
    pub note: u8,
    pub velocity: u8,
    pub channel: u8,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct GraphMidiEvent {
    pub kind: GraphMidiEventKind,
    pub tick: u64,
    pub channel: u8,
    pub data1: u8,
    pub data2: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub enum GraphMidiEventKind {
    ControlChange,
    PitchBend,
    ChannelPressure,
}

/// One rig sent to the realtime sidecar.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct RigProjection {
    pub rig_id: String,
    /// Projection revision assigned by the Host for editor state correlation.
    pub revision: u64,
    pub audio_input_channel: u32,
    pub gain_db: f64,
    pub effects: Vec<GraphEffectDevice>,
}

/// A request sent to `riffra-engine --render`.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct OfflineRenderRequest {
    pub include_end_events: bool,
    pub tail_seconds: f64,
    pub graph: ExecutionGraph,
    pub output: OfflineRenderOutput,
    /// Tick the engine starts processing from, at or before `start_tick`. Audio before
    /// `start_tick` builds up device state and is not written.
    pub process_start_tick: u64,
    pub start_tick: u64,
    pub end_tick: u64,
    pub sample_rate: u32,
    pub block_size: u32,
    pub normalize: bool,
    pub render_mode: riffra_core::RenderMode,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum OfflineRenderOutput {
    Mixdown {
        destination: String,
    },
    Capture {
        outputs: Vec<OfflineCaptureOutput>,
        gain_reductions: Vec<OfflineGainReductionOutput>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct OfflineCaptureOutput {
    pub target: riffra_api::params::CaptureTarget,
    pub destination: String,
}

/// Native effect whose gain reduction is written as a [`GainReductionTrace`] file.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub struct OfflineGainReductionOutput {
    pub device_id: DeviceId,
    pub destination: String,
}

/// Gain reduction of one effect over a Capture, aligned with the WAVs written beside it.
///
/// Value `i` covers the WAV frames from `i * hop_frames`. Values are zero or below, in dB.
#[derive(Clone, Debug, PartialEq, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GainReductionTrace {
    pub schema_version: u32,
    pub device_id: DeviceId,
    pub sample_rate: u32,
    pub frames: u64,
    pub hop_frames: u32,
    /// Deepest reduction inside each hop.
    pub peak_db: Vec<f64>,
    /// Mean reduction of each hop.
    pub average_db: Vec<f64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn track_id_value(value: &str) -> TrackId {
        TrackId::new(value).unwrap()
    }

    fn clip_id_value(value: &str) -> ClipId {
        ClipId::new(value).unwrap()
    }

    fn device_id_value(value: &str) -> DeviceId {
        DeviceId::new(value).unwrap()
    }

    fn fixture_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../contracts/execution-graph")
    }

    fn state(state_file_path: Option<&str>, bypassed: bool) -> GraphPluginState {
        GraphPluginState {
            state_file_path: state_file_path.map(str::to_owned),
            parameter_values: vec![0.25, 0.75],
            program_index: None,
            bypassed,
            acknowledged_edit_token: None,
        }
    }

    fn full_snapshot() -> TimelineSnapshot {
        let shared = |kind: GraphTrackKind,
                      monitor_input: bool,
                      audio_input: Option<GraphAudioInput>,
                      device_id: Option<&str>,
                      channel: Option<u8>,
                      instrument: Option<GraphInstrument>,
                      audio_clips: Vec<GraphAudioClip>| {
            GraphTrack {
                pan_law: riffra_core::PanLaw::EqualPower,
                external_audio_source_track_ids: Vec::new(),
                output_bus_id: None,
                id: track_id_value(&format!(
                    "track-{}",
                    matches!(kind, GraphTrackKind::Instrument)
                )),
                kind,
                gain_db: 1.5,
                pan: -0.25,
                muted: false,
                solo: true,
                armed: true,
                monitor_input,
                audio_input,
                midi_input: GraphMidiInput {
                    device_id: device_id.map(str::to_owned),
                    channel,
                },
                effects: vec![
                    GraphEffectDevice::Vst3 {
                        id: device_id_value("fx-1"),
                        path: "plugins/fx.vst3".into(),
                        plugin_identifier: Some("VST3-FX-1".into()),
                        state: state(Some("runtime-state/blobs/opaque.vststate"), false),
                    },
                    GraphEffectDevice::Internal {
                        id: device_id_value("fx-native"),
                        effect_type: riffra_core::InternalEffectType::Compressor(
                            riffra_core::CompressorMode::Clean,
                        ),
                        bypassed: true,
                        parameter_values: vec![
                            0.0,
                            -18.0,
                            2.0,
                            10.0,
                            100.0,
                            6.0,
                            0.0,
                            20.0,
                            std::f64::consts::FRAC_1_SQRT_2,
                            0.0,
                            100.0,
                            0.0,
                        ],
                    },
                    GraphEffectDevice::Internal {
                        id: device_id_value("fx-transient"),
                        effect_type: riffra_core::InternalEffectType::TransientShaper,
                        bypassed: false,
                        parameter_values: vec![0.0, 0.0, 15.0, 350.0, 100.0, 0.0],
                    },
                    GraphEffectDevice::Internal {
                        id: device_id_value("fx-filter"),
                        effect_type: riffra_core::InternalEffectType::Filter,
                        bypassed: false,
                        parameter_values: vec![0.0, 1.0, 1000.0, 15.0, 0.0, 100.0, 0.0],
                    },
                    GraphEffectDevice::Internal {
                        id: device_id_value("fx-delay"),
                        effect_type: riffra_core::InternalEffectType::Delay,
                        bypassed: true,
                        parameter_values: vec![
                            0.0, 1.0, 8.0, 250.0, 0.0, 35.0, 120.0, 6000.0, 0.0, 30.0, 0.0,
                        ],
                    },
                    GraphEffectDevice::Internal {
                        id: device_id_value("fx-phaser"),
                        effect_type: riffra_core::InternalEffectType::Phaser,
                        bypassed: false,
                        parameter_values: vec![
                            2.0, 0.0, 0.4, 2.0, 65.0, 800.0, 35.0, 90.0, 50.0, 0.0,
                        ],
                    },
                    GraphEffectDevice::Internal {
                        id: device_id_value("fx-flanger"),
                        effect_type: riffra_core::InternalEffectType::Flanger,
                        bypassed: false,
                        parameter_values: vec![0.0, 0.3, 1.0, 2.5, 60.0, 40.0, 90.0, 50.0, 0.0],
                    },
                    GraphEffectDevice::Internal {
                        id: device_id_value("fx-compressor-character"),
                        effect_type: riffra_core::InternalEffectType::Compressor(
                            riffra_core::CompressorMode::Character,
                        ),
                        bypassed: false,
                        parameter_values: vec![35.0, 25.0, 100.0, 0.0, 100.0, 0.0],
                    },
                    GraphEffectDevice::Internal {
                        id: device_id_value("fx-clipper"),
                        effect_type: riffra_core::InternalEffectType::Clipper,
                        bypassed: false,
                        parameter_values: vec![0.0, -0.5, 0.0, 100.0, 0.0],
                    },
                    GraphEffectDevice::Internal {
                        id: device_id_value("fx-saturator-tape"),
                        effect_type: riffra_core::InternalEffectType::Saturator(
                            riffra_core::SaturatorMode::Tape,
                        ),
                        bypassed: false,
                        parameter_values: vec![
                            0.0, 50.0, 50.0, 0.0, 50.0, 0.0, 50.0, 68.75, 100.0, 0.0,
                        ],
                    },
                    GraphEffectDevice::Internal {
                        id: device_id_value("fx-saturator-drive"),
                        effect_type: riffra_core::InternalEffectType::Saturator(
                            riffra_core::SaturatorMode::Drive,
                        ),
                        bypassed: false,
                        parameter_values: vec![30.0, 100.0, 0.0],
                    },
                    GraphEffectDevice::Internal {
                        id: device_id_value("fx-saturator-wavefold"),
                        effect_type: riffra_core::InternalEffectType::Saturator(
                            riffra_core::SaturatorMode::Wavefold,
                        ),
                        bypassed: false,
                        parameter_values: vec![0.0, 0.0, 50.0, 100.0, 0.0],
                    },
                    GraphEffectDevice::Internal {
                        id: device_id_value("fx-bitcrusher"),
                        effect_type: riffra_core::InternalEffectType::Bitcrusher,
                        bypassed: false,
                        parameter_values: vec![44100.0, 16.0, 100.0, 0.0],
                    },
                    GraphEffectDevice::Internal {
                        id: device_id_value("fx-reverb-plate"),
                        effect_type: riffra_core::InternalEffectType::Reverb(
                            riffra_core::ReverbMode::Plate,
                        ),
                        bypassed: false,
                        parameter_values: vec![15.0, 50.0, 120.0, 8000.0, 25.0, 0.0],
                    },
                    GraphEffectDevice::Internal {
                        id: device_id_value("fx-reverb-ambient"),
                        effect_type: riffra_core::InternalEffectType::Reverb(
                            riffra_core::ReverbMode::Ambient,
                        ),
                        bypassed: false,
                        parameter_values: vec![
                            20.0, 50.0, 50.0, 50.0, 100.0, 80.0, 120.0, 8000.0, 30.0, 0.0,
                        ],
                    },
                    GraphEffectDevice::Internal {
                        id: device_id_value("fx-chorus"),
                        effect_type: riffra_core::InternalEffectType::Chorus,
                        bypassed: false,
                        parameter_values: vec![0.4, 3.5, 50.0, 0.0],
                    },
                    GraphEffectDevice::Internal {
                        id: device_id_value("fx-gate"),
                        effect_type: riffra_core::InternalEffectType::Gate,
                        bypassed: false,
                        parameter_values: vec![
                            -40.0,
                            6.0,
                            80.0,
                            10.0,
                            1.0,
                            50.0,
                            150.0,
                            0.0,
                            20.0,
                            std::f64::consts::FRAC_1_SQRT_2,
                            0.0,
                        ],
                    },
                    GraphEffectDevice::Internal {
                        id: device_id_value("fx-limiter"),
                        effect_type: riffra_core::InternalEffectType::Limiter,
                        bypassed: false,
                        parameter_values: vec![0.0, -1.0, 100.0],
                    },
                    GraphEffectDevice::Internal {
                        id: device_id_value("fx-tremolo"),
                        effect_type: riffra_core::InternalEffectType::Tremolo,
                        bypassed: false,
                        parameter_values: vec![0.0, 4.0, 10.0, 50.0, 0.0, 0.0],
                    },
                    GraphEffectDevice::Internal {
                        id: device_id_value("fx-reverb-room"),
                        effect_type: riffra_core::InternalEffectType::Reverb(
                            riffra_core::ReverbMode::Room,
                        ),
                        bypassed: false,
                        parameter_values: vec![
                            0.0, 30.0, 40.0, 40.0, 50.0, 100.0, 12000.0, 20.0, 0.0,
                        ],
                    },
                ],
                instrument,
                audio_clips,
                midi_clips: vec![GraphMidiClip {
                    instrument_control_events: Vec::new(),
                    id: clip_id_value("midi-1"),
                    start_tick: 120,
                    duration_ticks: 960,
                    loop_enabled: true,
                    muted: false,
                    notes: vec![GraphMidiNote {
                        start_tick: 0,
                        duration_ticks: 480,
                        note: 60,
                        velocity: 100,
                        channel: 1,
                    }],
                    events: vec![GraphMidiEvent {
                        kind: GraphMidiEventKind::ControlChange,
                        tick: 100,
                        channel: 1,
                        data1: 1,
                        data2: 2,
                    }],
                }],
            }
        };
        let audio_clips = vec![
            GraphAudioClip {
                id: clip_id_value("audio-linear-raw"),
                path: "audio/one.wav".into(),
                source_sample_rate: 48_000,
                source_start_frame: 0,
                source_end_frame: 48_000,
                duration_frames: 48_000,
                duration_sample_rate: 48_000,
                start_tick: 0,
                fade_in_frames: 0,
                fade_out_frames: 0,
                fade_shape: GraphFadeShape::Linear,
                gain_db: 0.0,
                pan: 0.0,
                take_variant: GraphTakeVariant::Raw,
                loop_enabled: false,
                muted: false,
            },
            GraphAudioClip {
                id: clip_id_value("audio-equal-processed"),
                path: "audio/two.wav".into(),
                source_sample_rate: 44_100,
                source_start_frame: 1,
                source_end_frame: 44_101,
                duration_frames: 44_100,
                duration_sample_rate: 44_100,
                start_tick: 960,
                fade_in_frames: 128,
                fade_out_frames: 256,
                fade_shape: GraphFadeShape::EqualPower,
                gain_db: -3.0,
                pan: 0.5,
                take_variant: GraphTakeVariant::Processed,
                loop_enabled: true,
                muted: true,
            },
            GraphAudioClip {
                id: clip_id_value("audio-smooth"),
                path: "audio/three.wav".into(),
                source_sample_rate: 48_000,
                source_start_frame: 0,
                source_end_frame: 24_000,
                duration_frames: 24_000,
                duration_sample_rate: 48_000,
                start_tick: 1920,
                fade_in_frames: 32,
                fade_out_frames: 64,
                fade_shape: GraphFadeShape::Smooth,
                gain_db: 2.0,
                pan: -0.5,
                take_variant: GraphTakeVariant::Raw,
                loop_enabled: false,
                muted: false,
            },
        ];
        let mut audio = shared(
            GraphTrackKind::Audio,
            true,
            Some(GraphAudioInput { channel_index: 2 }),
            None,
            None,
            None,
            audio_clips,
        );
        audio.id = track_id_value("track-audio");
        audio.midi_clips.clear();
        audio.instrument = None;
        audio.effects.clear();
        let mut internal = shared(
            GraphTrackKind::Instrument,
            false,
            None,
            Some("midi-device"),
            Some(16),
            Some(GraphInstrument::Internal {
                id: device_id_value("instrument-internal"),
                definition_json: "{\"schemaVersion\":1}".into(),
                definition_base_dir: "instruments/builtin/preset".into(),
                midi: Default::default(),
            }),
            Vec::new(),
        );
        internal.id = track_id_value("track-internal");
        internal.effects.clear();
        internal.midi_clips[0].events[0].kind = GraphMidiEventKind::PitchBend;
        let mut vst = shared(
            GraphTrackKind::Instrument,
            false,
            None,
            None,
            None,
            Some(GraphInstrument::Vst3 {
                id: device_id_value("instrument-vst"),
                path: "plugins/instrument.vst3".into(),
                plugin_identifier: Some("VST3-Instrument-1".into()),
                state: state(None, false),
                midi: Default::default(),
                plays_own_score: false,
            }),
            Vec::new(),
        );
        vst.id = track_id_value("track-vst");
        vst.midi_clips[0].events[0].kind = GraphMidiEventKind::ChannelPressure;
        vst.midi_clips[0].events.push(GraphMidiEvent {
            kind: GraphMidiEventKind::ControlChange,
            tick: 200,
            channel: 1,
            data1: 7,
            data2: 64,
        });
        vst.midi_clips[0].instrument_control_events = vec![
            riffra_core::InstrumentControlEvent {
                id: "control-keyswitch".into(),
                tick: riffra_core::TimelineTick(0),
                source_order: 0,
                kind: riffra_core::InstrumentControlEventKind::KeySwitch {
                    note: 26,
                    mode: riffra_core::KeySwitchMode::Latch,
                    down: true,
                },
            },
            riffra_core::InstrumentControlEvent {
                id: "control-cc".into(),
                tick: riffra_core::TimelineTick(0),
                source_order: 1,
                kind: riffra_core::InstrumentControlEventKind::ControlChange {
                    number: 11,
                    value: 96,
                },
            },
        ];
        audio.output_bus_id = Some("bus:group".into());
        let mixer = GraphMixer {
            master_effects: vec![GraphEffectDevice::Vst3 {
                id: device_id_value("device:master"),
                path: "fx.vst3".into(),
                plugin_identifier: None,
                state: state(Some("runtime-state/blobs/master.vststate"), false),
            }],
            buses: vec![
                GraphMixBus {
                    id: "bus:group".into(),
                    kind: riffra_core::MixBusKind::Group,
                    gain_db: -2.0,
                    pan: 0.0,
                    pan_law: riffra_core::PanLaw::UnityCenterStereo,
                    muted: false,
                    solo: false,
                    effects: Vec::new(),
                },
                GraphMixBus {
                    id: "bus:return".into(),
                    kind: riffra_core::MixBusKind::Return,
                    gain_db: 0.0,
                    pan: 0.0,
                    pan_law: riffra_core::PanLaw::UnityCenterStereo,
                    muted: false,
                    solo: false,
                    effects: vec![GraphEffectDevice::Vst3 {
                        id: device_id_value("device:return"),
                        path: "fx.vst3".into(),
                        plugin_identifier: None,
                        state: state(None, true),
                    }],
                },
            ],
            sends: vec![riffra_core::Send {
                id: "send:audio".try_into().unwrap(),
                track_id: audio.id.clone(),
                return_bus_id: "bus:return".into(),
                level_db: -9.0,
                position: riffra_core::SendPosition::PreFader,
                enabled: true,
            }],
            sidechain_sends: vec![riffra_core::SidechainSend {
                id: "sidechain:return".try_into().unwrap(),
                source_track_id: audio.id.clone(),
                target_device_id: "device:return".try_into().unwrap(),
                level_db: -12.0,
                position: riffra_core::SendPosition::PostFader,
                enabled: true,
            }],
        };
        TimelineSnapshot {
            project_id: "project-full".into(),
            revision: 23,
            graph: ExecutionGraph {
                automation: vec![
                    GraphAutomationLane {
                        target: riffra_core::AutomationTarget::TrackMix {
                            track_id: audio.id.clone(),
                            parameter: riffra_core::TrackMixParameter::Volume,
                        },
                        interpolation: riffra_core::AutomationInterpolation::Linear,
                        points: vec![GraphAutomationPoint {
                            tick: 0,
                            value: -6.0,
                        }],
                    },
                    GraphAutomationLane {
                        target: riffra_core::AutomationTarget::TrackMix {
                            track_id: audio.id.clone(),
                            parameter: riffra_core::TrackMixParameter::Pan,
                        },
                        interpolation: riffra_core::AutomationInterpolation::Step,
                        points: vec![GraphAutomationPoint {
                            tick: 0,
                            value: 0.25,
                        }],
                    },
                    GraphAutomationLane {
                        target: riffra_core::AutomationTarget::SidechainSendLevel {
                            sidechain_send_id: "sidechain:return".try_into().unwrap(),
                        },
                        interpolation: riffra_core::AutomationInterpolation::Linear,
                        points: vec![GraphAutomationPoint {
                            tick: 480,
                            value: -6.5,
                        }],
                    },
                ],
                mixer,
                mixdown: crate::execution::GraphMixdown::default(),
                timebase: GraphTimebase {
                    ppq: 960,
                    tempo_changes: vec![riffra_core::TempoChange {
                        tick: 0,
                        bpm: 123.5,
                    }],
                    time_signature_changes: vec![riffra_core::TimeSignatureChange {
                        tick: 0,
                        numerator: 7,
                        denominator: 8,
                    }],
                },
                loop_range: GraphLoopRange {
                    enabled: true,
                    start_tick: 120,
                    end_tick: 3_840,
                },
                punch_range: Some(GraphTickRange {
                    start_tick: 240,
                    end_tick: 1_920,
                }),
                metronome_enabled: true,
                metronome_sound: riffra_core::MetronomeSound::Wood,
                master_gain_db: -6.0,
                tracks: vec![audio, internal, vst],
            },
        }
    }

    fn minimal_snapshot() -> TimelineSnapshot {
        TimelineSnapshot {
            project_id: "project-minimal".into(),
            revision: 0,
            graph: ExecutionGraph {
                automation: Vec::new(),
                mixer: GraphMixer::default(),
                mixdown: crate::execution::GraphMixdown::default(),
                timebase: GraphTimebase {
                    ppq: 960,
                    tempo_changes: vec![riffra_core::TempoChange {
                        tick: 0,
                        bpm: 120.0,
                    }],
                    time_signature_changes: vec![riffra_core::TimeSignatureChange {
                        tick: 0,
                        numerator: 4,
                        denominator: 4,
                    }],
                },
                loop_range: GraphLoopRange {
                    enabled: false,
                    start_tick: 0,
                    end_tick: 0,
                },
                punch_range: None,
                metronome_enabled: false,
                metronome_sound: riffra_core::MetronomeSound::Beep,
                master_gain_db: 0.0,
                tracks: Vec::new(),
            },
        }
    }

    fn fixture_values() -> Vec<(&'static str, String)> {
        let minimal = minimal_snapshot();
        let full = full_snapshot();
        let graph = full.graph.clone();
        vec![
            (
                "timeline-snapshot-minimal.json",
                serde_json::to_string_pretty(&minimal).unwrap(),
            ),
            (
                "timeline-snapshot-full.json",
                serde_json::to_string_pretty(&full).unwrap(),
            ),
            (
                "offline-render-request.json",
                serde_json::to_string_pretty(&OfflineRenderRequest {
                    include_end_events: false,
                    tail_seconds: 0.0,
                    graph: graph.clone(),
                    output: OfflineRenderOutput::Mixdown {
                        destination: "renders/song.wav".into(),
                    },
                    process_start_tick: 480,
                    start_tick: 960,
                    end_tick: 7_680,
                    sample_rate: 48_000,
                    block_size: 512,
                    normalize: true,
                    render_mode: riffra_core::RenderMode::Realtime,
                })
                .unwrap(),
            ),
            (
                "offline-capture-request.json",
                serde_json::to_string_pretty(&OfflineRenderRequest {
                    include_end_events: false,
                    tail_seconds: 0.0,
                    graph,
                    output: OfflineRenderOutput::Capture {
                        outputs: vec![
                            OfflineCaptureOutput {
                                target: riffra_api::params::CaptureTarget::Track {
                                    id: "track-audio".try_into().unwrap(),
                                },
                                destination: "renders/track.wav".into(),
                            },
                            OfflineCaptureOutput {
                                target: riffra_api::params::CaptureTarget::Bus {
                                    id: "bus:group".into(),
                                },
                                destination: "renders/bus.wav".into(),
                            },
                            OfflineCaptureOutput {
                                target: riffra_api::params::CaptureTarget::Master,
                                destination: "renders/master.wav".into(),
                            },
                            OfflineCaptureOutput {
                                target: riffra_api::params::CaptureTarget::TrackSource {
                                    id: "track-audio".try_into().unwrap(),
                                },
                                destination: "renders/track-source.wav".into(),
                            },
                            OfflineCaptureOutput {
                                target: riffra_api::params::CaptureTarget::EffectInput {
                                    device_id: "device-compressor".try_into().unwrap(),
                                },
                                destination: "renders/compressor-input.wav".into(),
                            },
                            OfflineCaptureOutput {
                                target: riffra_api::params::CaptureTarget::EffectOutput {
                                    device_id: "device-compressor".try_into().unwrap(),
                                },
                                destination: "renders/compressor-output.wav".into(),
                            },
                        ],
                        gain_reductions: vec![OfflineGainReductionOutput {
                            device_id: "device-compressor".try_into().unwrap(),
                            destination: "renders/compressor.json".into(),
                        }],
                    },
                    process_start_tick: 0,
                    start_tick: 0,
                    end_tick: 7_680,
                    sample_rate: 48_000,
                    block_size: 512,
                    normalize: false,
                    render_mode: riffra_core::RenderMode::Offline,
                })
                .unwrap(),
            ),
            (
                "plugin-state.json",
                serde_json::to_string_pretty(&state(
                    Some("runtime-state/blobs/opaque.vststate"),
                    true,
                ))
                .unwrap(),
            ),
        ]
    }

    #[test]
    fn contract_fixtures_are_current() {
        let root = fixture_dir();
        let update = std::env::var("RIFFRA_UPDATE_CONTRACT_FIXTURES").as_deref() == Ok("1");
        if update {
            fs::create_dir_all(&root).unwrap();
        }
        for (name, expected) in fixture_values() {
            let path = root.join(name);
            if update {
                fs::write(path, &expected).unwrap();
            } else {
                let actual = fs::read_to_string(&path).unwrap_or_else(|error| {
                    panic!(
                        "contract fixture {} is missing or unreadable: {error}",
                        path.display()
                    )
                });
                assert_eq!(
                    serde_json::from_str::<serde_json::Value>(&actual).unwrap(),
                    serde_json::from_str::<serde_json::Value>(&expected).unwrap(),
                    "contract fixture {} is stale",
                    path.display()
                );
            }
        }
    }
}
