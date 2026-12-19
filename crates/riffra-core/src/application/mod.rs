//! User-intent application operations over the canonical production state.

mod arrangement;
mod devices;
pub(crate) mod history;
mod mixer;
mod music;
mod recording;
mod session;

use crate::PreparedSession;
use crate::app::AppCore;
use crate::domain::asset::AssetId;
use crate::domain::ids::{
    AutomationLaneId, ClipId, DeviceId, RecordingSessionId, SendId, SidechainSendId, TakeId,
    TrackId,
};
use crate::domain::revision::CommitSource;
use crate::domain::{
    Arrangement, AudioClip, AudioClipMove, AudioClipPatch, AudioInputRoute, AudioTakeVariant,
    AutomationInterpolation, AutomationLane, AutomationPoint, AutomationTarget, CreativeSession,
    EffectDevice, FrameRange, Marker, MidiClip, MidiClipMove, MidiClipPatch, MidiEvent,
    MidiInputRoute, MidiNote, ProjectTimebase, TakeAudioSource, TimelineTick, Track,
    TrackInstrument, TrackKind, TrackPatch, Vst3Plugin, WorkState,
};
use crate::errors::ApplicationError;
use crate::ports::ProjectStorage;
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use uuid::Uuid;

pub use devices::MAX_PLUGIN_PARAMETERS;
pub use music::{
    ChordVoicingInput, HarmonyEventInput, HarmonyEventPatch, HarmonyRealizeSelection,
    MusicalHarmonyEventView, MusicalMidiNoteInput, MusicalMidiNotePatch, MusicalMidiNoteView,
    MusicalNoteClipView, MusicalNoteListNoteView, MusicalNoteListRequest, MusicalNoteListView,
    MusicalNoteScope, MusicalNoteTimebaseView, MusicalNoteTransformRequest, MusicalRegionView,
    RawMidiNoteView, ResolvedPhrase, ResolvedPhraseNote, get_musical_note, list_harmony_events,
    list_musical_notes, list_regions, resolve_harmony_chord, resolve_phrase_pattern,
};
pub use session::{
    ClipInspection, EffectInspection, InspectionCounts, InspectionSelection, InstrumentInspection,
    InstrumentSourceKind, MusicalMarkerView, MusicalRangeInspection, ProjectInspection,
    SessionInspection, SessionInspectionQuery, TrackInspection, inspect_canonical_state,
};

/// Kind of an entity created by one atomic application mutation.
#[derive(
    Clone,
    Copy,
    Debug,
    Eq,
    PartialEq,
    Ord,
    PartialOrd,
    Hash,
    serde::Deserialize,
    serde::Serialize,
    ts_rs::TS,
    schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub enum CreatedEntityKind {
    Tracks,
    AudioClips,
    MidiClips,
    MidiNotes,
    Devices,
    Buses,
    Sends,
    SidechainSends,
    AutomationLanes,
    HarmonyEvents,
    Regions,
    Markers,
}

/// Entity identities created by one atomic application mutation.
pub type CreatedEntityIds = BTreeMap<CreatedEntityKind, Vec<String>>;

/// Canonical result plus the identities explicitly allocated by the mutation.
#[derive(Debug)]
pub struct ApplicationMutation {
    /// Canonical session after the atomic mutation, shared with the canonical
    /// snapshot that published it.
    pub session: Arc<CreativeSession>,
    /// Entity IDs allocated while applying this mutation, grouped by entity kind.
    pub created_entity_ids: CreatedEntityIds,
}

impl ApplicationMutation {
    fn new(session: Arc<CreativeSession>, created_entity_ids: CreatedEntityIds) -> Self {
        Self {
            session,
            created_entity_ids,
        }
    }

    fn one(session: Arc<CreativeSession>, kind: CreatedEntityKind, id: String) -> Self {
        let mut created_entity_ids = CreatedEntityIds::new();
        created_entity_ids.insert(kind, vec![id]);
        Self::new(session, created_entity_ids)
    }
}

/// Partial update for session-wide production settings.
#[derive(
    Clone, Debug, Default, serde::Deserialize, serde::Serialize, ts_rs::TS, schemars::JsonSchema,
)]
#[ts(optional_fields = nullable)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SessionSettingsPatch {
    pub mixdown: Option<MixdownSettingsPatch>,
    pub render: Option<RenderConditionsPatch>,
    pub project_name: Option<Option<String>>,
    pub master_db: Option<f64>,
    pub loop_enabled: Option<bool>,
    pub count_in_beats: Option<u8>,
    pub metronome_enabled: Option<bool>,
    pub metronome_sound: Option<crate::MetronomeSound>,
    pub note: Option<String>,
}

/// Partial update for the mixdown settings the song owns; omitted fields keep
/// their current values.
#[derive(
    Clone, Debug, Default, serde::Deserialize, serde::Serialize, ts_rs::TS, schemars::JsonSchema,
)]
#[ts(optional_fields = nullable)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MixdownSettingsPatch {
    pub musical_end_tick: Option<u64>,
    pub fade_out_seconds: Option<f64>,
    /// `null` clears the mastering targets.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present_option"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<crate::LoudnessMastering>")]
    pub mastering: Option<Option<crate::LoudnessMastering>>,
}

impl MixdownSettingsPatch {
    fn applied_to(&self, current: &crate::MixdownSettings) -> crate::MixdownSettings {
        crate::MixdownSettings {
            musical_end_tick: self.musical_end_tick.unwrap_or(current.musical_end_tick),
            fade_out_seconds: self.fade_out_seconds.unwrap_or(current.fade_out_seconds),
            mastering: self
                .mastering
                .clone()
                .unwrap_or_else(|| current.mastering.clone()),
        }
    }
}

/// Partial update for the render conditions the work state owns; omitted
/// fields keep their current values.
#[derive(
    Clone, Debug, Default, serde::Deserialize, serde::Serialize, ts_rs::TS, schemars::JsonSchema,
)]
#[ts(optional_fields = nullable)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RenderConditionsPatch {
    pub tail_seconds: Option<f64>,
    /// `null` restores the default sample rate.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present_option"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<u32>")]
    pub sample_rate: Option<Option<u32>>,
    /// `null` restores the default block size.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present_option"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<u32>")]
    pub block_size: Option<Option<u32>>,
}

impl RenderConditionsPatch {
    fn applied_to(&self, current: &crate::RenderConditions) -> crate::RenderConditions {
        crate::RenderConditions {
            tail_seconds: self.tail_seconds.unwrap_or(current.tail_seconds),
            sample_rate: self.sample_rate.unwrap_or(current.sample_rate),
            block_size: self.block_size.unwrap_or(current.block_size),
        }
    }
}

/// Partial update for one MIDI note.
#[derive(
    Clone, Debug, Default, serde::Deserialize, serde::Serialize, ts_rs::TS, schemars::JsonSchema,
)]
#[ts(optional_fields = nullable)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MidiNotePatch {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present_option"
    )]
    #[ts(optional, type = "string | null")]
    #[schemars(with = "Option<String>")]
    pub lyric: Option<Option<String>>,
    pub note: Option<u8>,
    #[ts(optional, type = "number")]
    pub start_tick: Option<TimelineTick>,
    pub duration_ticks: Option<u64>,
    pub velocity: Option<u8>,
    pub channel: Option<u8>,
}

/// One note update within an atomic MIDI edit.
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MidiNoteUpdate {
    pub note_id: String,
    pub patch: MidiNotePatch,
}

/// Identity-free MIDI note data accepted by a Core insertion operation.
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MidiNoteInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub lyric: Option<String>,
    pub pitch: u8,
    #[ts(type = "number")]
    pub start_tick: TimelineTick,
    pub duration_ticks: u64,
    pub velocity: u8,
    pub channel: u8,
}

/// Partial update for a timeline marker.
#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkerPatch {
    pub name: Option<String>,
    pub tick: Option<TimelineTick>,
}

/// Host-resolved audio metadata required to place one Asset on the timeline.
pub struct AudioAssetClipPlacement {
    /// Canonical Audio Asset identity.
    pub asset_id: AssetId,
    /// User-facing Clip name.
    pub name: String,
    /// Explicit timeline position, or the end of current Audio Clips.
    pub start_tick: Option<TimelineTick>,
    /// Requested Audio Track, or automatic Track selection.
    pub track_id: Option<TrackId>,
    /// Source sample rate read by the host adapter.
    pub sample_rate: u32,
    /// Source frame count read by the host adapter.
    pub source_frames: u64,
}

/// Parsed MIDI content required to place one Asset on the timeline.
pub struct MidiAssetClipPlacement {
    /// Canonical MIDI Asset identity.
    pub asset_id: AssetId,
    /// User-facing Clip name.
    pub name: String,
    /// Explicit timeline position, or the arrangement origin.
    pub start_tick: Option<TimelineTick>,
    /// Requested Instrument Track, or automatic Track selection.
    pub track_id: Option<TrackId>,
    /// Parsed Clip duration in project ticks.
    pub duration_ticks: u64,
    /// Parsed notes whose transient identities Core replaces.
    pub notes: Vec<MidiNote>,
    /// Parsed events whose transient identities Core replaces.
    pub events: Vec<MidiEvent>,
}

/// Core application facade bound to one host-provided persistence Port.
pub struct Application<'a, S: ?Sized> {
    core: &'a mut AppCore,
    storage: &'a S,
    source: CommitSource,
}

impl<'a, S> Application<'a, S>
where
    S: ProjectStorage + ?Sized,
{
    /// Returns the source of the commits this application applies.
    pub fn commit_source(&self) -> &CommitSource {
        &self.source
    }

    /// Returns canonical state and history at the current application revision.
    pub fn canonical_state(&self) -> crate::CanonicalState {
        self.core.canonical_state()
    }

    pub(crate) fn new(core: &'a mut AppCore, storage: &'a S, source: CommitSource) -> Self {
        Self {
            core,
            storage,
            source,
        }
    }

    fn commit<F>(&mut self, edit: F) -> Result<Arc<CreativeSession>, ApplicationError>
    where
        F: FnOnce(&mut CreativeSession, &mut WorkState) -> Result<(), ApplicationError>,
    {
        self.core.commit(self.storage, &self.source, edit)
    }

    fn commit_arrangement<F>(&mut self, edit: F) -> Result<Arc<CreativeSession>, ApplicationError>
    where
        F: FnOnce(&mut Arrangement) -> Result<(), ApplicationError>,
    {
        self.commit(|session, _work| edit(&mut session.arrangement))
    }

    fn commit_arrangement_with_created_ids<F>(
        &mut self,
        edit: F,
    ) -> Result<ApplicationMutation, ApplicationError>
    where
        F: FnOnce(&mut Arrangement, &mut CreatedEntityIds) -> Result<(), ApplicationError>,
    {
        self.commit_with_created_ids(|session, _work, created| {
            edit(&mut session.arrangement, created)
        })
    }

    fn commit_with_created_ids<F>(
        &mut self,
        edit: F,
    ) -> Result<ApplicationMutation, ApplicationError>
    where
        F: FnOnce(
            &mut CreativeSession,
            &mut WorkState,
            &mut CreatedEntityIds,
        ) -> Result<(), ApplicationError>,
    {
        let mut created_entity_ids = CreatedEntityIds::new();
        let session = self.commit(|session, work| edit(session, work, &mut created_entity_ids))?;
        Ok(ApplicationMutation::new(session, created_entity_ids))
    }

    fn amend_head<F>(&mut self, edit: F) -> Result<Arc<CreativeSession>, ApplicationError>
    where
        F: FnOnce(&mut CreativeSession, &mut WorkState) -> Result<(), ApplicationError>,
    {
        self.core.amend_head(self.storage, edit)
    }

    /// Commits the exact Core-produced candidate previously validated by a
    /// host runtime, provided its canonical base is still current.
    ///
    /// # Errors
    /// Returns an error when the canonical base changed or persistence fails.
    pub fn commit_prepared(
        &mut self,
        prepared: PreparedSession,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.core
            .commit_prepared(self.storage, &self.source, prepared)
    }

    /// Commits a candidate produced by a compound mutation against its
    /// optimistic-concurrency base sequence.
    ///
    /// # Errors
    /// Returns an error when the canonical base changed or persistence fails.
    pub fn commit_prepared_candidate(
        &mut self,
        candidate: CreativeSession,
        work: WorkState,
        expected_sequence: u64,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.core.commit_prepared(
            self.storage,
            &self.source,
            PreparedSession::new(candidate, work, expected_sequence),
        )
    }
}

fn record_created(ids: &mut CreatedEntityIds, kind: CreatedEntityKind, id: String) {
    ids.entry(kind).or_default().push(id);
}

fn merge_recording_vector<T: Clone + PartialEq>(
    current: &[T],
    base: &[T],
    candidate: &[T],
    key: impl Fn(&T) -> String,
) -> Vec<T> {
    let mut merged = current.to_vec();
    for item in candidate {
        let item_key = key(item);
        let changed = base
            .iter()
            .find(|previous| key(previous) == item_key)
            .is_none_or(|previous| previous != item);
        if !changed {
            continue;
        }
        if let Some(index) = merged.iter().position(|existing| key(existing) == item_key) {
            merged[index] = item.clone();
        } else {
            merged.push(item.clone());
        }
    }
    merged
}

fn merge_recording_session(
    current: &CreativeSession,
    _base: &CreativeSession,
    candidate: CreativeSession,
) -> CreativeSession {
    let mut merged = current.clone();
    let mut arrangement = current.arrangement.clone();
    arrangement.midi_clips = merge_recording_vector(
        &current.arrangement.midi_clips,
        &_base.arrangement.midi_clips,
        &candidate.arrangement.midi_clips,
        |clip| clip.id.to_string(),
    );
    arrangement.audio_clips = merge_recording_vector(
        &current.arrangement.audio_clips,
        &_base.arrangement.audio_clips,
        &candidate.arrangement.audio_clips,
        |clip| clip.id.to_string(),
    );
    arrangement.recording_passes = merge_recording_vector(
        &current.arrangement.recording_passes,
        &_base.arrangement.recording_passes,
        &candidate.arrangement.recording_passes,
        |pass| pass.id.clone(),
    );
    arrangement.takes = merge_recording_vector(
        &current.arrangement.takes,
        &_base.arrangement.takes,
        &candidate.arrangement.takes,
        |take| take.id.to_string(),
    );
    arrangement.recording_sessions = merge_recording_vector(
        &current.arrangement.recording_sessions,
        &_base.arrangement.recording_sessions,
        &candidate.arrangement.recording_sessions,
        |recording| recording.id.to_string(),
    );
    arrangement.revision = current.arrangement.revision.saturating_add(1);
    merged.arrangement = arrangement;
    merged
}

enum DeviceMut<'a> {
    Instrument(&'a mut TrackInstrument),
    Effect(&'a mut EffectDevice),
}

impl<'a> DeviceMut<'a> {
    fn set_bypassed(&mut self, bypassed: bool) {
        match self {
            Self::Instrument(instrument) => instrument.set_bypassed(bypassed),
            Self::Effect(device) => device.set_bypassed(bypassed),
        }
    }

    /// Returns the device's VST3 plugin, or `internal_error` for a device
    /// that Riffra executes itself.
    fn into_plugin(self, internal_error: &str) -> Result<&'a mut Vst3Plugin, ApplicationError> {
        match self {
            Self::Instrument(instrument) => instrument
                .as_vst3_mut()
                .ok_or_else(|| ApplicationError::InvalidCommand(internal_error.into())),
            Self::Effect(device) => device
                .as_vst3_mut()
                .ok_or_else(|| ApplicationError::InvalidCommand(internal_error.into())),
        }
    }
}

fn find_device_mut<'a>(
    session: &'a mut CreativeSession,
    owner: &crate::EffectOwner,
    device_id: &DeviceId,
) -> Result<DeviceMut<'a>, ApplicationError> {
    if let crate::EffectOwner::Track { id } = owner {
        let track = session
            .arrangement
            .tracks
            .iter_mut()
            .find(|track| track.id == *id)
            .ok_or_else(|| crate::DomainError::UnknownTrack(id.to_string()))?;
        if let Some(instrument) = track
            .instrument
            .as_mut()
            .filter(|device| device.id == *device_id)
        {
            return Ok(DeviceMut::Instrument(instrument));
        }
        return track
            .effects
            .iter_mut()
            .find(|device| device.id == *device_id)
            .map(DeviceMut::Effect)
            .ok_or_else(|| {
                ApplicationError::InvalidCommand("channel device is not registered".into())
            });
    }
    session
        .arrangement
        .effects_mut(owner)?
        .iter_mut()
        .find(|device| device.id == *device_id)
        .map(DeviceMut::Effect)
        .ok_or_else(|| ApplicationError::InvalidCommand("channel device is not registered".into()))
}

fn find_any_device_mut<'a>(
    session: &'a mut CreativeSession,
    device_id: &DeviceId,
) -> Result<DeviceMut<'a>, ApplicationError> {
    session
        .arrangement
        .tracks
        .iter_mut()
        .find_map(|track| {
            if track
                .instrument
                .as_ref()
                .is_some_and(|device| device.id == *device_id)
            {
                track.instrument.as_mut().map(DeviceMut::Instrument)
            } else {
                track
                    .effects
                    .iter_mut()
                    .find(|device| device.id == *device_id)
                    .map(DeviceMut::Effect)
            }
        })
        .or_else(|| {
            session
                .arrangement
                .mixer
                .buses
                .iter_mut()
                .flat_map(|bus| &mut bus.effects)
                .chain(&mut session.arrangement.mixer.master_effects)
                .find(|device| device.id == *device_id)
                .map(DeviceMut::Effect)
        })
        .ok_or_else(|| ApplicationError::InvalidCommand("channel device is not registered".into()))
}

fn next_id(prefix: &str) -> String {
    format!("{prefix}:{}", Uuid::now_v7())
}

fn next_typed_id<T>(prefix: &str) -> T
where
    T: TryFrom<String, Error = crate::DomainError>,
{
    T::try_from(next_id(prefix)).expect("allocated id is valid")
}

fn is_valid_track_color(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 7 || bytes[0] != b'#' {
        return false;
    }
    bytes[1..].iter().all(|b| b.is_ascii_hexdigit())
}

fn normalize_track_name(name: String) -> Result<String, ApplicationError> {
    let name = name.trim().chars().take(80).collect::<String>();
    if name.is_empty() {
        return Err(ApplicationError::InvalidCommand(
            "track name must not be empty".into(),
        ));
    }
    Ok(name)
}

fn normalize_midi_clip_name(name: Option<String>) -> String {
    let name = name
        .unwrap_or_default()
        .trim()
        .chars()
        .take(80)
        .collect::<String>();
    if name.is_empty() {
        "MIDI Clip".into()
    } else {
        name
    }
}

fn apply_audio_clip_take_variant(
    session: &mut CreativeSession,
    clip_id: &ClipId,
    variant: AudioTakeVariant,
) -> Result<(), String> {
    let take_id = session
        .arrangement
        .audio_clips
        .iter()
        .find(|clip| clip.id == *clip_id)
        .and_then(|clip| clip.recording_take_id.clone())
        .ok_or_else(|| format!("audio clip has no recording take: {clip_id}"))?;
    let take = session
        .arrangement
        .takes
        .iter()
        .find(|take| take.id == take_id)
        .ok_or_else(|| format!("recording take is not registered: {take_id}"))?;
    let source = take
        .audio_source(variant)
        .cloned()
        .ok_or_else(|| "the requested take variant is not available".to_string())?;
    let clip = session
        .arrangement
        .audio_clips
        .iter_mut()
        .find(|clip| clip.id == *clip_id)
        .ok_or_else(|| format!("audio clip is not registered: {clip_id}"))?;
    let prior_duration = clip.timeline_duration;
    let target_frames = if prior_duration.sample_rate > 0 && source.sample_rate > 0 {
        ((prior_duration.frames as f64 * f64::from(source.sample_rate)
            / f64::from(prior_duration.sample_rate))
        .round() as u64)
            .max(1)
    } else {
        source
            .source_end_sample
            .saturating_sub(source.source_start_sample)
    };
    let mut selected_source = source;
    if selected_source
        .source_end_sample
        .saturating_sub(selected_source.source_start_sample)
        != target_frames
        && selected_source
            .source_start_sample
            .saturating_add(target_frames)
            <= selected_source.source_end_sample
    {
        selected_source.source_end_sample = selected_source
            .source_start_sample
            .saturating_add(target_frames);
    }
    apply_audio_source_to_clip(clip, &selected_source);
    clip.take_variant = variant;
    session.arrangement.revision = session.arrangement.revision.saturating_add(1);
    Ok(())
}

fn apply_audio_source_to_clip(clip: &mut AudioClip, source: &TakeAudioSource) {
    clip.asset_id = source.asset_id.clone();
    clip.source_range.start = source.source_start_sample;
    clip.source_range.end = source.source_end_sample;
    clip.timeline_duration.frames = source
        .source_end_sample
        .saturating_sub(source.source_start_sample);
    clip.source_sample_rate = source.sample_rate;
    clip.timeline_duration.sample_rate = source.sample_rate;
    clip.fade_in.sample_rate = source.sample_rate;
    clip.fade_out.sample_rate = source.sample_rate;
    clip.normalize_fields();
}

/// Deserializes an explicitly present nullable field.
///
/// # Errors
/// Returns the deserializer's error when the value cannot be decoded.
pub fn deserialize_present_option<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    <Option<T> as serde::Deserialize>::deserialize(deserializer).map(Some)
}

#[cfg(test)]
mod lyric_patch_tests {
    use super::{CreatedEntityIds, CreatedEntityKind, MidiNotePatch};

    #[test]
    fn distinguishes_missing_null_and_text() {
        for (json, expected) in [
            (r#"{}"#, None),
            (r#"{"lyric":null}"#, Some(None)),
            (r#"{"lyric":"き"}"#, Some(Some("き".to_owned()))),
        ] {
            let patch: MidiNotePatch = serde_json::from_str(json).unwrap();
            assert_eq!(patch.lyric, expected);
            assert_eq!(
                serde_json::to_value(patch).unwrap().get("lyric").is_some(),
                expected.is_some()
            );
        }
    }

    #[test]
    fn created_entity_kinds_round_trip_as_camel_case_keys() {
        let ids = CreatedEntityIds::from([
            (CreatedEntityKind::Tracks, vec!["track:1".into()]),
            (CreatedEntityKind::AudioClips, vec!["clip:1".into()]),
            (CreatedEntityKind::MidiClips, vec!["clip:2".into()]),
            (CreatedEntityKind::MidiNotes, vec!["note:1".into()]),
            (CreatedEntityKind::Devices, vec!["device:1".into()]),
            (CreatedEntityKind::Buses, vec!["bus:1".into()]),
            (CreatedEntityKind::Sends, vec!["send:1".into()]),
            (
                CreatedEntityKind::SidechainSends,
                vec!["sidechain:1".into()],
            ),
            (
                CreatedEntityKind::AutomationLanes,
                vec!["automation:1".into()],
            ),
            (CreatedEntityKind::HarmonyEvents, vec!["harmony:1".into()]),
            (CreatedEntityKind::Regions, vec!["region:1".into()]),
            (CreatedEntityKind::Markers, vec!["marker:1".into()]),
        ]);

        let encoded = serde_json::to_value(&ids).unwrap();
        for key in [
            "tracks",
            "audioClips",
            "midiClips",
            "midiNotes",
            "devices",
            "buses",
            "sends",
            "sidechainSends",
            "automationLanes",
            "harmonyEvents",
            "regions",
            "markers",
        ] {
            assert!(encoded.get(key).is_some(), "missing {key}");
        }
        let decoded: CreatedEntityIds = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, ids);
    }
}
