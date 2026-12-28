//! A mix re-rendered from a stems Render with level changes on some Tracks.
//!
//! Each stem replaces the Track it was rendered from as an audio Clip. The Track keeps its
//! Group Bus, Sends, and Sidechain routes, and the Buses and Master keep their processing, so
//! the render is measured like any other. The stems already contain the Tracks'
//! instruments, effects, gain, and pan, which is why none of them is loaded again.

use super::history::StoredMusicalRange;
use super::{
    DEFAULT_OFFLINE_BLOCK_SIZE, InstrumentCache, PendingRenderTimeline, RenderScope, RenderWorker,
    SharedRenderConditions, SignalTarget, TimelineRenderContext, greatest_common_divisor, history,
    process_start_tick, resolve_range, signal_path,
};
use riffra_api::params::{RenderOptions, RenderRange, RenderRemixParams};
use riffra_catalog::instrument::BuiltInInstrumentCatalog;
use riffra_core::{
    AudioClip, AutomationTarget, ClipId, CreativeSession, MonitoringState, PanLaw, ProjectTimebase,
    TimelineTick, TrackKind, WorkState,
};
use riffra_host::LibraryDb;
use std::{collections::BTreeSet, path::Path, sync::atomic::AtomicBool};

/// A validated remix: the session its render plays and the range it renders.
pub(crate) struct PreparedRemix {
    session: CreativeSession,
    work: WorkState,
    options: RenderOptions,
    scope: RenderScope,
}

/// Builds the session a remix renders from the current Project and a stems Render.
///
/// # Errors
/// Returns an error when the Render is not usable as stems, the tempo or meter differs from the
/// stems, the range is not inside theirs, a changed Track is not in it, a stem's Track or Group
/// Bus no longer exists, or a gain or pan is out of range.
pub(crate) fn prepare_remix(
    data_root: &Path,
    session: &CreativeSession,
    work: &WorkState,
    params: &RenderRemixParams,
) -> Result<PreparedRemix, String> {
    let source = history::resolve_remix_source(data_root, &params.render_id)?;
    let mut changed = BTreeSet::new();
    for change in &params.tracks {
        if !changed.insert(change.track_id.clone()) {
            return Err(format!("duplicate Track in tracks: {}", change.track_id));
        }
        if !source
            .stems
            .iter()
            .any(|stem| stem.track_id == change.track_id)
        {
            return Err(format!(
                "Track {} is not in stems render {}",
                change.track_id, params.render_id
            ));
        }
        if !change.gain_db.is_finite() || !(-120.0..=60.0).contains(&change.gain_db) {
            return Err(format!(
                "gainDb of Track {} must be between -120 and 60",
                change.track_id
            ));
        }
        if change
            .pan
            .is_some_and(|pan| !pan.is_finite() || !(-1.0..=1.0).contains(&pan))
        {
            return Err(format!(
                "pan of Track {} must be between -1 and 1",
                change.track_id
            ));
        }
    }

    let ppq = common_ppq(source.range.timebase.ppq, session.arrangement.timebase.ppq)
        .ok_or_else(|| {
            format!(
                "the PPQ of stems render {} cannot be combined with the current one; render the stems again and remix the new Render",
                params.render_id
            )
        })?;
    let (mut remix, mut remix_work) = at_ppq(session, work, ppq)?;
    let stems_range = stems_range_at_ppq(&source.range, ppq)?;
    if stems_range.timebase != remix.arrangement.timebase {
        return Err(format!(
            "the tempo or meter has changed since stems render {} was made; render the stems again and remix the new Render",
            params.render_id
        ));
    }
    let (start_tick, end_tick) = match &params.range {
        Some(range) => resolve_range(&remix, &remix_work, range)?,
        None => (stems_range.start_tick, stems_range.end_tick),
    };
    let position = |tick| {
        stems_range
            .timebase
            .tick_to_musical_position(TimelineTick(tick))
            .map_err(|error| error.to_string())
    };
    if start_tick < stems_range.start_tick || end_tick > stems_range.end_tick {
        return Err(format!(
            "the range {} to {} is not inside stems render {}, which covers {} to {}; choose a range inside it or render stems that cover the range",
            position(start_tick)?,
            position(end_tick)?,
            params.render_id,
            position(stems_range.start_tick)?,
            position(stems_range.end_tick)?,
        ));
    }
    let song_end_tick = riffra_core::entire_arrangement_end_tick(&remix);
    let arrangement = &mut remix.arrangement;
    for track in &arrangement.tracks {
        remix_work.track_mut(&track.id).solo = false;
    }
    for bus in &arrangement.mixer.buses {
        remix_work.bus_mut(&bus.id).solo = false;
    }
    let mut baked_devices = BTreeSet::new();
    let mut baked_tracks = BTreeSet::new();
    let mut clips = Vec::with_capacity(source.stems.len());
    for stem in &source.stems {
        if let Some(bus_id) = &stem.output_bus_id
            && !arrangement.mixer.buses.iter().any(|bus| &bus.id == bus_id)
        {
            return Err(format!(
                "Group Bus {bus_id} of Track {} no longer exists",
                stem.track_id
            ));
        }
        let track = arrangement
            .tracks
            .iter_mut()
            .find(|track| track.id == stem.track_id)
            .ok_or_else(|| format!("Track {} of the stems no longer exists", stem.track_id))?;
        baked_devices.extend(
            track
                .instrument
                .iter()
                .map(|instrument| instrument.id.clone())
                .chain(track.effects.iter().map(|effect| effect.id.clone())),
        );
        let change = params
            .tracks
            .iter()
            .find(|change| change.track_id == stem.track_id);
        track.kind = TrackKind::Audio;
        track.instrument = None;
        track.effects.clear();
        track.external_audio_source_track_ids.clear();
        let track_work = remix_work.track_mut(&stem.track_id);
        track_work.audio_input = None;
        track_work.armed = false;
        track_work.monitoring = MonitoringState::Off;
        track_work.muted = false;
        track.output_bus_id = stem.output_bus_id.clone();
        track.gain_db = change.map_or(0.0, |change| change.gain_db);
        track.pan = change.and_then(|change| change.pan).unwrap_or(0.0);
        // The stem already holds the pan law's center gain, so a centered Track must not apply
        // it again.
        track.pan_law = PanLaw::UnityCenterStereo;
        let clip_id = ClipId::new(format!("remix:{}", stem.track_id))
            .map_err(|error| format!("remix clip id is invalid: {error}"))?;
        clips.push(AudioClip::full_source(
            clip_id,
            track.name.clone(),
            stem.track_id.clone(),
            stem.asset_id.clone(),
            TimelineTick(stems_range.start_tick),
            source.sample_rate,
            source.frames,
        ));
        baked_tracks.insert(stem.track_id.clone());
    }
    arrangement
        .audio_clips
        .retain(|clip| !baked_tracks.contains(&clip.track_id));
    arrangement
        .midi_clips
        .retain(|clip| !baked_tracks.contains(&clip.track_id));
    arrangement.audio_clips.extend(clips);
    arrangement
        .automation_lanes
        .retain(|lane| match &lane.target {
            AutomationTarget::TrackMix { track_id, .. } => !baked_tracks.contains(track_id),
            AutomationTarget::DeviceParameter { device_id, .. } => {
                !baked_devices.contains(device_id)
            }
            _ => true,
        });

    let range = match &params.range {
        Some(range) => range.clone(),
        None if source.range_kind == "entireArrangement" => RenderRange::EntireArrangement,
        None => RenderRange::TimeSelection {
            start: position(start_tick)?,
            end: position(end_tick)?,
        },
    };
    // The stems hold the tail that followed the musical end, so the tail is the part of their
    // length beyond it. The engine rounds each end of the range to a sample on its own.
    let covers_stems = (start_tick, end_tick) == (stems_range.start_tick, stems_range.end_tick);
    let tail_seconds = if covers_stems {
        let sample_rate = f64::from(source.sample_rate);
        let sample_at = |tick| (stems_range.timebase.ticks_to_seconds(tick) * sample_rate).round();
        let musical_frames = sample_at(end_tick) - sample_at(start_tick);
        ((source.frames as f64 - musical_frames) / sample_rate).max(0.0)
    } else {
        0.0
    };
    let path = signal_path(&remix, &remix_work, &[SignalTarget::Master]);
    let conditions = SharedRenderConditions {
        process_start_tick: process_start_tick(&remix, &path, start_tick)
            .max(stems_range.start_tick),
        start_tick,
        end_tick,
        song_end_tick,
        tail_seconds,
        block_size: remix_work
            .render
            .block_size
            .unwrap_or(DEFAULT_OFFLINE_BLOCK_SIZE),
        sample_rate: remix_work.render.sample_rate.unwrap_or(source.sample_rate),
    };
    Ok(PreparedRemix {
        session: remix,
        work: remix_work,
        options: RenderOptions {
            range,
            normalize: false,
            track_id: None,
            render_mode: None,
            output_path: params.output_path.clone(),
        },
        scope: RenderScope { path, conditions },
    })
}

/// Smallest PPQ that holds every tick of both PPQs exactly.
fn common_ppq(left: u32, right: u32) -> Option<u32> {
    let divisor = greatest_common_divisor(left.into(), right.into());
    let multiple = u64::from(left)
        .checked_div(divisor)?
        .checked_mul(right.into())?;
    u32::try_from(multiple).ok()
}

/// Copies the Project with its ticks converted to `ppq`, a multiple of its own PPQ.
fn at_ppq(
    session: &CreativeSession,
    work: &WorkState,
    ppq: u32,
) -> Result<(CreativeSession, WorkState), String> {
    let mut session = session.clone();
    let mut work = work.clone();
    let timebase = &session.arrangement.timebase;
    if timebase.ppq != ppq {
        let rescaled = ProjectTimebase {
            ppq,
            ..timebase.clone()
        };
        let end_tick = &mut session.settings.mixdown.musical_end_tick;
        *end_tick = riffra_core::rescale_tick(*end_tick, timebase.ppq, ppq)
            .map_err(|error| error.to_string())?;
        session
            .arrangement
            .update_timebase(rescaled)
            .map_err(|error| error.to_string())?;
        work.rescale_nearest(ppq);
    }
    Ok((session, work))
}

fn stems_range_at_ppq(range: &StoredMusicalRange, ppq: u32) -> Result<StoredMusicalRange, String> {
    let scale = |tick| {
        riffra_core::rescale_tick(tick, range.timebase.ppq, ppq).map_err(|error| error.to_string())
    };
    let mut timebase = range.timebase.clone();
    for change in &mut timebase.tempo_changes {
        change.tick = scale(change.tick)?;
    }
    for change in &mut timebase.time_signature_changes {
        change.tick = scale(change.tick)?;
    }
    timebase.ppq = ppq;
    Ok(StoredMusicalRange {
        timebase,
        start_tick: scale(range.start_tick)?,
        end_tick: scale(range.end_tick)?,
    })
}

/// Renders a prepared remix as a managed timeline Render.
///
/// # Errors
/// Returns an error when the render, its measurement, or its output registration fails, or the
/// job is cancelled.
pub(crate) struct RemixRenderRequest<'a> {
    pub(crate) prepared: &'a PreparedRemix,
    pub(crate) library_db: &'a LibraryDb,
    pub(crate) built_in_instruments: &'a BuiltInInstrumentCatalog,
    pub(crate) instrument_cache: &'a InstrumentCache,
    pub(crate) project_id: &'a str,
    pub(crate) created_at_ms: u64,
    /// Warnings about the song, reported with the result.
    pub(crate) song_warnings: Vec<String>,
}

pub(crate) fn render_remix_with_cancellation(
    renderer: &RenderWorker,
    request: RemixRenderRequest<'_>,
    cancelled: &AtomicBool,
    progress: impl FnMut(f32, String),
) -> Result<PendingRenderTimeline, String> {
    let RemixRenderRequest {
        prepared,
        library_db,
        built_in_instruments,
        instrument_cache,
        project_id,
        created_at_ms,
        song_warnings,
    } = request;
    super::render_timeline_with_project_cancellation(
        renderer,
        TimelineRenderContext {
            library_db: library_db.clone(),
            built_in_instruments,
            instrument_cache,
            session: &prepared.session,
            work: &prepared.work,
            project_id: Some(project_id),
            source_revision: None,
            created_at_ms,
            options: prepared.options.clone(),
            scope: Some(&prepared.scope),
            song_warnings,
        },
        cancelled,
        progress,
    )
}

#[cfg(test)]
mod tests {
    use super::super::tests::{session_with_clips, wav};
    use super::super::{
        PendingRenderStems, StemRenderContext, build_render_plan, render_stems_pending,
        select_stem_tracks,
    };
    use super::*;
    use riffra_api::params::RemixTrackChange;
    use std::fs;

    fn position(bar_beat: &str) -> riffra_core::MusicalPosition {
        bar_beat.parse().unwrap()
    }

    fn render_stems(
        root: &Path,
        session: &CreativeSession,
        range: RenderRange,
    ) -> (PendingRenderStems, String) {
        let mut pending = render_stems_pending(
            StemRenderContext {
                library_db: LibraryDb::open(root).unwrap(),
                built_in_instruments: crate::test_support::empty_built_in_catalog(),
                instrument_cache: &InstrumentCache::default(),
                session,
                work: &WorkState::for_song(session),
                project_id: "project-1",
                source_revision: 1,
                created_at_ms: 10,
                selection: select_stem_tracks(session, true, &[]).unwrap(),
                range,
                output_directory: None,
                song_warnings: Vec::new(),
            },
            |request, _| {
                for (_, path) in request.capture_outputs() {
                    fs::write(path, wav(request.sample_rate, 72_000)).unwrap();
                }
                Ok(Vec::new())
            },
            None,
            |_, _| {},
        )
        .unwrap();
        pending.output.commit();
        let render_id = Path::new(&pending.result.directory)
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        (pending, render_id)
    }

    #[test]
    fn remix_plays_the_stems_in_place_of_their_tracks_with_the_requested_gain() {
        // Arrange
        let root =
            std::env::temp_dir().join(format!("riffra-remix-{}", riffra_core::new_instance_id()));
        let mut session = session_with_clips();
        session.arrangement.tracks[0].gain_db = -4.0;
        let (pending, render_id) = render_stems(&root, &session, RenderRange::EntireArrangement);
        let stem_asset = pending.result.stems[0].asset_id.clone();
        let params = |track_id: &str| RenderRemixParams {
            render_id: render_id.clone(),
            tracks: vec![RemixTrackChange {
                track_id: track_id.try_into().unwrap(),
                gain_db: 2.5,
                pan: None,
            }],
            range: None,
            output_path: None,
            allow_stale_score: false,
        };

        // Act
        let remix = prepare_remix(
            &root,
            &session,
            &WorkState::for_song(&session),
            &params("instrument"),
        )
        .unwrap();
        let unknown = prepare_remix(
            &root,
            &session,
            &WorkState::for_song(&session),
            &params("missing"),
        );
        let plan = build_render_plan(
            &LibraryDb::open(&root).unwrap(),
            crate::test_support::empty_built_in_catalog(),
            &remix.session,
            &remix.work,
            10,
            &remix.options,
            Some(&remix.scope),
        )
        .unwrap();

        // Assert
        let arrangement = &remix.session.arrangement;
        assert_eq!(arrangement.tracks[0].gain_db, 2.5);
        assert!(arrangement.tracks[0].instrument.is_none());
        assert!(arrangement.midi_clips.is_empty());
        assert_eq!(arrangement.audio_clips.len(), 1);
        assert_eq!(arrangement.audio_clips[0].asset_id, stem_asset);
        assert_eq!(arrangement.audio_clips[0].gain_db, 0.0);
        assert_eq!(remix.scope.conditions.start_tick, 0);
        assert_eq!(remix.scope.conditions.end_tick, pending.result.end_tick);
        assert_eq!(remix.scope.conditions.tail_seconds, 0.25);
        assert_eq!(plan.graph.mixdown.musical_end_tick, 2_400);
        assert!(matches!(
            remix.options.range,
            RenderRange::EntireArrangement
        ));
        assert!(unknown.err().unwrap().contains("missing"));
        drop(pending);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_remix_range_is_placed_in_the_stems_whatever_the_ppq() {
        // Arrange: the stems cover 1:2 to 2:1 and the Project moves to a PPQ that does not divide
        // theirs.
        let root =
            std::env::temp_dir().join(format!("riffra-remix-{}", riffra_core::new_instance_id()));
        let mut session = session_with_clips();
        let (pending, render_id) = render_stems(
            &root,
            &session,
            RenderRange::TimeSelection {
                start: position("1:2"),
                end: position("2:1"),
            },
        );
        let timebase = ProjectTimebase {
            ppq: 640,
            ..session.arrangement.timebase.clone()
        };
        session.arrangement.update_timebase(timebase).unwrap();
        let mut faster = session.clone();
        faster.arrangement.timebase.tempo_changes[0].bpm = 150.0;
        let prepare = |session: &CreativeSession, range: Option<(&str, &str)>| {
            prepare_remix(
                &root,
                session,
                &WorkState::for_song(session),
                &RenderRemixParams {
                    render_id: render_id.clone(),
                    tracks: Vec::new(),
                    range: range.map(|(start, end)| RenderRange::TimeSelection {
                        start: position(start),
                        end: position(end),
                    }),
                    output_path: None,
                    allow_stale_score: false,
                },
            )
        };

        // Act
        let whole = prepare(&session, None).unwrap();
        let part = prepare(&session, Some(("1:3", "1:4"))).unwrap();
        let outside = prepare(&session, Some(("1:1", "1:3"))).err().unwrap();
        let other_tempo = prepare(&faster, None).err().unwrap();

        // Assert
        let ticks = |remix: &PreparedRemix| {
            let beat = u64::from(remix.session.arrangement.timebase.ppq);
            let conditions = remix.scope.conditions;
            [
                remix.session.arrangement.audio_clips[0].start_tick.0,
                conditions.process_start_tick,
                conditions.start_tick,
                conditions.end_tick,
            ]
            .map(|tick| tick as f64 / beat as f64)
        };
        assert_eq!(ticks(&whole), [1.0, 1.0, 1.0, 4.0]);
        assert_eq!(ticks(&part), [1.0, 1.0, 2.0, 3.0]);
        assert!(outside.contains("covers 1:2 to 2:1"), "{outside}");
        assert!(
            other_tempo.contains("render the stems again"),
            "{other_tempo}"
        );
        drop(pending);
        fs::remove_dir_all(root).unwrap();
    }
}
