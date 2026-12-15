use riffra_core::{ClipId, DeviceId, TrackId};
use serde::Serialize;
/// A complete versioned timeline snapshot sent to the native audio engine.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TimelineSnapshot {
    pub(crate) project_id: String,
    /// Arrangement revision used for diagnostics and transport display.
    pub(crate) revision: u64,
    pub(crate) graph: ExecutionGraph,
}

/// Executable timeline state shared by live playback and offline rendering.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExecutionGraph {
    pub(crate) mixdown: GraphMixdown,
    #[schemars(with = "crate::audio::wire::schema::TimebaseSchema")]
    pub(crate) timebase: GraphTimebase,
    pub(crate) loop_range: GraphLoopRange,
    #[schemars(with = "crate::audio::wire::schema::RequiredNullable<GraphTickRange>")]
    pub(crate) punch_range: Option<GraphTickRange>,
    pub(crate) metronome_enabled: bool,
    pub(crate) metronome_sound: riffra_core::MetronomeSound,
    pub(crate) master_gain_db: f64,
    pub(crate) tracks: Vec<GraphTrack>,
    pub(crate) mixer: GraphMixer,
    pub(crate) automation: Vec<GraphAutomationLane>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphMixer {
    pub(crate) master_effects: Vec<GraphEffectDevice>,
    pub(crate) buses: Vec<GraphMixBus>,
    #[schemars(with = "Vec<crate::audio::wire::schema::SendSchema>")]
    pub(crate) sends: Vec<riffra_core::Send>,
    #[schemars(with = "Vec<crate::audio::wire::schema::SidechainSendSchema>")]
    pub(crate) sidechain_sends: Vec<riffra_core::SidechainSend>,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphMixBus {
    pub(crate) id: String,
    pub(crate) kind: riffra_core::MixBusKind,
    pub(crate) gain_db: f64,
    pub(crate) pan: f64,
    pub(crate) pan_law: riffra_core::PanLaw,
    pub(crate) muted: bool,
    pub(crate) solo: bool,
    pub(crate) effects: Vec<GraphEffectDevice>,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphMixdown {
    pub(crate) musical_end_tick: u64,
    pub(crate) tail_seconds: f64,
    pub(crate) fade_out_seconds: f64,
    pub(crate) plugin_warm_up_seconds: f64,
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

pub(crate) type GraphTimebase = riffra_core::ProjectTimebase;

/// Disabled loop ranges retain their endpoints for recording status.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphLoopRange {
    pub(crate) enabled: bool,
    pub(crate) start_tick: u64,
    pub(crate) end_tick: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphTickRange {
    pub(crate) start_tick: u64,
    pub(crate) end_tick: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphTrack {
    pub(crate) id: TrackId,
    pub(crate) kind: GraphTrackKind,
    pub(crate) gain_db: f64,
    pub(crate) pan: f64,
    pub(crate) pan_law: riffra_core::PanLaw,
    pub(crate) external_audio_source_track_ids: Vec<TrackId>,
    #[schemars(with = "crate::audio::wire::schema::RequiredNullable<String>")]
    pub(crate) output_bus_id: Option<String>,
    pub(crate) muted: bool,
    pub(crate) solo: bool,
    pub(crate) armed: bool,
    /// Whether the physical audio input is monitored through the Track.
    pub(crate) monitor_input: bool,
    #[schemars(with = "crate::audio::wire::schema::RequiredNullable<GraphAudioInput>")]
    pub(crate) audio_input: Option<GraphAudioInput>,
    pub(crate) midi_input: GraphMidiInput,
    pub(crate) effects: Vec<GraphEffectDevice>,
    #[schemars(with = "crate::audio::wire::schema::RequiredNullable<GraphInstrument>")]
    pub(crate) instrument: Option<GraphInstrument>,
    pub(crate) audio_clips: Vec<GraphAudioClip>,
    pub(crate) midi_clips: Vec<GraphMidiClip>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub(crate) enum GraphTrackKind {
    Audio,
    Instrument,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphAudioInput {
    pub(crate) channel_index: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphMidiInput {
    #[schemars(with = "crate::audio::wire::schema::RequiredNullable<String>")]
    pub(crate) device_id: Option<String>,
    #[schemars(with = "crate::audio::wire::schema::RequiredNullable<u8>")]
    pub(crate) channel: Option<u8>,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphAutomationLane {
    pub(crate) target: riffra_core::AutomationTarget,
    pub(crate) interpolation: riffra_core::AutomationInterpolation,
    pub(crate) points: Vec<GraphAutomationPoint>,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphAutomationPoint {
    pub(crate) tick: u64,
    pub(crate) value: f64,
}

/// One effect device of a channel chain in execution order.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum GraphEffectDevice {
    Vst3 {
        id: DeviceId,
        path: String,
        #[schemars(with = "crate::audio::wire::schema::RequiredNullable<String>")]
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
    pub(crate) fn id(&self) -> &str {
        match self {
            Self::Vst3 { id, .. } | Self::Internal { id, .. } => id.as_str(),
        }
    }

    /// Returns the identity of the implementation this device runs.
    ///
    /// A prepared chain is reusable while every device keeps its implementation
    /// identity: the plugin path of a VST3 device, or the catalog identity of a
    /// native effect.
    pub(crate) fn implementation(&self) -> String {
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
pub(crate) struct GraphPluginState {
    #[schemars(with = "crate::audio::wire::schema::RequiredNullable<String>")]
    pub(crate) state_data: Option<String>,
    pub(crate) parameter_values: Vec<f32>,
    pub(crate) bypassed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum GraphInstrument {
    Vst3 {
        id: DeviceId,
        path: String,
        #[schemars(with = "crate::audio::wire::schema::RequiredNullable<String>")]
        plugin_identifier: Option<String>,
        state: GraphPluginState,
        #[schemars(with = "crate::audio::wire::schema::InstrumentMidiSettingsSchema")]
        midi: riffra_core::InstrumentMidiSettings,
        plays_own_score: bool,
    },
    Internal {
        id: DeviceId,
        definition_json: String,
        definition_base_dir: String,
        #[schemars(with = "crate::audio::wire::schema::InstrumentMidiSettingsSchema")]
        midi: riffra_core::InstrumentMidiSettings,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphAudioClip {
    pub(crate) id: ClipId,
    pub(crate) path: String,
    pub(crate) source_sample_rate: u32,
    pub(crate) source_start_frame: u64,
    pub(crate) source_end_frame: u64,
    pub(crate) duration_frames: u64,
    pub(crate) duration_sample_rate: u32,
    pub(crate) start_tick: u64,
    pub(crate) fade_in_frames: u64,
    pub(crate) fade_out_frames: u64,
    pub(crate) fade_shape: GraphFadeShape,
    pub(crate) gain_db: f64,
    pub(crate) pan: f64,
    pub(crate) take_variant: GraphTakeVariant,
    pub(crate) loop_enabled: bool,
    pub(crate) muted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub(crate) enum GraphFadeShape {
    Linear,
    EqualPower,
    Smooth,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub(crate) enum GraphTakeVariant {
    Raw,
    Processed,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphMidiClip {
    pub(crate) id: ClipId,
    pub(crate) start_tick: u64,
    pub(crate) duration_ticks: u64,
    pub(crate) loop_enabled: bool,
    pub(crate) muted: bool,
    pub(crate) notes: Vec<GraphMidiNote>,
    pub(crate) events: Vec<GraphMidiEvent>,
    pub(crate) instrument_control_events: Vec<riffra_core::InstrumentControlEvent>,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphMidiNote {
    pub(crate) start_tick: u64,
    pub(crate) duration_ticks: u64,
    pub(crate) note: u8,
    pub(crate) velocity: u8,
    pub(crate) channel: u8,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GraphMidiEvent {
    pub(crate) kind: GraphMidiEventKind,
    pub(crate) tick: u64,
    pub(crate) channel: u8,
    pub(crate) data1: u8,
    pub(crate) data2: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub(crate) enum GraphMidiEventKind {
    ControlChange,
    PitchBend,
    ChannelPressure,
}

/// One rig sent to the realtime sidecar.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RigProjection {
    pub(crate) rig_id: String,
    /// Projection revision assigned by the Host for editor state correlation.
    pub(crate) revision: u64,
    pub(crate) audio_input_channel: u32,
    pub(crate) gain_db: f64,
    pub(crate) effects: Vec<GraphEffectDevice>,
}

/// A request sent to the offline `riffra-render` process.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OfflineRenderRequest {
    pub(crate) include_end_events: bool,
    pub(crate) tail_seconds: f64,
    pub(crate) graph: ExecutionGraph,
    pub(crate) output: OfflineRenderOutput,
    pub(crate) start_tick: u64,
    pub(crate) end_tick: u64,
    pub(crate) sample_rate: u32,
    pub(crate) block_size: u32,
    pub(crate) normalize: bool,
    pub(crate) render_mode: riffra_core::RenderMode,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum OfflineRenderOutput {
    Mixdown { destination: String },
    Stems { outputs: Vec<OfflineStemOutput> },
    Capture { outputs: Vec<OfflineCaptureOutput> },
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OfflineStemOutput {
    pub(crate) track_id: TrackId,
    pub(crate) destination: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OfflineCaptureOutput {
    pub(crate) target: crate::api::params::CaptureTarget,
    pub(crate) destination: String,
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

    fn state(state_data: Option<&str>, bypassed: bool) -> GraphPluginState {
        GraphPluginState {
            state_data: state_data.map(str::to_owned),
            parameter_values: vec![0.25, 0.75],
            bypassed,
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
                        state: state(Some("opaque-state"), false),
                    },
                    GraphEffectDevice::Internal {
                        id: device_id_value("fx-native"),
                        effect_type: riffra_core::InternalEffectType::Compressor(
                            riffra_core::CompressorMode::Clean,
                        ),
                        bypassed: true,
                        parameter_values: vec![
                            0.0, -18.0, 2.0, 10.0, 100.0, 6.0, 20.0, 0.0, 100.0, 0.0,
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
                state: state(Some("master-state"), false),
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
                    start_tick: 0,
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
                                target: crate::api::params::CaptureTarget::Track {
                                    id: "track-audio".try_into().unwrap(),
                                },
                                destination: "renders/track.wav".into(),
                            },
                            OfflineCaptureOutput {
                                target: crate::api::params::CaptureTarget::Bus {
                                    id: "bus:group".into(),
                                },
                                destination: "renders/bus.wav".into(),
                            },
                            OfflineCaptureOutput {
                                target: crate::api::params::CaptureTarget::Master,
                                destination: "renders/master.wav".into(),
                            },
                        ],
                    },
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
                serde_json::to_string_pretty(&state(Some("opaque-state"), true)).unwrap(),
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
