//! Production data an exported `visual.json` holds beside the visual snapshot.

use super::AutomationValueUnit;
use riffra_core::{
    AutomationTarget, DeviceId, EffectOwner, InternalParamValue, MixBusKind, ParameterCurve,
    ParameterUnit, Send, SendPosition, SidechainSendId, TrackId, TrackKind,
};
use serde::Serialize;
use std::collections::BTreeMap;

/// How the Project produces its sound: routing, effects, and everything that moves over time.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProductionSnapshot {
    pub tracks: Vec<ProductionTrack>,
    pub buses: Vec<ProductionBus>,
    pub master: ProductionMaster,
    pub sends: Vec<Send>,
    pub sidechains: Vec<ProductionSidechain>,
    pub automation: Vec<ProductionAutomation>,
    /// Absent when the Project is not linked to a Score.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ducking: Option<Vec<ProductionDucking>>,
}

/// One Track, whether or not it sounds.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProductionTrack {
    pub id: TrackId,
    pub name: String,
    pub kind: TrackKind,
    /// The Bus the Track plays into, or `null` for the Master.
    pub output_bus_id: Option<String>,
    pub external_audio_source_track_ids: Vec<TrackId>,
    pub gain_db: f64,
    pub pan: f64,
    pub muted: bool,
    pub solo: bool,
    /// Controls the sounding Instrument receives.
    pub controls: Vec<ProductionControl>,
    pub effects: Vec<ProductionEffect>,
}

/// One Bus of the mixer.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProductionBus {
    pub id: String,
    pub name: String,
    pub kind: MixBusKind,
    pub gain_db: f64,
    pub pan: f64,
    pub muted: bool,
    pub solo: bool,
    pub effects: Vec<ProductionEffect>,
}

/// The Master channel.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProductionMaster {
    pub gain_db: f64,
    pub effects: Vec<ProductionEffect>,
}

/// A Sidechain Send and the channel that owns the effect it feeds.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProductionSidechain {
    pub id: SidechainSendId,
    pub source_track_id: TrackId,
    pub target_device_id: DeviceId,
    pub target_owner: EffectOwner,
    pub level_db: f64,
    pub position: SendPosition,
    pub enabled: bool,
}

/// One effect of a channel, in signal order.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProductionEffect {
    pub id: DeviceId,
    pub name: String,
    pub bypassed: bool,
    pub source: ProductionEffectSource,
}

/// The settings of one effect.
#[derive(Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ProductionEffectSource {
    Native {
        kind: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        mode: Option<&'static str>,
        /// Every parameter of the effect, in catalog order.
        parameters: Vec<ProductionParameter>,
    },
    Vst3 {
        /// The values the linked Score declares, as written there.
        #[serde(skip_serializing_if = "BTreeMap::is_empty")]
        score_parameters: BTreeMap<String, serde_json::Value>,
    },
}

/// One parameter of a native effect.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProductionParameter {
    pub id: &'static str,
    pub value: InternalParamValue,
    pub unit: ParameterUnit,
    /// How the control position maps to the physical value.
    pub curve: ParameterCurve,
    /// The range of a numeric parameter.
    #[serde(flatten)]
    pub range: Option<ProductionParameterRange>,
}

/// Inclusive physical range of a numeric parameter.
#[derive(Serialize)]
pub struct ProductionParameterRange {
    pub minimum: f64,
    pub maximum: f64,
}

/// How a consumer connects two adjacent points.
///
/// The later of two points at the same time takes effect.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ProductionInterpolation {
    Step,
    Linear,
    /// `v0 * (v1 / v0)^x`.
    Log2,
    /// A straight line in amplitude between two dB values.
    Amplitude,
}

/// A value at a time in seconds from the start of the song.
#[derive(Debug, PartialEq, Serialize)]
pub struct ProductionPoint<T> {
    pub t: f64,
    pub value: T,
}

/// One control of an Instrument over the song.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProductionControl {
    #[serde(flatten)]
    pub kind: ProductionControlKind,
    /// MIDI channel of a VST3 Instrument; internal Instruments do not tell channels apart.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<u8>,
    /// The value before the first point, when it does not depend on the plugin.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub initial: Option<f32>,
    pub interpolation: ProductionInterpolation,
    pub points: Vec<ProductionPoint<f32>>,
}

/// What one control drives.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ProductionControlKind {
    PitchBend,
    ModWheel,
    Aftertouch,
    Parameter { parameter: String },
    ControlChange { number: u8 },
}

/// One automation lane.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProductionAutomation {
    pub target: AutomationTarget,
    pub unit: ProductionUnit,
    pub interpolation: ProductionInterpolation,
    pub points: Vec<ProductionPoint<InternalParamValue>>,
}

/// Unit of an automation lane: physical for native effects, the lane's own otherwise.
#[derive(Serialize)]
#[serde(untagged)]
pub enum ProductionUnit {
    Lane(AutomationValueUnit),
    Parameter(ParameterUnit),
}

/// One Track the Score ducks under the notes of another.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProductionDucking {
    pub source_track_id: TrackId,
    /// The note that triggers the dips, or `null` when every note of the source does.
    pub source_note: Option<u8>,
    pub target_track_id: TrackId,
    pub dips: Vec<ProductionDip>,
}

/// One dip, from the trigger to the end of its recovery.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProductionDip {
    pub start_sec: f64,
    pub end_sec: f64,
    pub depth_db: f64,
}
