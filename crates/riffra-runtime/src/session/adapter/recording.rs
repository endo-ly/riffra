//! Recording and take runtime adapters.

use super::*;
use riffra_core::{ClipId, RecordingSessionId, TakeId};

pub fn set_audio_clip_take_variant(
    context: &mut SessionContext<'_>,
    clip_id: &ClipId,
    variant: AudioTakeVariant,
) -> Result<riffra_api::output::ArrangementMutationResult, AdapterError> {
    let committed = context.commit(|mut app| app.set_audio_clip_take_variant(clip_id, variant))?;
    Ok(committed.0)
}
pub fn start_take_comparison(
    context: &mut SessionContext<'_>,
    take_id: &TakeId,
) -> Result<AudioStatus, AdapterError> {
    let session = current_session(context)?;
    let take = session
        .arrangement
        .takes
        .iter()
        .find(|take| take.id == *take_id)
        .ok_or_else(|| format!("Recording Take is not registered: {take_id}"))?;
    let raw_source = take
        .raw_audio
        .as_ref()
        .ok_or_else(|| "Take comparison requires a Raw Asset.".to_string())?;
    let processed_source = take
        .processed_audio
        .as_ref()
        .ok_or_else(|| "Take comparison requires a Processed Asset.".to_string())?;
    let raw = riffra_host::load(&context.library_db, &raw_source.asset_id)?
        .ok_or_else(|| "Take Raw Asset is unavailable.".to_string())?;
    let processed = riffra_host::load(&context.library_db, &processed_source.asset_id)?
        .ok_or_else(|| "Take Processed Asset is unavailable.".to_string())?;
    let raw_start_frame = raw_source.source_start_sample;
    let raw_end_frame = raw_source.source_end_sample;
    let processed_start_frame = processed_source.source_start_sample;
    let processed_end_frame = processed_source.source_end_sample;
    drop(session);
    context
        .audio
        .ephemeral()
        .start_take_comparison(
            Path::new(&raw.content_location),
            Path::new(&processed.content_location),
            raw_start_frame,
            raw_end_frame,
            processed_start_frame,
            processed_end_frame,
        )
        .map_err(|error| AdapterError::runtime(error.to_string()))
}

pub fn switch_take_comparison_variant(
    context: &mut SessionContext<'_>,
    variant: AudioTakeVariant,
) -> Result<AudioStatus, AdapterError> {
    context
        .audio
        .ephemeral()
        .switch_take_comparison_variant(variant)
        .map_err(|error| AdapterError::runtime(error.to_string()))
}

pub fn stop_take_comparison(context: &mut SessionContext<'_>) -> Result<AudioStatus, AdapterError> {
    context
        .audio
        .ephemeral()
        .stop_take_comparison()
        .map_err(|error| AdapterError::runtime(error.to_string()))
}

pub fn activate_take(
    context: &mut SessionContext<'_>,
    session_id: &RecordingSessionId,
    take_id: &TakeId,
) -> Result<riffra_api::output::ArrangementMutationResult, AdapterError> {
    let session = current_session(context)?;
    let target_take = session
        .arrangement
        .takes
        .iter()
        .find(|take| take.session_id == *session_id && take.id == *take_id)
        .cloned()
        .ok_or_else(|| format!("Recording Take is not registered: {take_id}"))?;
    let pending_clip_id = ClipId::new(format!("clip:recording-take:{take_id}"))
        .map_err(|error| AdapterError::command(error.to_string()))?;
    let midi_clip = target_take
        .midi_asset_id
        .is_some()
        .then(|| {
            crate::recording::midi_clip_for_take(
                &context.library_db,
                &target_take,
                &session.arrangement.timebase,
                pending_clip_id,
            )
        })
        .transpose()?;
    let committed = context.commit(|mut app| app.activate_take(session_id, take_id, midi_clip))?;
    Ok(committed.0)
}

pub fn place_take_as_separate_clip(
    context: &mut SessionContext<'_>,
    take_id: &TakeId,
) -> Result<riffra_api::output::ArrangementMutationResult, AdapterError> {
    let session = current_session(context)?;
    let take = session
        .arrangement
        .takes
        .iter()
        .find(|take| take.id == *take_id)
        .cloned()
        .ok_or_else(|| format!("Recording Take is not registered: {take_id}"))?;
    let pending_clip_id = ClipId::new(format!("clip:recording-take:{take_id}"))
        .map_err(|error| AdapterError::command(error.to_string()))?;
    let midi_clip = take
        .midi_asset_id
        .is_some()
        .then(|| {
            crate::recording::midi_clip_for_take(
                &context.library_db,
                &take,
                &session.arrangement.timebase,
                pending_clip_id,
            )
        })
        .transpose()?;
    let committed = context
        .commit(|mut app| app.place_take_as_separate_clip_with_created_ids(take_id, midi_clip))?;
    let mut result = committed.0;
    result.created_entity_ids = committed.1.created_entity_ids;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use riffra_core::{
        AudioClip, AudioTakeVariant, CreativeSession, RecordingPassRecord, RecordingTakeRecord,
        TakeAudioSource, TimelineTick, Track,
    };

    #[test]
    fn take_variant_is_applied_only_to_the_selected_clip_and_placed_copies_are_muted() {
        let raw_id = riffra_core::mint_asset_id();
        let processed_id = riffra_core::mint_asset_id();
        let mut session = CreativeSession::new(1);
        session.arrangement.tracks.push(Track::audio(
            "track:audio".try_into().unwrap(),
            "Audio".into(),
        ));
        session.arrangement.takes.push(RecordingTakeRecord {
            id: "take:1".try_into().unwrap(),
            session_id: "recording:1".try_into().unwrap(),
            pass_id: "pass:1".into(),
            track_id: "track:audio".try_into().unwrap(),
            start_tick: TimelineTick(0),
            duration_ticks: 960,
            source_start_sample: 0,
            source_end_sample: 1_000,
            raw_audio: Some(TakeAudioSource {
                asset_id: raw_id.clone(),
                source_start_sample: 0,
                source_end_sample: 1_000,
                tail_end_sample: 1_000,
                sample_rate: 48_000,
            }),
            processed_audio: Some(TakeAudioSource {
                asset_id: processed_id.clone(),
                source_start_sample: 128,
                source_end_sample: 1_256,
                tail_end_sample: 1_256,
                sample_rate: 48_000,
            }),
            midi_asset_id: None,
        });
        for id in ["clip:a", "clip:b"] {
            let mut clip = AudioClip::full_source(
                id.try_into().unwrap(),
                id.into(),
                "track:audio".try_into().unwrap(),
                raw_id.clone(),
                TimelineTick(0),
                48_000,
                1_000,
            );
            clip.recording_take_id = Some("take:1".try_into().unwrap());
            session.arrangement.audio_clips.push(clip);
        }
        session
            .arrangement
            .recording_passes
            .push(RecordingPassRecord {
                id: "pass:1".into(),
                session_id: "recording:1".try_into().unwrap(),
                ordinal: 1,
                start_tick: TimelineTick(0),
                duration_ticks: 960,
                partial_start: false,
                partial_end: false,
                track_take_ids: vec!["take:1".try_into().unwrap()],
            });
        session
            .arrangement
            .recording_sessions
            .push(riffra_core::RecordingSessionRecord {
                id: "recording:1".try_into().unwrap(),
                start_tick: TimelineTick(0),
                track_slots: vec![riffra_core::RecordingSessionTrackSlot {
                    track_id: "track:audio".try_into().unwrap(),
                    active_take_id: "take:1".try_into().unwrap(),
                    timeline_clip_id: "clip:a".try_into().unwrap(),
                }],
                pass_ids: vec!["pass:1".into()],
            });
        let root =
            std::env::temp_dir().join(format!("riffra-take-variant-{}", riffra_core::now_ms()));
        let mut core = crate::test_support::app_core("project:test", session, 0);
        let store = crate::dispatcher::ScratchStorage;
        let changed = core
            .application(&store, crate::test_support::commit_source())
            .set_audio_clip_take_variant(&"clip:a".try_into().unwrap(), AudioTakeVariant::Processed)
            .unwrap();

        let selected = &changed.arrangement.audio_clips[0];
        let untouched = &changed.arrangement.audio_clips[1];
        assert_eq!(selected.asset_id, processed_id);
        assert_eq!(
            selected.source_range,
            riffra_core::FrameRange {
                start: 128,
                end: 1_128
            }
        );
        assert_eq!(selected.timeline_duration.frames, 1_000);
        assert_eq!(untouched.asset_id, raw_id);
        assert_eq!(untouched.take_variant, AudioTakeVariant::Raw);

        let placed = core
            .application(&store, crate::test_support::commit_source())
            .place_take_as_separate_clip_with_created_ids(&"take:1".try_into().unwrap(), None)
            .unwrap();
        let placed_copy = placed.session.arrangement.audio_clips.last().unwrap();
        assert!(placed_copy.muted);
        let _ = std::fs::remove_dir_all(root);
    }
}
