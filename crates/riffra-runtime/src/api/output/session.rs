//! Canonical session results.

use crate::score_yaml::locate::{ScoreLocation, ScorePosition};
use riffra_core::application::{CreatedEntityIds, CreatedEntityKind};
use riffra_core::{
    AudioInputRoute, BusWork, CanonicalState, Change, ChangeGroup, CreativeSession, DeviceId,
    EffectDevice, InstrumentMidiSettings, InstrumentMidiWarning, LoudnessMastering, MidiInputRoute,
    MixBus, MixBusKind, MixdownSettings, Mixer, MonitoringState, MusicalDuration, MusicalPitch,
    MusicalPosition, PanLaw, RenderConditions, RevisionMeta, Send, SidechainSend, Track, TrackId,
    TrackInstrument, TrackInstrumentSource, TrackKind, TrackWork, WorkState,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use ts_rs::TS;

/// The revisions on a Project's line, as `history.list` returns them.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct HistoryList {
    /// Revisions on the line, oldest first.
    pub entries: Vec<riffra_core::RevisionMeta>,
    /// Revision the Project is at.
    pub head: riffra_core::RevisionNumber,
    /// Revision whose Score body matches the linked Score file.
    pub score_base: Option<riffra_core::RevisionMeta>,
}

/// The changes between two revisions, as `history.diff` returns them.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct HistoryDiff {
    /// Revision compared from.
    pub from: RevisionMeta,
    /// Revision compared to.
    pub to: RevisionMeta,
    /// PPQ of every tick in this diff; it is the PPQ of the `to` revision.
    pub ppq: u32,
    /// Every change, with where it was written in the Score.
    pub changes: Vec<LocatedChange>,
    /// The changes arranged into the rows a list shows.
    pub groups: Vec<ChangeGroup>,
}

impl HistoryDiff {
    /// Compares two revisions of one Project and places every change in the
    /// Score of the `to` revision.
    pub(crate) fn between(
        from: RevisionMeta,
        from_session: &CreativeSession,
        to: RevisionMeta,
        to_session: &CreativeSession,
    ) -> Result<Self, String> {
        let diff =
            riffra_core::diff_songs(from_session, to_session).map_err(|error| error.to_string())?;
        let changes = crate::score_yaml::locate::locate_changes(
            from_session,
            from.origin,
            to_session,
            &diff,
        )?
        .into_iter()
        .zip(diff.changes)
        .map(|((position, location), change)| LocatedChange {
            change,
            position,
            location,
        })
        .collect();
        Ok(Self {
            from,
            to,
            ppq: diff.ppq,
            changes,
            groups: diff.groups,
        })
    }

    /// Compares a Score rebuild of `previous` with the revision it produced,
    /// when `previous` held changes the Score file did not have.
    pub(crate) fn residual(
        previous: &CanonicalState,
        rebuilt: &CanonicalState,
    ) -> Result<Option<Self>, String> {
        if !previous.history.unreflected {
            return Ok(None);
        }
        Self::between(
            previous.history.head.clone(),
            &previous.session,
            rebuilt.history.head.clone(),
            &rebuilt.session,
        )
        .map(Some)
    }
}

/// One change of `history.diff`, placed in the Score.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
pub struct LocatedChange {
    /// What changed and in which range.
    #[serde(flatten)]
    pub change: Change,
    /// Position of the change in the Score form of the `to` revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub position: Option<ScorePosition>,
    /// Token of the `from` revision's Score body that wrote the removed or
    /// modified note.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub location: Option<ScoreLocation>,
}

/// The song and the work state of a Project, as `session.get` returns them.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SessionView {
    pub session: CreativeSession,
    pub work: WorkState,
}

/// The mixdown settings `render.settings.get` returns: the song's master
/// envelope together with the render's execution conditions.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MixdownView {
    pub musical_end_tick: u64,
    pub tail_seconds: f64,
    pub fade_out_seconds: f64,
    pub mastering: Option<LoudnessMastering>,
    pub sample_rate: Option<u32>,
    pub block_size: Option<u32>,
}

impl MixdownView {
    pub(crate) fn new(mixdown: &MixdownSettings, render: &RenderConditions) -> Self {
        Self {
            musical_end_tick: mixdown.musical_end_tick,
            tail_seconds: render.tail_seconds,
            fade_out_seconds: mixdown.fade_out_seconds,
            mastering: mixdown.mastering.clone(),
            sample_rate: render.sample_rate,
            block_size: render.block_size,
        }
    }
}

/// A mixing channel together with its mute and solo.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MixBusView {
    pub id: String,
    pub name: String,
    pub kind: MixBusKind,
    pub gain_db: f64,
    pub pan: f64,
    pub pan_law: PanLaw,
    pub muted: bool,
    pub solo: bool,
    pub effects: Vec<EffectDevice>,
}

impl MixBusView {
    pub(crate) fn new(bus: &MixBus, work: BusWork) -> Self {
        Self {
            id: bus.id.clone(),
            name: bus.name.clone(),
            kind: bus.kind,
            gain_db: bus.gain_db,
            pan: bus.pan,
            pan_law: bus.pan_law,
            muted: work.muted,
            solo: work.solo,
            effects: bus.effects.clone(),
        }
    }
}

/// The mixer with the mute and solo of each Bus.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MixerView {
    pub master_effects: Vec<EffectDevice>,
    pub buses: Vec<MixBusView>,
    pub sends: Vec<Send>,
    pub sidechain_sends: Vec<SidechainSend>,
}

impl MixerView {
    pub(crate) fn new(mixer: &Mixer, work: &WorkState) -> Self {
        Self {
            master_effects: mixer.master_effects.clone(),
            buses: mix_bus_views(&mixer.buses, work),
            sends: mixer.sends.clone(),
            sidechain_sends: mixer.sidechain_sends.clone(),
        }
    }
}

pub(crate) fn mix_bus_views(buses: &[MixBus], work: &WorkState) -> Vec<MixBusView> {
    buses
        .iter()
        .map(|bus| MixBusView::new(bus, work.bus(&bus.id)))
        .collect()
}

/// Scheduled canonical control values at musical grid positions.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AutomationEvaluation {
    pub target: riffra_core::AutomationTarget,
    pub unit: AutomationValueUnit,
    pub sample_rate: u32,
    pub interpolation: AutomationEvaluationInterpolation,
    pub points: Vec<AutomationEvaluationPoint>,
}

/// Unit of a scheduled control value.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "lowercase")]
pub enum AutomationValueUnit {
    Db,
    Pan,
    Normalized,
}

/// Interpolation applied to the scheduled values.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum AutomationEvaluationInterpolation {
    Static,
    Step,
    Linear,
    LinearAmplitude {
        #[serde(rename = "durationSeconds")]
        duration_seconds: f64,
    },
}

/// One scheduled value at an absolute musical and sample position.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AutomationEvaluationPoint {
    pub position: MusicalPosition,
    pub tick: u64,
    pub sample: u64,
    pub value: f64,
}

/// Result of a canonical Arrangement mutation and its best-effort runtime
/// projection.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ArrangementMutationResult {
    pub canonical: CanonicalState,
    pub projection: ArrangementProjectionOutcome,
    pub created_entity_ids: CreatedEntityIds,
}

/// Outcome of projecting a committed Arrangement mutation into the native
/// runtime.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum ArrangementProjectionOutcome {
    NotRequired,
    Queued,
    Failed { message: String },
}

/// Lightweight Track projection used by `track.list`.
///
/// Device parameter arrays are intentionally omitted. The complete device
/// state remains available through the canonical `session.get` response.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TrackSummary {
    pub pan_law: riffra_core::PanLaw,
    pub external_audio_source_track_ids: Vec<TrackId>,
    pub id: TrackId,
    pub name: String,
    pub kind: TrackKind,
    pub gain_db: f64,
    pub pan: f64,
    pub muted: bool,
    pub solo: bool,
    pub armed: bool,
    pub monitoring: MonitoringState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub audio_input: Option<AudioInputRoute>,
    pub midi_input: MidiInputRoute,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub instrument: Option<TrackInstrumentSummary>,
    pub effects: Vec<TrackEffectSummary>,
}

/// Instrument MIDI configuration and notes that currently exceed it.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct InstrumentMidiInspection {
    pub track_id: TrackId,
    pub instrument_id: Option<DeviceId>,
    pub settings: InstrumentMidiSettings,
    pub warnings: Vec<InstrumentMidiWarning>,
}

/// Effect metadata included in a lightweight Track projection.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TrackEffectSummary {
    pub id: DeviceId,
    pub name: String,
    pub bypassed: bool,
    pub source: TrackEffectSummarySource,
}

/// Effect implementation metadata included in a Track summary.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[ts(rename_all_fields = "camelCase")]
pub enum TrackEffectSummarySource {
    /// A native effect and the physical values it overrides.
    Internal {
        effect_type: riffra_core::InternalEffectType,
        params: BTreeMap<String, riffra_core::InternalParamValue>,
    },
    /// An external VST3 effect and its persisted plugin state.
    Vst3 {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        state_data: Option<String>,
        disabled_placeholder: bool,
    },
}

/// Instrument metadata included in a lightweight Track projection.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TrackInstrumentSummary {
    pub id: DeviceId,
    pub name: String,
    pub bypassed: bool,
    pub source: TrackInstrumentSummarySource,
    pub midi: InstrumentMidiSettings,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub preset_id: Option<String>,
}

/// Instrument implementation family included in a Track summary.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "lowercase")]
pub enum TrackInstrumentSummarySource {
    Internal,
    Vst3,
}

impl TrackSummary {
    pub(crate) fn from_track(track: &Track, work: TrackWork) -> Self {
        Self {
            id: track.id.clone(),
            pan_law: track.pan_law,
            external_audio_source_track_ids: track.external_audio_source_track_ids.clone(),
            name: track.name.clone(),
            kind: track.kind,
            gain_db: track.gain_db,
            pan: track.pan,
            muted: work.muted,
            solo: work.solo,
            armed: work.armed,
            monitoring: work.monitoring,
            color: work.color,
            audio_input: work.audio_input,
            midi_input: work.midi_input,
            instrument: track
                .instrument
                .as_ref()
                .map(TrackInstrumentSummary::from_instrument),
            effects: track
                .effects
                .iter()
                .map(TrackEffectSummary::from_device)
                .collect(),
        }
    }
}

impl TrackEffectSummary {
    fn from_device(device: &EffectDevice) -> Self {
        Self {
            id: device.id.clone(),
            name: device.name.clone(),
            bypassed: device.bypassed,
            source: match &device.source {
                riffra_core::EffectDeviceSource::Internal(effect) => {
                    TrackEffectSummarySource::Internal {
                        effect_type: effect.effect_type,
                        params: effect.params.clone(),
                    }
                }
                riffra_core::EffectDeviceSource::Vst3(plugin) => TrackEffectSummarySource::Vst3 {
                    path: plugin.path.clone(),
                    state_data: plugin.state_data.as_deref().map(str::to_owned),
                    disabled_placeholder: plugin.disabled_placeholder,
                },
            },
        }
    }
}

impl TrackInstrumentSummary {
    fn from_instrument(instrument: &TrackInstrument) -> Self {
        Self {
            id: instrument.id.clone(),
            name: instrument.name.clone(),
            bypassed: instrument.bypassed,
            source: match &instrument.source {
                TrackInstrumentSource::Internal { .. } => TrackInstrumentSummarySource::Internal,
                TrackInstrumentSource::Vst3(_) => TrackInstrumentSummarySource::Vst3,
            },
            midi: instrument.midi.clone(),
            preset_id: instrument.built_in_preset_id().map(str::to_owned),
        }
    }
}

/// Result of an atomic `session.apply` batch.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BatchMutationResult {
    pub applied_commands: usize,
    pub created_entity_counts: BTreeMap<CreatedEntityKind, usize>,
    /// Present only when the batch requested `includeCreatedIds`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub created_entity_ids: Option<CreatedEntityIds>,
    /// Present only when a live Host projected the committed batch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub projection: Option<ArrangementProjectionOutcome>,
}

/// Notes a phrase would insert, resolved without changing canonical state.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PhrasePreview {
    pub note_count: usize,
    pub placement_count: usize,
    pub start: MusicalPosition,
    pub end: MusicalPosition,
    /// Present only when the preview requested `includeNotes`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub notes: Option<Vec<PhrasePreviewNote>>,
}

/// One note of a [`PhrasePreview`].
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PhrasePreviewNote {
    pub pitch: MusicalPitch,
    pub position: MusicalPosition,
    pub duration: MusicalDuration,
    pub velocity: u8,
    pub channel: u8,
}
