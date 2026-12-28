//! Params of commands that require a live Host runtime.

use riffra_core::{
    AudioTakeVariant, ClipId, DeviceId, MusicalPosition, RecordingSessionId, SendId,
    SidechainSendId, TakeId, TrackId,
};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Audio preference input shared by shell adapters and the Host workflow.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AudioDriverConfig {
    /// Native driver name.
    pub driver: String,
    /// Optional input device name.
    pub input_device: Option<String>,
    /// Input channel index.
    pub input_channel: u32,
    /// Optional output device name.
    pub output_device: Option<String>,
    /// Requested sample rate.
    pub sample_rate: Option<u32>,
    /// Requested buffer size.
    pub buffer_size: Option<u32>,
}

/// The timeline span of an offline render.
#[derive(Clone, Debug, Default, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum RenderRange {
    #[default]
    EntireArrangement,
    LoopRange,
    TimeSelection {
        start: MusicalPosition,
        end: MusicalPosition,
    },
    Section {
        name: String,
        /// One-based position among Score regions with the same name.
        occurrence: u32,
    },
}

/// Range, normalization, Track selection, and pacing of an offline render.
#[derive(Clone, Debug, Default, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct RenderOptions {
    #[serde(default)]
    pub range: RenderRange,
    #[serde(default)]
    pub normalize: bool,
    pub track_id: Option<TrackId>,
    /// Pacing for this job; overrides the Project's Mixdown settings when present.
    #[serde(default)]
    pub render_mode: Option<riffra_core::RenderMode>,
    /// Absolute path for a completed WAV copy outside Riffra's render store; missing parent
    /// directories are created.
    pub output_path: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SeekParams {
    pub tick: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MasterGainParams {
    pub gain_db: f64,
}

/// Previews a Track mix without persisting it; at least one value is required.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct ChannelMixParams {
    pub owner: riffra_core::EffectOwner,
    pub gain_db: Option<f64>,
    pub pan: Option<f64>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct AutomationPreviewParams {
    pub target: riffra_core::AutomationTarget,
    pub value: Option<f64>,
    pub preview_token: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MuteParams {
    pub muted: bool,
}

/// Sends raw MIDI bytes to a Track's instrument.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MidiSendParams {
    pub track_id: TrackId,
    pub bytes: Vec<u8>,
}

/// Routes live MIDI input to a Track; `null` clears the target.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct LiveMidiTargetParams {
    pub track_id: Option<TrackId>,
}

/// Scans a VST3 folder; defaults to the platform plugin folder.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct PluginScanParams {
    pub path: Option<String>,
}

/// Marks a catalog plugin as synthesizing in wall-clock time, or clears the mark.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct PluginRealtimeParams {
    /// Plugin ID from the DataRoot catalog.
    pub plugin_id: String,
    /// Warm-up in seconds (0 to 60) before a render that loads the plugin; omit to render the
    /// plugin as fast as possible.
    pub warm_up_seconds: Option<f64>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PluginOwnScoreParams {
    /// Plugin ID from the DataRoot catalog.
    pub plugin_id: String,
    /// Whether the plugin sings from the score in its own state; Tracks hosting a marked plugin
    /// send it no MIDI clip notes.
    pub plays_own_score: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AudioProbeParams {
    /// Forces a fresh device probe instead of returning a cached result.
    #[serde(default)]
    pub refresh: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AudioChannelsProbeParams {
    pub driver: String,
    pub input_device: String,
    pub output_device: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AudioDiagnosticsParams {
    /// Includes projection and timeline details outside the stable contract.
    #[serde(default)]
    pub debug: bool,
}

/// Previews an Asset through the live output.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct AssetPreviewParams {
    pub asset_id: String,
    #[serde(default)]
    pub start_ms: u64,
    pub end_ms: Option<u64>,
    #[serde(default)]
    pub looped: bool,
    #[serde(default = "unity_gain")]
    pub gain: f32,
}

fn unity_gain() -> f32 {
    1.0
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct RenderStartParams {
    pub options: Option<RenderOptions>,
    /// Render the song without the linked Score's changes when they cannot be reflected, and
    /// report the reason in the result's `warnings` instead of failing.
    #[serde(default)]
    pub allow_stale_score: bool,
}

/// Selects Tracks and a shared time range for one multi-stem render job.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct RenderStemsParams {
    /// Render every Track with at least one unmuted Clip.
    #[serde(default)]
    pub all_tracks: bool,
    /// Track IDs to render when `allTracks` is false.
    #[serde(default)]
    pub track_ids: Vec<TrackId>,
    /// Shared arrangement range for every stem.
    #[serde(default)]
    pub range: RenderRange,
    /// Absolute directory outside Riffra's render store for the completed WAVs and `render.json`;
    /// it is created when missing.
    pub output_directory: Option<String>,
    /// Render the song without the linked Score's changes when they cannot be reflected, and
    /// report the reason in the result's `warnings` instead of failing.
    #[serde(default)]
    pub allow_stale_score: bool,
}

/// Re-renders the mix, or a part of it, from a stems Render with level changes on some Tracks.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct RenderRemixParams {
    /// Stems Render (`render.stems`) whose WAVs stand in for the Tracks they were rendered from.
    #[schemars(length(min = 1))]
    pub render_id: String,
    /// Tracks of the stems Render to change; every other stem plays unchanged.
    #[serde(default)]
    pub tracks: Vec<RemixTrackChange>,
    /// Range of the current arrangement to render, inside the range of the stems. Defaults to
    /// everything the stems cover.
    pub range: Option<RenderRange>,
    /// Absolute path for a completed WAV copy outside Riffra's render store; missing parent
    /// directories are created.
    pub output_path: Option<String>,
    /// Render the song without the linked Score's changes when they cannot be reflected, and
    /// report the reason in the result's `warnings` instead of failing.
    #[serde(default)]
    pub allow_stale_score: bool,
}

/// A mix change applied on top of what a stem already contains.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct RemixTrackChange {
    #[schemars(length(min = 1))]
    pub track_id: TrackId,
    /// Gain in dB added to the Track gain the stem was rendered with. Defaults to 0.
    #[serde(default)]
    pub gain_db: f64,
    /// Balance from -1 (left) to 1 (right) applied to the stem, which already contains its own
    /// pan. Omit to keep the stem's pan.
    pub pan: Option<f64>,
}

/// A post-processing output observed during an offline render.
#[derive(
    Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Deserialize, Serialize, TS, schemars::JsonSchema,
)]
#[serde(
    deny_unknown_fields,
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[ts(rename_all_fields = "camelCase")]
pub enum CaptureTarget {
    /// Track output after its effects, fader, and pan.
    Track {
        #[schemars(length(min = 1))]
        id: TrackId,
    },
    /// Signal entering the Track's effect chain: its instrument or Clips.
    TrackSource {
        #[schemars(length(min = 1))]
        id: TrackId,
    },
    Bus {
        #[schemars(length(min = 1))]
        id: String,
    },
    Master,
    /// Main input one effect receives.
    EffectInput {
        #[schemars(length(min = 1))]
        device_id: DeviceId,
    },
    /// Output of one effect, before the owning channel's fader.
    EffectOutput {
        #[schemars(length(min = 1))]
        device_id: DeviceId,
    },
}

/// Captures selected outputs from one canonical arrangement render.
#[derive(Clone, Debug, Default, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct RenderCaptureParams {
    /// Individual outputs to capture.
    #[serde(default)]
    pub targets: Vec<CaptureTarget>,
    /// Adds every Track output in arrangement order.
    #[serde(default)]
    pub all_tracks: bool,
    /// Adds every Group and Return output in mixer order.
    #[serde(default)]
    pub all_buses: bool,
    /// Native effects whose gain reduction is recorded beside the WAVs.
    #[serde(default)]
    pub gain_reduction: Vec<DeviceId>,
    /// Records every processed native effect that reports gain reduction.
    #[serde(default)]
    pub all_gain_reductions: bool,
    #[serde(default)]
    pub range: RenderRange,
    /// Absolute directory outside Riffra's render store for the completed files and `render.json`;
    /// it is created when missing.
    pub output_directory: Option<String>,
    /// Render the song without the linked Score's changes when they cannot be reflected, and
    /// report the reason in the result's `warnings` instead of failing.
    #[serde(default)]
    pub allow_stale_score: bool,
}

/// One audio stream stored in a managed Render.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(
    deny_unknown_fields,
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[ts(rename_all_fields = "camelCase")]
pub enum LevelSource {
    Track {
        #[schemars(length(min = 1))]
        id: TrackId,
    },
    TrackSource {
        #[schemars(length(min = 1))]
        id: TrackId,
    },
    Bus {
        #[schemars(length(min = 1))]
        id: String,
    },
    Master,
    EffectInput {
        #[schemars(length(min = 1))]
        device_id: DeviceId,
    },
    EffectOutput {
        #[schemars(length(min = 1))]
        device_id: DeviceId,
    },
    Mixdown {
        rendered_track_id: Option<TrackId>,
    },
}

impl From<CaptureTarget> for LevelSource {
    fn from(target: CaptureTarget) -> Self {
        match target {
            CaptureTarget::Track { id } => Self::Track { id },
            CaptureTarget::TrackSource { id } => Self::TrackSource { id },
            CaptureTarget::Bus { id } => Self::Bus { id },
            CaptureTarget::Master => Self::Master,
            CaptureTarget::EffectInput { device_id } => Self::EffectInput { device_id },
            CaptureTarget::EffectOutput { device_id } => Self::EffectOutput { device_id },
        }
    }
}

/// Measures RMS and sample peak on a saved Render's musical grid.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct AnalysisLevelsParams {
    #[schemars(length(min = 1))]
    pub render_id: String,
    pub grid: riffra_core::MusicalDuration,
    pub start: Option<MusicalPosition>,
    pub end: Option<MusicalPosition>,
    pub source: Option<LevelSource>,
}

/// Copies a completed render to another path without creating a new render.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RenderExportParams {
    pub render_id: String,
    /// Absolute WAV path, or a directory for a stem or capture render; missing directories are
    /// created.
    pub output_path: String,
}

/// Removes one managed Render after every reference has been checked.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RenderDeleteParams {
    pub render_id: String,
}

/// Analyzes an Asset or a file; exactly one source is required.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct AnalysisParams {
    pub asset_id: Option<String>,
    pub path: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TakeIdParams {
    pub take_id: TakeId,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TakeActivateParams {
    pub session_id: RecordingSessionId,
    pub take_id: TakeId,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TakeVariantParams {
    pub clip_id: ClipId,
    pub variant: AudioTakeVariant,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TakeComparisonParams {
    pub variant: AudioTakeVariant,
}

/// Transient native effect parameters applied to the running instance.
///
/// Canonical state is changed only by effect.native.set.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct InternalEffectPreviewParams {
    pub owner: riffra_core::EffectOwner,
    pub device_id: DeviceId,
    /// Physical values in catalog index order.
    pub parameter_values: Vec<f64>,
}

/// Transient Send level; canonical state is changed only by send.update.
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SendLevelPreviewParams {
    pub send_id: SendId,
    pub level_db: f64,
}

/// Transient Sidechain Send level; canonical state is changed only by sidechain.update.
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SidechainSendLevelPreviewParams {
    pub sidechain_send_id: SidechainSendId,
    pub level_db: f64,
}

/// A half-open time range measured from the WAV start.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct MeasurementRange {
    pub name: Option<String>,
    pub start_seconds: f64,
    pub end_seconds: f64,
}

/// Measures either one managed Render or an ordered list of WAV paths.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct AnalysisMeasureParams {
    pub render_id: Option<String>,
    pub paths: Option<Vec<String>>,
    pub ranges: Vec<MeasurementRange>,
}
