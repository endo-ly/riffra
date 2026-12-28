use riffra_api::output::{
    CachedInstrumentUse, ProjectionDiagnostics, RenderCapture, RenderCaptureResult,
    RenderGainReduction, RenderPacing, RenderResult, RenderStem, RenderStemsResult,
};
use riffra_api::params::{CaptureTarget, RenderOptions, RenderRange};
use riffra_catalog::instrument::BuiltInInstrumentCatalog;
use riffra_core::{AssetId, CreativeSession, DeviceId, RevisionNumber, TrackId, WorkState};
use riffra_engine::execution::{ExecutionGraph, project_graph, resolve};
use riffra_host::LibraryDb;
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

mod audition;
mod capture;
mod gain_reduction;
mod history;
mod instrument_cache;
mod measurement;
mod remix;
mod sections;
mod signal_path;
mod worker;

pub(crate) use audition::{
    AuditionCacheCleanup, AuditionRenderContext, audition_output_path, clear_audition_cache,
    remove_audition_cache, render_audition,
};
pub(crate) use history::resolve_levels_render;
pub(crate) use history::{delete_render, export_render, list_renders, resolve_measurement_sources};
pub(crate) use instrument_cache::InstrumentCache;
pub(crate) use remix::{RemixRenderRequest, prepare_remix, render_remix_with_cancellation};
pub(crate) use worker::RenderWorker;

use instrument_cache::CachedInstrument;
use signal_path::{SignalPath, SignalTarget, restrict_to_path, signal_path};

/// Reports whether a render should stop.
type CancelCheck<'a> = dyn Fn() -> bool + Sync + 'a;
/// Runs one engine render.
type RenderCall<'a> =
    dyn Fn(OfflineRenderRequest, &CancelCheck<'_>) -> Result<Vec<String>, String> + Sync + 'a;

/// Platform-independent request for rendering a prepared Execution Graph.
pub(crate) struct OfflineRenderRequest {
    pub(crate) include_end_events: bool,
    pub(crate) tail_seconds: f64,
    pub(crate) graph: ExecutionGraph,
    pub(crate) output: OfflineRenderTarget,
    pub(crate) process_start_tick: u64,
    pub(crate) start_tick: u64,
    pub(crate) end_tick: u64,
    pub(crate) sample_rate: u32,
    pub(crate) block_size: u32,
    pub(crate) normalize: bool,
    pub(crate) render_mode: riffra_core::RenderMode,
}

pub(crate) enum OfflineRenderTarget {
    Mixdown(PathBuf),
    Captures {
        outputs: Vec<(CaptureTarget, PathBuf)>,
        gain_reductions: Vec<(DeviceId, PathBuf)>,
    },
}

const MAX_RENDER_MINUTES: f64 = 30.0;
/// Processing before a range that builds up reverb, dynamics, and held notes.
const PRE_ROLL_SECONDS: f64 = 10.0;
const DEFAULT_OFFLINE_SAMPLE_RATE: u32 = 48_000;
const DEFAULT_OFFLINE_BLOCK_SIZE: u32 = 512;

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct RenderTimebase<'a> {
    timebase: &'a riffra_core::ProjectTimebase,
    start_tick: u64,
    end_tick: u64,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct RenderManifest<'a, T: serde::Serialize> {
    #[serde(flatten)]
    result: &'a T,
    musical_range: RenderTimebase<'a>,
}

struct RenderPlan {
    conditions: SharedRenderConditions,
    graph: ExecutionGraph,
    dependency_warnings: Vec<String>,
    pacing: RenderPacing,
    clip_count: usize,
    source_ids: Vec<AssetId>,
    output_path: PathBuf,
    /// Keeps the cached audio the graph plays on disk.
    _cached_audio: Vec<instrument_cache::EntryLease>,
}

#[derive(Clone, Copy)]
pub(crate) struct SharedRenderConditions {
    /// Tick processing starts from, at or before `start_tick`.
    process_start_tick: u64,
    start_tick: u64,
    end_tick: u64,
    /// Tick the song ends at, wherever the range ends. The mix fade-out follows it.
    song_end_tick: u64,
    tail_seconds: f64,
    block_size: u32,
    sample_rate: u32,
}

impl SharedRenderConditions {
    fn pre_roll_seconds(&self, timebase: &riffra_core::ProjectTimebase) -> f64 {
        timebase.ticks_to_seconds(self.start_tick)
            - timebase.ticks_to_seconds(self.process_start_tick)
    }
}

/// What a render processes and the conditions it runs under.
pub(crate) struct RenderScope {
    path: SignalPath,
    conditions: SharedRenderConditions,
}

struct RenderRequirements<'a> {
    /// Scope fixed by the caller instead of resolved from the options for the Master output.
    scope: Option<&'a RenderScope>,
    allow_silent: bool,
    cache: Option<RenderCacheIo<'a>>,
}

struct RenderCacheIo<'a> {
    instruments: &'a InstrumentCache,
    project_id: &'a str,
    cancelled: Option<&'a AtomicBool>,
    progress: &'a mut dyn FnMut(f32, String),
    render: &'a RenderCall<'a>,
}

/// Immutable inputs captured for one timeline render job.
pub(crate) struct TimelineRenderContext<'a> {
    pub(crate) library_db: LibraryDb,
    pub(crate) built_in_instruments: &'a BuiltInInstrumentCatalog,
    pub(crate) instrument_cache: &'a InstrumentCache,
    pub(crate) session: &'a CreativeSession,
    pub(crate) work: &'a WorkState,
    pub(crate) project_id: Option<&'a str>,
    /// Revision of the session; absent when the session is not a Project revision.
    pub(crate) source_revision: Option<RevisionNumber>,
    pub(crate) created_at_ms: u64,
    pub(crate) options: RenderOptions,
    /// Scope fixed by the caller instead of resolved from `options`.
    pub(crate) scope: Option<&'a RenderScope>,
    /// Warnings about the song, reported with the result.
    pub(crate) song_warnings: Vec<String>,
}

/// Validated Track order and skipped IDs for a stem render request.
pub(crate) struct StemSelection {
    /// Selected Tracks in canonical order.
    pub(crate) track_ids: Vec<TrackId>,
    /// Tracks omitted by an all-Tracks request.
    pub(crate) skipped_track_ids: Vec<TrackId>,
}

/// Immutable project inputs captured for one aligned stem render.
pub(crate) struct StemRenderContext<'a> {
    pub(crate) library_db: LibraryDb,
    /// Instrument resources used to prepare each execution graph.
    pub(crate) built_in_instruments: &'a BuiltInInstrumentCatalog,
    pub(crate) instrument_cache: &'a InstrumentCache,
    /// Canonical session snapshot rendered by the job.
    pub(crate) session: &'a CreativeSession,
    /// Work state captured with the session snapshot.
    pub(crate) work: &'a WorkState,
    /// Project identity captured with the session snapshot.
    pub(crate) project_id: &'a str,
    /// Revision of the session snapshot.
    pub(crate) source_revision: RevisionNumber,
    /// Timestamp used to identify the output directory.
    pub(crate) created_at_ms: u64,
    /// Validated Track selection.
    pub(crate) selection: StemSelection,
    /// Arrangement range shared by every stem.
    pub(crate) range: RenderRange,
    /// Absolute directory for external copies of the completed stem files.
    pub(crate) output_directory: Option<String>,
    /// Warnings about the song, reported with the result.
    pub(crate) song_warnings: Vec<String>,
}

/// Stem metadata and cleanup guard awaiting atomic job completion.
pub(crate) struct PendingRenderStems {
    pub(crate) result: RenderStemsResult,
    pub(crate) output: PendingRenderOutput,
}

/// Capture metadata and cleanup guard awaiting atomic job completion.
pub(crate) struct PendingRenderCapture {
    pub(crate) result: RenderCaptureResult,
    pub(crate) output: PendingRenderOutput,
}

/// Immutable inputs for a single multi-output capture job.
pub(crate) struct CaptureRenderContext<'a> {
    pub(crate) library_db: LibraryDb,
    pub(crate) built_in_instruments: &'a BuiltInInstrumentCatalog,
    pub(crate) instrument_cache: &'a InstrumentCache,
    pub(crate) session: &'a CreativeSession,
    pub(crate) work: &'a WorkState,
    pub(crate) project_id: &'a str,
    pub(crate) source_revision: RevisionNumber,
    pub(crate) created_at_ms: u64,
    pub(crate) params: riffra_api::params::RenderCaptureParams,
    /// Warnings about the song, reported with the result.
    pub(crate) song_warnings: Vec<String>,
}

/// Timeline metadata and cleanup guard awaiting atomic job completion.
pub(crate) struct PendingRenderTimeline {
    pub(crate) result: RenderResult,
    pub(crate) output: PendingRenderOutput,
}

/// Holds generated files and Asset registrations until the owning job completes.
pub(crate) struct PendingRenderOutput {
    library_db: LibraryDb,
    directory: PathBuf,
    registrations: Vec<(AssetId, PathBuf)>,
    external_files: Vec<PathBuf>,
    committed: bool,
}

impl PendingRenderOutput {
    fn register(&mut self, id: AssetId, path: PathBuf) {
        self.registrations.push((id, path));
    }

    /// Keeps the files and registrations after the owning job completes.
    pub(crate) fn commit(&mut self) {
        self.committed = true;
    }
}

impl Drop for PendingRenderOutput {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        for path in &self.external_files {
            if let Err(error) = fs::remove_file(path)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                tracing::error!(%error, path = %path.display(), "render export cleanup failed");
            }
        }
        let mut registrations_removed = true;
        for (id, path) in &self.registrations {
            if let Err(error) = riffra_host::discard_output_registration(
                &self.library_db,
                id,
                &path.to_string_lossy(),
            ) {
                registrations_removed = false;
                tracing::error!(%error, asset_id = %id, "render asset cleanup failed");
            }
        }
        if !registrations_removed {
            return;
        }
        if let Err(error) = fs::remove_dir_all(&self.directory)
            && self.directory.exists()
        {
            tracing::error!(%error, path = %self.directory.display(), "render output cleanup failed");
        }
    }
}

/// How one prepared plan becomes a WAV file.
struct PlanOutput<'a> {
    file: &'a Path,
    include_end_events: bool,
    normalize: bool,
    cancelled: Option<&'a AtomicBool>,
}

/// Runs the worker for `plan` and checks that it produced its output. Shared by
/// timeline renders and rendered auditions.
fn render_plan_output(
    plan: &RenderPlan,
    output: PlanOutput<'_>,
    render: impl FnOnce(OfflineRenderRequest) -> Result<Vec<String>, String>,
) -> Result<Vec<String>, String> {
    let warnings = render(OfflineRenderRequest {
        include_end_events: output.include_end_events,
        tail_seconds: plan.conditions.tail_seconds,
        graph: plan.graph.clone(),
        output: OfflineRenderTarget::Mixdown(output.file.to_path_buf()),
        process_start_tick: plan.conditions.process_start_tick,
        start_tick: plan.conditions.start_tick,
        end_tick: plan.conditions.end_tick,
        sample_rate: plan.conditions.sample_rate,
        block_size: plan.conditions.block_size,
        normalize: output.normalize,
        render_mode: plan.pacing.render_mode,
    })?;
    ensure_render_not_cancelled(output.cancelled)?;
    if !output.file.is_file() {
        return Err("Native Offline Render completed without producing its WAV output.".into());
    }
    Ok(warnings)
}

fn is_set(cancelled: Option<&AtomicBool>) -> bool {
    cancelled.is_some_and(|flag| flag.load(Ordering::Acquire))
}

fn ensure_render_not_cancelled(cancelled: Option<&AtomicBool>) -> Result<(), String> {
    if is_set(cancelled) {
        return Err("render was cancelled".into());
    }
    Ok(())
}

/// Names the pacing a finished render job ran with and why, e.g.
/// `Realtime stem render completed (Vocal Synth, 30 s warm-up).`.
pub(crate) fn completion_message(subject: &str, pacing: &RenderPacing) -> String {
    let mode = match pacing.render_mode {
        riffra_core::RenderMode::Offline => "Offline",
        riffra_core::RenderMode::Realtime => "Realtime",
    };
    if pacing.realtime_plugins.is_empty() {
        return format!("{mode} {subject} completed.");
    }
    format!(
        "{mode} {subject} completed ({}, {} s warm-up).",
        pacing.realtime_plugins.join(", "),
        pacing.plugin_warm_up_seconds
    )
}

pub(crate) fn render_timeline_with_project_cancellation(
    renderer: &RenderWorker,
    context: TimelineRenderContext<'_>,
    cancelled: &AtomicBool,
    progress: impl FnMut(f32, String),
) -> Result<PendingRenderTimeline, String> {
    render_timeline_pending(
        context,
        |request, cancelled| renderer.render_timeline_offline_cancellable(request, cancelled),
        Some(cancelled),
        progress,
    )
}

fn render_timeline_pending(
    context: TimelineRenderContext<'_>,
    render: impl Fn(OfflineRenderRequest, &CancelCheck<'_>) -> Result<Vec<String>, String> + Sync,
    cancelled: Option<&AtomicBool>,
    mut progress: impl FnMut(f32, String),
) -> Result<PendingRenderTimeline, String> {
    let TimelineRenderContext {
        library_db,
        built_in_instruments,
        instrument_cache,
        session,
        work,
        project_id,
        source_revision,
        created_at_ms,
        options,
        scope,
        song_warnings,
    } = context;
    let output_path = options
        .output_path
        .as_deref()
        .map(history::validate_output_file_path)
        .transpose()?;
    let cache = project_id.map(|project_id| RenderCacheIo {
        instruments: instrument_cache,
        project_id,
        cancelled,
        progress: &mut progress,
        render: &render,
    });
    let plan = build_render_plan_with_required(
        &library_db,
        built_in_instruments,
        session,
        work,
        created_at_ms,
        &options,
        RenderRequirements {
            scope,
            allow_silent: false,
            cache,
        },
    )?;
    let directory = plan
        .output_path
        .parent()
        .expect("render output has a parent");
    fs::create_dir_all(directory.parent().expect("render folder has a parent"))
        .and_then(|()| fs::create_dir(directory))
        .map_err(|error| format!("render output folder could not be created: {error}"))?;
    let mut pending = PendingRenderOutput {
        library_db: library_db.clone(),
        directory: directory.to_owned(),
        registrations: Vec::new(),
        external_files: Vec::new(),
        committed: false,
    };

    let mut automation_warnings = render_plan_output(
        &plan,
        PlanOutput {
            file: &plan.output_path,
            include_end_events: matches!(options.range, RenderRange::EntireArrangement),
            normalize: options.normalize,
            cancelled,
        },
        |request| render(request, &|| is_set(cancelled)),
    )?;
    let (_, rendered_frames) = riffra_host::read_wav_metadata(&plan.output_path)?;
    let section_plan = sections::SectionPlan::new(
        &work.markers,
        session
            .score_source
            .as_ref()
            .map(|_| session.arrangement.regions.as_slice()),
        &session.arrangement.timebase,
        plan.conditions.start_tick,
        plan.conditions.end_tick,
        rendered_frames as f64 / f64::from(plan.conditions.sample_rate),
    )?;
    let measurement::MeasuredOutput {
        measurements,
        mastering,
        mut warnings,
    } = measurement::measure_output(
        &plan.output_path,
        plan.conditions.sample_rate,
        session.settings.mixdown.mastering.as_ref(),
        &section_plan,
        cancelled,
    )?;
    warnings.extend(plan.dependency_warnings.iter().cloned());
    warnings.append(&mut automation_warnings);
    warnings.extend(song_warnings);

    let timebase = &session.arrangement.timebase;
    let range_start_ms =
        (timebase.ticks_to_seconds(plan.conditions.start_tick) * 1000.0).round() as u64;
    let range_end_ms = ((timebase.ticks_to_seconds(plan.conditions.end_tick)
        + plan.conditions.tail_seconds)
        * 1000.0)
        .round() as u64;
    let (_, frames) = riffra_host::read_wav_metadata(&plan.output_path)?;
    let range_kind = match &options.range {
        RenderRange::EntireArrangement => "entireArrangement",
        RenderRange::LoopRange => "loopRange",
        RenderRange::TimeSelection { .. } => "timeSelection",
        RenderRange::Section { .. } => "section",
    };
    let (section_name, section_occurrence) = section_identity(&options.range);
    let mut provenance_parameters = serde_json::Map::from_iter([
        (
            "normalize".into(),
            serde_json::Value::Bool(options.normalize),
        ),
        ("rangeKind".into(), serde_json::Value::from(range_kind)),
        (
            "startTick".into(),
            serde_json::Value::from(plan.conditions.start_tick),
        ),
        (
            "endTick".into(),
            serde_json::Value::from(plan.conditions.end_tick),
        ),
    ]);
    if let Some(name) = &section_name {
        provenance_parameters.insert("sectionName".into(), serde_json::Value::from(name.clone()));
    }
    if let Some(occurrence) = section_occurrence {
        provenance_parameters.insert(
            "sectionOccurrence".into(),
            serde_json::Value::from(occurrence),
        );
    }
    let rendered_asset_id = if plan.source_ids.is_empty() {
        // Piano-roll MIDI may be canonical session data without a backing Asset.
        // Register the WAV without inventing a false source relationship.
        riffra_host::register(
            &library_db,
            riffra_core::AssetKind::Audio,
            "Timeline render",
            &plan.output_path.to_string_lossy(),
            None,
        )?
    } else {
        riffra_host::register_derived(
            &library_db,
            &plan.source_ids,
            riffra_core::AssetKind::Audio,
            "Timeline render",
            &plan.output_path.to_string_lossy(),
            riffra_core::ProvenanceOperation::Rendered,
            provenance_parameters,
        )?
    };
    pending.register(rendered_asset_id.clone(), plan.output_path.clone());

    let mut result = RenderResult {
        render_id: render_id(directory),
        measurements,
        warnings,
        mastering,
        asset_id: rendered_asset_id,
        project_id: project_id.map(str::to_owned),
        source_revision,
        created_at_ms: Some(created_at_ms),
        path: plan.output_path.to_string_lossy().into_owned(),
        exported_path: None,
        sample_rate: plan.conditions.sample_rate,
        frames,
        duration_ms: range_end_ms.saturating_sub(range_start_ms),
        clip_count: plan.clip_count,
        range_kind: range_kind.to_owned(),
        range_start_ms,
        range_end_ms,
        normalized: options.normalize,
        track_id: options.track_id,
        section_name,
        section_occurrence,
        pre_roll_seconds: plan
            .conditions
            .pre_roll_seconds(&session.arrangement.timebase),
        pacing: plan.pacing,
        state: "completed".into(),
        message: "Timeline rendered through the same Arrangement Graph used for playback.".into(),
    };
    ensure_render_not_cancelled(cancelled)?;
    if let Some(output_path) = output_path {
        history::copy_files_no_clobber(&[(plan.output_path.clone(), output_path.clone())])?;
        result.exported_path = Some(output_path.to_string_lossy().into_owned());
        pending.external_files.push(output_path);
    }
    let manifest = plan
        .output_path
        .parent()
        .expect("render output always has a parent")
        .join(history::MANIFEST);
    fs::write(
        manifest,
        serde_json::to_vec_pretty(&RenderManifest {
            result: &result,
            musical_range: RenderTimebase {
                timebase: &session.arrangement.timebase,
                start_tick: plan.conditions.start_tick,
                end_tick: plan.conditions.end_tick,
            },
        })
        .map_err(|error| format!("Render manifest could not be encoded: {error}"))?,
    )
    .map_err(|error| format!("Render manifest could not be saved: {error}"))?;
    Ok(PendingRenderTimeline {
        result,
        output: pending,
    })
}

/// Resolves a stem selection before the Host creates a background job.
///
/// # Errors
/// Returns an error if the selection is ambiguous, a Track is unknown or empty,
/// or no Track contains a renderable Clip.
pub(crate) fn select_stem_tracks(
    session: &CreativeSession,
    all_tracks: bool,
    track_ids: &[TrackId],
) -> Result<StemSelection, String> {
    if all_tracks == !track_ids.is_empty() {
        return Err("exactly one of allTracks or trackIds must be provided".into());
    }
    if track_ids
        .iter()
        .any(|track_id| track_id.as_str().trim().is_empty())
    {
        return Err("Track IDs must not be empty".into());
    }
    let requested = track_ids.iter().cloned().collect::<BTreeSet<_>>();
    if requested.len() != track_ids.len() {
        return Err("trackIds contains a duplicate Track ID".into());
    }
    for track_id in track_ids {
        if !session
            .arrangement
            .tracks
            .iter()
            .any(|track| track.id == *track_id)
        {
            return Err(format!("Track is not registered: {track_id}"));
        }
    }

    let contains_clips = |track_id: &TrackId| {
        session
            .arrangement
            .audio_clips
            .iter()
            .any(|clip| clip.track_id == *track_id && !clip.muted)
            || session
                .arrangement
                .midi_clips
                .iter()
                .any(|clip| clip.track_id == *track_id && !clip.muted)
    };
    if !all_tracks {
        for track_id in track_ids {
            if !contains_clips(track_id) {
                return Err(format!("Track has no renderable Clips: {track_id}"));
            }
        }
    }
    let selected = session
        .arrangement
        .tracks
        .iter()
        .filter(|track| (all_tracks || requested.contains(&track.id)) && contains_clips(&track.id))
        .map(|track| track.id.clone())
        .collect::<Vec<_>>();
    let skipped = if all_tracks {
        session
            .arrangement
            .tracks
            .iter()
            .filter(|track| !contains_clips(&track.id))
            .map(|track| track.id.clone())
            .collect()
    } else {
        Vec::new()
    };
    if selected.is_empty() {
        return Err("No Tracks contain renderable Clips.".into());
    }
    Ok(StemSelection {
        track_ids: selected,
        skipped_track_ids: skipped,
    })
}

fn shared_render_conditions(
    session: &CreativeSession,
    work: &WorkState,
    range: &RenderRange,
    path: &SignalPath,
) -> Result<SharedRenderConditions, String> {
    let (start_tick, end_tick) = resolve_range(session, work, range)?;
    let tail_seconds = if matches!(range, RenderRange::EntireArrangement) {
        work.render.tail_seconds
    } else {
        0.0
    };
    render_conditions(session, work, start_tick, end_tick, tail_seconds, path)
}

/// Validates one render range given in ticks and fills in its execution
/// conditions. The sample rate follows the whole mix and the pre-roll follows `path`.
fn render_conditions(
    session: &CreativeSession,
    work: &WorkState,
    start_tick: u64,
    end_tick: u64,
    tail_seconds: f64,
    path: &SignalPath,
) -> Result<SharedRenderConditions, String> {
    let duration_minutes = (session.arrangement.timebase.ticks_to_seconds(end_tick)
        - session.arrangement.timebase.ticks_to_seconds(start_tick)
        + tail_seconds)
        / 60.0;
    if !duration_minutes.is_finite()
        || duration_minutes <= 0.0
        || duration_minutes > MAX_RENDER_MINUTES
    {
        return Err(format!(
            "Timeline render must have a positive duration of at most {MAX_RENDER_MINUTES:.0} minutes."
        ));
    }

    let audible_tracks = signal_path(session, work, &[SignalTarget::Master]).tracks;
    let source_sample_rate = session
        .arrangement
        .audio_clips
        .iter()
        .find(|clip| !clip.muted && audible_tracks.contains(&clip.track_id))
        .map_or(DEFAULT_OFFLINE_SAMPLE_RATE, |clip| clip.source_sample_rate);
    Ok(SharedRenderConditions {
        process_start_tick: process_start_tick(session, path, start_tick),
        start_tick,
        end_tick,
        song_end_tick: riffra_core::entire_arrangement_end_tick(session),
        tail_seconds,
        block_size: work.render.block_size.unwrap_or(DEFAULT_OFFLINE_BLOCK_SIZE),
        sample_rate: work.render.sample_rate.unwrap_or(source_sample_rate),
    })
}

/// Tick a render of a range starting at `start_tick` processes from: the pre-roll before the
/// range, extended to the onset of the earliest note already sounding there.
fn process_start_tick(session: &CreativeSession, path: &SignalPath, start_tick: u64) -> u64 {
    let arrangement = &session.arrangement;
    let timebase = &arrangement.timebase;
    let pre_roll_start = timebase
        .seconds_to_ticks(timebase.ticks_to_seconds(start_tick) - PRE_ROLL_SECONDS)
        .0
        .min(start_tick);
    arrangement
        .midi_clips
        .iter()
        .filter(|clip| !clip.muted && path.tracks.contains(&clip.track_id))
        .filter_map(|clip| earliest_sounding_onset(clip, pre_roll_start))
        .fold(pre_roll_start, u64::min)
}

/// Onset of the earliest note of `clip` that started before `tick` and still sounds there.
fn earliest_sounding_onset(clip: &riffra_core::MidiClip, tick: u64) -> Option<u64> {
    let elapsed = tick.checked_sub(clip.start_tick.0)?;
    let local = if clip.loop_enabled {
        elapsed.checked_rem(clip.duration_ticks)?
    } else {
        elapsed
    };
    let pass_start = tick - local;
    clip.notes
        .iter()
        .filter(|note| {
            let end = note
                .start_tick
                .0
                .saturating_add(note.duration_ticks)
                .min(clip.duration_ticks);
            note.start_tick.0 < local && local < end
        })
        .map(|note| pass_start + note.start_tick.0)
        .min()
}

/// Renders selected Tracks to one aligned stem set while allowing cancellation
/// before the result is committed as a completed job.
///
/// # Errors
/// Returns an error when the range, render plan, WAV output, Asset registration,
/// or manifest cannot be completed.
pub(crate) fn render_stems_with_cancellation(
    renderer: &RenderWorker,
    context: StemRenderContext<'_>,
    cancelled: &AtomicBool,
    progress: impl FnMut(f32, String),
) -> Result<PendingRenderStems, String> {
    render_stems_pending(
        context,
        |request, cancelled| renderer.render_timeline_offline_cancellable(request, cancelled),
        Some(cancelled),
        progress,
    )
}

/// The ID of a managed Render is the name of its directory under `renders/`.
fn render_id(directory: &Path) -> String {
    directory
        .file_name()
        .expect("managed render has an id")
        .to_string_lossy()
        .into_owned()
}

fn stem_filename(index: usize, name: &str) -> String {
    output_filename("stem", index, name, "wav")
}

fn output_filename(prefix: &str, index: usize, name: &str, extension: &str) -> String {
    // Bound UTF-16 length as well as UTF-8 length so the component stays portable.
    let mut safe = String::new();
    for ch in name.chars() {
        let ch = if ch.is_control()
            || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
        {
            '_'
        } else {
            ch
        };
        if safe.len() + ch.len_utf8() > 120 {
            break;
        }
        safe.push(ch);
    }
    let safe = safe.trim_matches(|ch: char| ch == '.' || ch.is_whitespace());
    let safe = if safe.is_empty() { "Track" } else { safe };
    format!("{prefix}-{index:03}-{safe}.{extension}")
}

fn capture_scope(
    session: &CreativeSession,
    work: &WorkState,
    resolved: &capture::ResolvedCapture,
    range: &RenderRange,
) -> Result<RenderScope, String> {
    let path = signal_path(
        session,
        work,
        &resolved.signal_targets(&session.arrangement),
    );
    let conditions = shared_render_conditions(session, work, range, &path)?;
    Ok(RenderScope { path, conditions })
}

pub(crate) fn validate_capture_params(
    session: &CreativeSession,
    work: &WorkState,
    params: &riffra_api::params::RenderCaptureParams,
) -> Result<(), String> {
    capture_scope(
        session,
        work,
        &capture::resolve_capture(session, work, params)?,
        &params.range,
    )?;
    if let Some(directory) = &params.output_directory {
        history::validate_output_directory(directory)?;
    }
    Ok(())
}

/// Renders selected outputs with one immutable graph and a shared cleanup guard.
pub(crate) fn render_capture_with_cancellation(
    renderer: &RenderWorker,
    context: CaptureRenderContext<'_>,
    cancelled: &AtomicBool,
    progress: impl FnMut(f32, String),
) -> Result<PendingRenderCapture, String> {
    render_capture_pending(
        context,
        |request, cancelled| renderer.render_timeline_offline_cancellable(request, cancelled),
        Some(cancelled),
        progress,
    )
}

fn render_capture_pending(
    context: CaptureRenderContext<'_>,
    render: impl Fn(OfflineRenderRequest, &CancelCheck<'_>) -> Result<Vec<String>, String> + Sync,
    cancelled: Option<&AtomicBool>,
    mut progress: impl FnMut(f32, String),
) -> Result<PendingRenderCapture, String> {
    let CaptureRenderContext {
        library_db,
        built_in_instruments,
        instrument_cache,
        session,
        work,
        project_id,
        source_revision,
        created_at_ms,
        params,
        song_warnings,
    } = context;
    let resolved = capture::resolve_capture(session, work, &params)?;
    let external = params
        .output_directory
        .as_deref()
        .map(history::validate_output_directory)
        .transpose()?;
    let scope = capture_scope(session, work, &resolved, &params.range)?;
    let conditions = scope.conditions;
    let options = RenderOptions {
        range: params.range.clone(),
        normalize: false,
        track_id: None,
        render_mode: None,
        output_path: None,
    };
    let cache = RenderCacheIo {
        instruments: instrument_cache,
        project_id,
        cancelled,
        progress: &mut progress,
        render: &render,
    };
    let plan = build_render_plan_with_required(
        &library_db,
        built_in_instruments,
        session,
        work,
        created_at_ms,
        &options,
        RenderRequirements {
            scope: Some(&scope),
            allow_silent: true,
            cache: Some(cache),
        },
    )?;
    ensure_effects_available(&plan.graph, resolved.observed_effects())?;
    let directory = plan
        .output_path
        .parent()
        .expect("render output has a parent")
        .to_path_buf();
    fs::create_dir_all(directory.parent().expect("render directory has a parent"))
        .and_then(|()| fs::create_dir(&directory))
        .map_err(|error| format!("render output folder could not be created: {error}"))?;
    let mut pending = PendingRenderOutput {
        library_db: library_db.clone(),
        directory: directory.clone(),
        registrations: Vec::new(),
        external_files: Vec::new(),
        committed: false,
    };
    let arrangement = &session.arrangement;
    let outputs = resolved
        .targets
        .into_iter()
        .enumerate()
        .map(|(index, target)| {
            let name = capture::target_name(arrangement, &target)?;
            let path = directory.join(output_filename("capture", index + 1, &name, "wav"));
            Ok((target, name, path))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let traces = resolved
        .gain_reductions
        .into_iter()
        .enumerate()
        .map(|(index, device_id)| {
            let name = capture::effect_name(arrangement, &device_id)?;
            let path = directory.join(output_filename("gain-reduction", index + 1, &name, "json"));
            Ok((device_id, name, path))
        })
        .collect::<Result<Vec<_>, String>>()?;
    if let Some(external) = &external {
        for path in outputs
            .iter()
            .map(|(_, _, path)| path)
            .chain(traces.iter().map(|(_, _, path)| path))
        {
            history::ensure_output_absent(
                &external.join(path.file_name().expect("capture output has a file name")),
            )?;
        }
        history::ensure_output_absent(&external.join(history::MANIFEST))?;
    }
    let request_outputs = outputs
        .iter()
        .map(|(target, _, path)| (target.clone(), path.clone()))
        .collect();
    let request_traces = traces
        .iter()
        .map(|(device_id, _, path)| (device_id.clone(), path.clone()))
        .collect();
    progress(0.0, format!("rendering {} captures", outputs.len()));
    let automation_warnings = render(
        OfflineRenderRequest {
            include_end_events: matches!(params.range, RenderRange::EntireArrangement),
            tail_seconds: plan.conditions.tail_seconds,
            graph: plan.graph,
            output: OfflineRenderTarget::Captures {
                outputs: request_outputs,
                gain_reductions: request_traces,
            },
            process_start_tick: plan.conditions.process_start_tick,
            start_tick: plan.conditions.start_tick,
            end_tick: plan.conditions.end_tick,
            sample_rate: plan.conditions.sample_rate,
            block_size: plan.conditions.block_size,
            normalize: false,
            render_mode: plan.pacing.render_mode,
        },
        &|| is_set(cancelled),
    )?;
    let mut frames = None;
    for (_, _, path) in &outputs {
        let (rate, count) = riffra_host::read_wav_metadata(path)?;
        if rate != conditions.sample_rate || frames.is_some_and(|expected| expected != count) {
            return Err(
                "capture WAVs do not share the requested sample rate and frame count".into(),
            );
        }
        frames = Some(count);
    }
    let frames = frames.ok_or("capture produced no output")?;
    let section_plan = sections::SectionPlan::new(
        &work.markers,
        session
            .score_source
            .as_ref()
            .map(|_| arrangement.regions.as_slice()),
        &arrangement.timebase,
        conditions.start_tick,
        conditions.end_tick,
        frames as f64 / f64::from(conditions.sample_rate),
    )?;
    let gain_reductions = traces
        .into_iter()
        .map(|(device_id, name, path)| {
            let trace =
                gain_reduction::read_trace(&path, &device_id, conditions.sample_rate, frames)?;
            Ok(RenderGainReduction {
                summary: gain_reduction::summarize(&trace)?,
                score_sections: gain_reduction::summarize_sections(&trace, &section_plan),
                device_id,
                name,
                path: path.to_string_lossy().into_owned(),
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let total = outputs.len();
    progress(0.0, format!("measuring {total} captures"));
    let capture_paths = outputs
        .iter()
        .map(|(_, _, path)| path.as_path())
        .collect::<Vec<_>>();
    let measured_outputs = match measurement::measure_outputs_parallel(
        &capture_paths,
        conditions.sample_rate,
        &section_plan,
        cancelled,
    ) {
        Ok(outputs) => outputs,
        Err((_, error)) => {
            ensure_render_not_cancelled(cancelled)?;
            return Err(error);
        }
    };
    let mut captures = Vec::with_capacity(total);
    for (index, ((target, name, path), measured)) in
        outputs.into_iter().zip(measured_outputs).enumerate()
    {
        ensure_render_not_cancelled(cancelled)?;
        progress(
            (index + 1) as f32 / total as f32,
            format!("measured capture {}/{total}: {name}", index + 1),
        );
        let measurement::MeasuredOutput {
            measurements,
            mut warnings,
            mastering: _,
        } = measured;
        warnings.extend(plan.dependency_warnings.iter().cloned());
        warnings.extend(automation_warnings.iter().cloned());
        let parameters = serde_json::Map::from_iter([
            (
                "target".into(),
                serde_json::to_value(&target).map_err(|error| error.to_string())?,
            ),
            ("startTick".into(), conditions.start_tick.into()),
            ("endTick".into(), conditions.end_tick.into()),
        ]);
        let asset_id = if plan.source_ids.is_empty() {
            riffra_host::register(
                &library_db,
                riffra_core::AssetKind::Audio,
                &format!("{name} capture"),
                &path.to_string_lossy(),
                None,
            )?
        } else {
            riffra_host::register_derived(
                &library_db,
                &plan.source_ids,
                riffra_core::AssetKind::Audio,
                &format!("{name} capture"),
                &path.to_string_lossy(),
                riffra_core::ProvenanceOperation::Rendered,
                parameters,
            )?
        };
        pending.register(asset_id.clone(), path.clone());
        captures.push(RenderCapture {
            bus_kind: capture::bus_kind(arrangement, &target),
            target,
            name,
            asset_id,
            path: path.to_string_lossy().into_owned(),
            measurements,
            warnings,
        });
    }
    ensure_render_not_cancelled(cancelled)?;
    let mut result = RenderCaptureResult {
        render_id: render_id(&directory),
        project_id: project_id.to_owned(),
        created_at_ms,
        source_revision,
        sample_rate: conditions.sample_rate,
        start_tick: conditions.start_tick,
        end_tick: conditions.end_tick,
        frames,
        captures,
        gain_reductions,
        warnings: song_warnings,
        exported_directory: None,
        pre_roll_seconds: plan
            .conditions
            .pre_roll_seconds(&session.arrangement.timebase),
        pacing: plan.pacing,
    };
    if let Some(external) = &external {
        result.exported_directory = Some(external.to_string_lossy().into_owned());
    }
    fs::write(
        directory.join(history::MANIFEST),
        serde_json::to_vec_pretty(&RenderManifest {
            result: &result,
            musical_range: RenderTimebase {
                timebase: &session.arrangement.timebase,
                start_tick: conditions.start_tick,
                end_tick: conditions.end_tick,
            },
        })
        .map_err(|error| format!("render manifest could not be encoded: {error}"))?,
    )
    .map_err(|error| format!("render manifest could not be saved: {error}"))?;
    if let Some(external) = &external {
        let copies = history::external_copies(
            &directory,
            result
                .captures
                .iter()
                .map(|capture| &capture.path)
                .chain(
                    result
                        .gain_reductions
                        .iter()
                        .map(|reduction| &reduction.path),
                )
                .map(PathBuf::from),
            external,
        )?;
        history::copy_files_no_clobber(&copies)?;
        pending.external_files = copies
            .into_iter()
            .map(|(_, destination)| destination)
            .collect();
    }
    Ok(PendingRenderCapture {
        result,
        output: pending,
    })
}

/// Requires every observed effect to have survived projection, which omits effects whose plugin
/// is missing.
fn ensure_effects_available<'a>(
    graph: &ExecutionGraph,
    observed: impl IntoIterator<Item = &'a DeviceId>,
) -> Result<(), String> {
    let available = graph
        .tracks
        .iter()
        .flat_map(|track| &track.effects)
        .chain(graph.mixer.buses.iter().flat_map(|bus| &bus.effects))
        .chain(&graph.mixer.master_effects)
        .map(|effect| effect.id())
        .collect::<BTreeSet<_>>();
    match observed
        .into_iter()
        .find(|id| !available.contains(id.as_str()))
    {
        Some(id) => Err(format!(
            "capture effect '{id}' is unavailable: its plugin is missing"
        )),
        None => Ok(()),
    }
}

/// Returns the work state stems render with: no channel is soloed and the selected Tracks are
/// not muted.
fn stem_work(session: &CreativeSession, work: &WorkState, selected: &[TrackId]) -> WorkState {
    let mut stem_work = work.clone();
    for track in &session.arrangement.tracks {
        stem_work.track_mut(&track.id).solo = false;
    }
    for bus in &session.arrangement.mixer.buses {
        stem_work.bus_mut(&bus.id).solo = false;
    }
    for track_id in selected {
        stem_work.track_mut(track_id).muted = false;
    }
    stem_work
}

fn render_stems_pending(
    context: StemRenderContext<'_>,
    render: impl Fn(OfflineRenderRequest, &CancelCheck<'_>) -> Result<Vec<String>, String> + Sync,
    cancelled: Option<&AtomicBool>,
    mut progress: impl FnMut(f32, String),
) -> Result<PendingRenderStems, String> {
    let StemRenderContext {
        library_db,
        built_in_instruments,
        instrument_cache,
        session,
        work,
        project_id,
        source_revision,
        created_at_ms,
        selection,
        range,
        output_directory,
        song_warnings,
    } = context;
    let data_root = library_db.data_root();
    let output_directory = output_directory
        .as_deref()
        .map(history::validate_output_directory)
        .transpose()?;
    let render_work = stem_work(session, work, &selection.track_ids);
    let targets = selection
        .track_ids
        .iter()
        .cloned()
        .map(SignalTarget::Track)
        .collect::<Vec<_>>();
    let path = signal_path(session, &render_work, &targets);
    let conditions = shared_render_conditions(session, work, &range, &path)?;
    let scope = RenderScope { path, conditions };
    ensure_render_not_cancelled(cancelled)?;
    let directory = data_root.join("renders").join(format!(
        "render-{created_at_ms}-{}",
        riffra_core::new_instance_id()
    ));
    let selected_tracks = selection
        .track_ids
        .iter()
        .map(|track_id| {
            session
                .arrangement
                .tracks
                .iter()
                .find(|track| track.id == *track_id)
                .ok_or_else(|| format!("Track is not registered: {track_id}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if let Some(output_directory) = &output_directory {
        for (index, track) in selected_tracks.iter().enumerate() {
            history::ensure_output_absent(
                &output_directory.join(stem_filename(index + 1, &track.name)),
            )?;
        }
        history::ensure_output_absent(&output_directory.join(history::MANIFEST))?;
    }

    fs::create_dir_all(directory.parent().expect("render directory has a parent"))
        .and_then(|()| fs::create_dir(&directory))
        .map_err(|error| format!("render output folder could not be created: {error}"))?;
    let mut pending = PendingRenderOutput {
        library_db: library_db.clone(),
        directory: directory.clone(),
        registrations: Vec::with_capacity(selected_tracks.len()),
        external_files: Vec::new(),
        committed: false,
    };
    let mut completed = Vec::with_capacity(selected_tracks.len());
    let mut frames = None;
    let mut section_plan = None;

    let total = selected_tracks.len();
    progress(0.0, format!("starting {total} stems"));

    let options = RenderOptions {
        range: range.clone(),
        normalize: false,
        track_id: None,
        render_mode: None,
        output_path: None,
    };
    let cache = RenderCacheIo {
        instruments: instrument_cache,
        project_id,
        cancelled,
        progress: &mut progress,
        render: &render,
    };
    let plan = build_render_plan_with_required(
        &library_db,
        built_in_instruments,
        session,
        &render_work,
        created_at_ms,
        &options,
        RenderRequirements {
            scope: Some(&scope),
            allow_silent: false,
            cache: Some(cache),
        },
    )?;
    let outputs = selected_tracks
        .iter()
        .enumerate()
        .map(|(index, track)| {
            (
                CaptureTarget::Track {
                    id: track.id.clone(),
                },
                directory.join(stem_filename(index + 1, &track.name)),
            )
        })
        .collect::<Vec<_>>();
    progress(0.0, format!("rendering {total} stems"));
    let automation_warnings = render(
        OfflineRenderRequest {
            include_end_events: matches!(&range, RenderRange::EntireArrangement),
            tail_seconds: plan.conditions.tail_seconds,
            graph: plan.graph,
            output: OfflineRenderTarget::Captures {
                outputs: outputs.clone(),
                gain_reductions: Vec::new(),
            },
            process_start_tick: plan.conditions.process_start_tick,
            start_tick: plan.conditions.start_tick,
            end_tick: plan.conditions.end_tick,
            sample_rate: plan.conditions.sample_rate,
            block_size: plan.conditions.block_size,
            normalize: false,
            render_mode: plan.pacing.render_mode,
        },
        &|| is_set(cancelled),
    )
    .map_err(|e| format!("stem rendering failed: {e}"))?;
    for (index, track) in selected_tracks.iter().enumerate() {
        ensure_render_not_cancelled(cancelled)?;
        let output_path = &outputs[index].1;
        if !output_path.is_file() {
            return Err(format!(
                "stem {} ({}) rendering completed without wav output",
                track.name, track.id
            ));
        }
        let (sample_rate, stem_frames) =
            riffra_host::read_wav_metadata(output_path).map_err(|e| {
                format!(
                    "stem {} ({}) wav validation failed: {e}",
                    track.name, track.id
                )
            })?;
        if sample_rate != conditions.sample_rate {
            return Err(format!(
                "stem {} ({}) wav validation failed: expected sample rate {}, got {sample_rate}",
                track.name, track.id, conditions.sample_rate
            ));
        }
        if frames.is_some_and(|expected| expected != stem_frames) {
            return Err(format!(
                "stem {} ({}) wav validation failed: stems do not have a shared frame count",
                track.name, track.id
            ));
        }
        frames = Some(stem_frames);
        if section_plan.is_none() {
            let plan = sections::SectionPlan::new(
                &work.markers,
                session
                    .score_source
                    .as_ref()
                    .map(|_| session.arrangement.regions.as_slice()),
                &session.arrangement.timebase,
                conditions.start_tick,
                conditions.end_tick,
                stem_frames as f64 / f64::from(sample_rate),
            )?;
            section_plan = Some(plan);
        }
    }
    let section_plan = section_plan.as_ref().ok_or("No stems were rendered.")?;
    progress(0.0, format!("measuring {total} stems"));
    let stem_paths = outputs
        .iter()
        .map(|(_, path)| path.as_path())
        .collect::<Vec<_>>();
    let measured_outputs = match measurement::measure_outputs_parallel(
        &stem_paths,
        conditions.sample_rate,
        section_plan,
        cancelled,
    ) {
        Ok(outputs) => outputs,
        Err((index, error)) => {
            ensure_render_not_cancelled(cancelled)?;
            let track = selected_tracks[index];
            return Err(format!(
                "stem {} ({}) measurement failed: {error}",
                track.name, track.id
            ));
        }
    };
    for (index, (track, measured)) in selected_tracks
        .into_iter()
        .zip(measured_outputs)
        .enumerate()
    {
        ensure_render_not_cancelled(cancelled)?;
        let output_path = &outputs[index].1;
        let measurement::MeasuredOutput {
            measurements,
            mut warnings,
            mastering: _,
        } = measured;
        warnings.extend(plan.dependency_warnings.iter().cloned());
        warnings.extend(automation_warnings.iter().cloned());
        completed.push((
            track,
            stem_source_ids(session, &render_work, &track.id),
            output_path.clone(),
            measurements,
            warnings,
        ));
        progress(
            (index + 1) as f32 / total as f32,
            format!("completed {}/{} stems", index + 1, total),
        );
    }

    ensure_render_not_cancelled(cancelled)?;
    let kind = match &range {
        RenderRange::EntireArrangement => "entireArrangement",
        RenderRange::LoopRange => "loopRange",
        RenderRange::TimeSelection { .. } => "timeSelection",
        RenderRange::Section { .. } => "section",
    };
    let (section_name, section_occurrence) = section_identity(&range);
    let mut stems = Vec::with_capacity(completed.len());
    for (track, source_ids, output_path, measurements, warnings) in completed {
        ensure_render_not_cancelled(cancelled)?;
        let mut parameters = serde_json::Map::from_iter([
            ("rangeKind".into(), serde_json::Value::from(kind)),
            (
                "startTick".into(),
                serde_json::Value::from(conditions.start_tick),
            ),
            (
                "endTick".into(),
                serde_json::Value::from(conditions.end_tick),
            ),
            (
                "trackId".into(),
                serde_json::Value::from(track.id.to_string()),
            ),
        ]);
        if let Some(name) = &section_name {
            parameters.insert("sectionName".into(), serde_json::Value::from(name.clone()));
        }
        if let Some(occurrence) = section_occurrence {
            parameters.insert(
                "sectionOccurrence".into(),
                serde_json::Value::from(occurrence),
            );
        }
        let asset_id = if source_ids.is_empty() {
            riffra_host::register(
                &library_db,
                riffra_core::AssetKind::Audio,
                &format!("{} stem", track.name),
                &output_path.to_string_lossy(),
                None,
            )?
        } else {
            riffra_host::register_derived(
                &library_db,
                &source_ids,
                riffra_core::AssetKind::Audio,
                &format!("{} stem", track.name),
                &output_path.to_string_lossy(),
                riffra_core::ProvenanceOperation::Rendered,
                parameters,
            )?
        };
        pending.register(asset_id.clone(), output_path.clone());
        stems.push(RenderStem {
            measurements,
            warnings,
            track_id: track.id.clone(),
            track_name: track.name.clone(),
            asset_id,
            path: output_path.to_string_lossy().into_owned(),
            gain_db: track.gain_db,
            pan: track.pan,
            output_bus_id: track.output_bus_id.clone(),
        });
    }

    let frames = frames.ok_or("No stems were rendered.")?;
    let mut result = RenderStemsResult {
        render_id: render_id(&directory),
        directory: directory.to_string_lossy().into_owned(),
        exported_directory: None,
        project_id: project_id.to_owned(),
        created_at_ms: Some(created_at_ms),
        source_revision,
        sample_rate: conditions.sample_rate,
        start_tick: conditions.start_tick,
        end_tick: conditions.end_tick,
        range_kind: kind.to_owned(),
        frames,
        stems,
        skipped_track_ids: selection.skipped_track_ids,
        warnings: song_warnings,
        section_name,
        section_occurrence,
        pre_roll_seconds: plan
            .conditions
            .pre_roll_seconds(&session.arrangement.timebase),
        pacing: plan.pacing,
    };
    ensure_render_not_cancelled(cancelled)?;
    if let Some(output_directory) = &output_directory {
        result.exported_directory = Some(output_directory.to_string_lossy().into_owned());
    }
    fs::write(
        directory.join(history::MANIFEST),
        serde_json::to_vec_pretty(&RenderManifest {
            result: &result,
            musical_range: RenderTimebase {
                timebase: &session.arrangement.timebase,
                start_tick: conditions.start_tick,
                end_tick: conditions.end_tick,
            },
        })
        .map_err(|error| format!("Render manifest could not be encoded: {error}"))?,
    )
    .map_err(|error| format!("Render manifest could not be saved: {error}"))?;
    if let Some(output_directory) = &output_directory {
        let copies = history::external_copies(
            &directory,
            result.stems.iter().map(|stem| PathBuf::from(&stem.path)),
            output_directory,
        )?;
        history::copy_files_no_clobber(&copies)?;
        pending.external_files = copies
            .into_iter()
            .map(|(_, destination)| destination)
            .collect();
    }
    Ok(PendingRenderStems {
        result,
        output: pending,
    })
}

fn stem_source_ids(
    session: &CreativeSession,
    work: &WorkState,
    track_id: &TrackId,
) -> Vec<AssetId> {
    let tracks = signal_path(session, work, &[SignalTarget::Track(track_id.clone())]).tracks;
    let arrangement = &session.arrangement;
    arrangement
        .audio_clips
        .iter()
        .filter(|clip| !clip.muted && tracks.contains(&clip.track_id))
        .map(|clip| clip.asset_id.clone())
        .chain(
            arrangement
                .midi_clips
                .iter()
                .filter(|clip| !clip.muted && tracks.contains(&clip.track_id))
                .filter_map(|clip| clip.asset_id.clone()),
        )
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn pre_fx_mini_session(
    session: &CreativeSession,
    target: &instrument_cache::CachedTrackSpec,
) -> Result<(CreativeSession, WorkState), String> {
    let CreativeSession {
        session_id,
        updated_at_ms,
        project_name,
        score_source: _,
        arrangement,
        settings,
    } = session;
    let riffra_core::SessionSettings {
        mixdown: _,
        master_db: _,
    } = settings;
    let riffra_core::MixdownSettings {
        musical_end_tick: _,
        fade_out_seconds: _,
        mastering: _,
    } = &settings.mixdown;
    let riffra_core::Arrangement {
        revision,
        timebase,
        tracks,
        mixer,
        audio_clips: _,
        midi_clips,
        automation_lanes,
        regions: _,
        harmony_events: _,
        recording_sessions: _,
        recording_passes: _,
        takes: _,
    } = arrangement;
    let riffra_core::Mixer {
        master_effects: _,
        buses: _,
        sends: _,
        sidechain_sends: _,
    } = mixer;
    let Some(source_track) = tracks.iter().find(|track| track.id == target.track_id) else {
        return Err(format!("Track is not registered: {}", target.track_id));
    };
    let riffra_core::Track {
        id,
        name,
        kind,
        gain_db: _,
        pan: _,
        instrument,
        effects: _,
        output_bus_id: _,
        pan_law: _,
        external_audio_source_track_ids: _,
        score_instrument: _,
    } = source_track;
    let Some(instrument_id) = instrument.as_ref().map(|instrument| instrument.id.clone()) else {
        return Err(format!(
            "Track has no Instrument to cache: {}",
            target.track_id
        ));
    };
    let mini_track = riffra_core::Track {
        id: id.clone(),
        name: name.clone(),
        kind: *kind,
        gain_db: 0.0,
        pan: 0.0,
        instrument: instrument.clone(),
        effects: Vec::new(),
        output_bus_id: None,
        pan_law: riffra_core::PanLaw::UnityCenterStereo,
        external_audio_source_track_ids: Vec::new(),
        score_instrument: None,
    };
    let mini_arrangement = riffra_core::Arrangement {
        revision: *revision,
        timebase: timebase.clone(),
        tracks: vec![mini_track],
        mixer: riffra_core::Mixer {
            master_effects: Vec::new(),
            buses: Vec::new(),
            sends: Vec::new(),
            sidechain_sends: Vec::new(),
        },
        audio_clips: Vec::new(),
        midi_clips: midi_clips
            .iter()
            .filter(|clip| clip.track_id == target.track_id)
            .cloned()
            .collect(),
        automation_lanes: automation_lanes
            .iter()
            .filter(|lane| {
                matches!(
                    &lane.target,
                    riffra_core::AutomationTarget::DeviceParameter { device_id, .. }
                        if *device_id == instrument_id
                )
            })
            .cloned()
            .collect(),
        regions: Vec::new(),
        harmony_events: Vec::new(),
        recording_sessions: Vec::new(),
        recording_passes: Vec::new(),
        takes: Vec::new(),
    };
    let mini = riffra_core::CreativeSession {
        session_id: session_id.clone(),
        updated_at_ms: *updated_at_ms,
        project_name: project_name.clone(),
        score_source: None,
        arrangement: mini_arrangement,
        settings: riffra_core::SessionSettings {
            mixdown: riffra_core::MixdownSettings {
                musical_end_tick: target.range.end_tick,
                fade_out_seconds: 0.0,
                mastering: None,
            },
            master_db: 0.0,
        },
    };
    let mut work = WorkState::for_song(&mini);
    work.render.tail_seconds = target.range.synthesis_tail_seconds;
    work.render.sample_rate = Some(target.range.sample_rate);
    Ok((mini, work))
}

/// Renders the Pre-FX audio of one Track instrument to `destination` in wall-clock time.
fn synthesize_track_instrument(
    library_db: &LibraryDb,
    built_in_instruments: &BuiltInInstrumentCatalog,
    session: &CreativeSession,
    block_size: u32,
    target: &instrument_cache::CachedTrackSpec,
    destination: &Path,
    render: impl FnOnce(OfflineRenderRequest) -> Result<Vec<String>, String>,
) -> Result<(), String> {
    let (mini_session, mini_work) = pre_fx_mini_session(session, target)?;
    let resources = resolve(library_db, built_in_instruments, &mini_session)?;
    let (mut graph, diagnostics) = project_graph(&mini_session, &mini_work, &resources)?;
    validate_render_dependencies(&mini_session, &diagnostics)?;
    if !graph
        .tracks
        .iter()
        .any(|track| track.id == target.track_id && track.instrument.is_some())
    {
        return Err(format!(
            "Track Instrument could not be loaded for the cache: {}",
            target.track_id
        ));
    }
    graph.mixdown.plugin_warm_up_seconds = target.warm_up_seconds;
    let range = &target.range;
    render(OfflineRenderRequest {
        include_end_events: true,
        tail_seconds: range.synthesis_tail_seconds,
        graph,
        output: OfflineRenderTarget::Mixdown(destination.to_path_buf()),
        process_start_tick: range.synthesis_start_tick,
        start_tick: range.synthesis_start_tick,
        end_tick: range.end_tick,
        sample_rate: range.sample_rate,
        block_size,
        normalize: false,
        render_mode: riffra_core::RenderMode::Realtime,
    })?;
    Ok(())
}

fn provide_cached_instruments(
    library_db: &LibraryDb,
    built_in_instruments: &BuiltInInstrumentCatalog,
    session: &CreativeSession,
    conditions: &SharedRenderConditions,
    requested_mode: Option<riffra_core::RenderMode>,
    cache: RenderCacheIo<'_>,
) -> Result<Vec<CachedInstrument>, String> {
    let targets = instrument_cache::cache_targets(session, library_db.data_root(), conditions)?;
    if targets.is_empty() {
        return Ok(Vec::new());
    }
    let project_dir = riffra_host::ProjectStore::new(library_db.clone())
        .project_directory(cache.project_id)
        .map_err(|error| {
            format!(
                "Project directory could not be resolved for the Track Instrument cache: {error}"
            )
        })?;
    cache.instruments.provide(
        &project_dir,
        &targets,
        requested_mode,
        &|| is_set(cache.cancelled),
        cache.progress,
        &|target, destination, cancelled| {
            synthesize_track_instrument(
                library_db,
                built_in_instruments,
                session,
                conditions.block_size,
                target,
                destination,
                |request| (cache.render)(request, cancelled),
            )
        },
    )
}

fn build_render_plan(
    library_db: &LibraryDb,
    built_in_instruments: &BuiltInInstrumentCatalog,
    session: &CreativeSession,
    work: &WorkState,
    created_at_ms: u64,
    options: &RenderOptions,
    scope: Option<&RenderScope>,
) -> Result<RenderPlan, String> {
    build_render_plan_with_required(
        library_db,
        built_in_instruments,
        session,
        work,
        created_at_ms,
        options,
        RenderRequirements {
            scope,
            allow_silent: false,
            cache: None,
        },
    )
}

fn build_render_plan_with_required(
    library_db: &LibraryDb,
    built_in_instruments: &BuiltInInstrumentCatalog,
    session: &CreativeSession,
    work: &WorkState,
    created_at_ms: u64,
    options: &RenderOptions,
    requirements: RenderRequirements<'_>,
) -> Result<RenderPlan, String> {
    let data_root = library_db.data_root();
    let RenderRequirements {
        scope,
        allow_silent,
        cache,
    } = requirements;
    let mut render_session = session.clone();
    let mut render_work = work.clone();
    if let Some(track_id) = options.track_id.as_ref() {
        if !render_session
            .arrangement
            .tracks
            .iter()
            .any(|track| track.id == *track_id)
        {
            return Err(format!("Track is not registered: {track_id}"));
        }
        // Soloing the selected Track silences the other Tracks' main outputs and
        // their return Sends while their Sidechain routes stay audible.
        for track in &render_session.arrangement.tracks {
            let track_work = render_work.track_mut(&track.id);
            track_work.solo = track.id == *track_id;
            if track.id == *track_id {
                track_work.muted = false;
            }
        }
        for bus in &render_session.arrangement.mixer.buses {
            render_work.bus_mut(&bus.id).solo = false;
        }
    } else {
        // Clips outside the signal path still define where the song ends.
        render_session.settings.mixdown.musical_end_tick =
            riffra_core::entire_arrangement_end_tick(session);
    }
    // Latency compensation aligns every remaining path to the remaining maximum latency and the
    // write window moves with it, so the output keeps its timeline position without the plugins
    // outside the path.
    let conditions = match scope {
        Some(scope) => {
            restrict_to_path(&mut render_session, &scope.path);
            scope.conditions
        }
        None => {
            let path = signal_path(&render_session, &render_work, &[SignalTarget::Master]);
            restrict_to_path(&mut render_session, &path);
            shared_render_conditions(&render_session, &render_work, &options.range, &path)?
        }
    };
    let cached_instruments = match cache {
        Some(cache) => provide_cached_instruments(
            library_db,
            built_in_instruments,
            &render_session,
            &conditions,
            options.render_mode,
            cache,
        )?,
        None => Vec::new(),
    };
    let pacing = resolve_pacing(
        data_root,
        &render_session,
        options.render_mode,
        cached_instruments
            .iter()
            .map(|cached| cached.usage.clone())
            .collect(),
    )?;

    let audio_clips = render_session
        .arrangement
        .audio_clips
        .iter()
        .filter(|clip| !clip.muted)
        .collect::<Vec<_>>();
    let midi_clips = render_session
        .arrangement
        .midi_clips
        .iter()
        .filter(|clip| !clip.muted)
        .collect::<Vec<_>>();
    let clip_count = audio_clips.len() + midi_clips.len();
    if clip_count == 0
        && (!allow_silent
            || (session.arrangement.audio_clips.is_empty()
                && session.arrangement.midi_clips.is_empty()))
    {
        return Err("Timeline has no audible clips to render.".into());
    }

    let source_ids = audio_clips
        .iter()
        .map(|clip| clip.asset_id.clone())
        .chain(midi_clips.iter().filter_map(|clip| clip.asset_id.clone()))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    for asset_id in &source_ids {
        if riffra_host::load(library_db, asset_id)?.is_none() {
            return Err(format!(
                "Offline Render source asset is not registered: {asset_id}"
            ));
        }
    }
    let mut resources = resolve(library_db, built_in_instruments, &render_session)?;
    let mut cached_audio = Vec::with_capacity(cached_instruments.len());
    for cached in cached_instruments {
        resources.insert_cached_instrument_audio(cached.usage.track_id, cached.audio);
        cached_audio.push(cached.lease);
    }
    let (mut graph, diagnostics) = project_graph(&render_session, &render_work, &resources)?;
    graph.mixdown.musical_end_tick = conditions.song_end_tick;
    graph.mixdown.plugin_warm_up_seconds = pacing.plugin_warm_up_seconds;
    let dependency_warnings = validate_render_dependencies(&render_session, &diagnostics)?;

    Ok(RenderPlan {
        conditions,
        graph,
        dependency_warnings,
        pacing,
        clip_count,
        source_ids,
        output_path: data_root
            .join("renders")
            .join(format!(
                "render-{created_at_ms}-{}",
                riffra_core::new_instance_id()
            ))
            .join("timeline.wav"),
        _cached_audio: cached_audio,
    })
}

/// Decides the render's pacing from the plugins its signal path loads. A plugin the catalog marks
/// as synthesizing in wall-clock time makes the whole render real-time, with the longest warm-up
/// of those plugins; a render without one adds no warm-up.
fn resolve_pacing(
    data_root: &Path,
    session: &CreativeSession,
    requested: Option<riffra_core::RenderMode>,
    cached_instruments: Vec<CachedInstrumentUse>,
) -> Result<RenderPacing, String> {
    let catalog = riffra_catalog::plugins::load(data_root)
        .map_err(|error| format!("plugin catalog could not be read: {error}"))?;
    let arrangement = &session.arrangement;
    let plugins = arrangement
        .tracks
        .iter()
        .flat_map(|track| {
            let cached = cached_instruments
                .iter()
                .any(|cached| cached.track_id == track.id);
            track
                .instrument
                .as_ref()
                .and_then(riffra_core::TrackInstrument::as_vst3)
                .filter(|_| !cached)
                .into_iter()
                .chain(
                    track
                        .effects
                        .iter()
                        .filter_map(riffra_core::EffectDevice::as_vst3),
                )
        })
        .chain(
            arrangement
                .mixer
                .buses
                .iter()
                .flat_map(|bus| &bus.effects)
                .chain(&arrangement.mixer.master_effects)
                .filter_map(riffra_core::EffectDevice::as_vst3),
        )
        .filter(|plugin| !plugin.disabled_placeholder);
    let mut realtime_plugins = Vec::new();
    let mut warm_up = 0.0_f64;
    for plugin in plugins {
        let Some(entry) = riffra_catalog::plugins::catalog::catalog_entry_for_plugin(
            &catalog,
            &plugin.path,
            plugin.plugin_identifier.as_deref(),
        ) else {
            continue;
        };
        let Some(seconds) = entry.realtime_warm_up_seconds else {
            continue;
        };
        if !realtime_plugins.contains(&entry.name) {
            realtime_plugins.push(entry.name.clone());
            warm_up = warm_up.max(seconds);
        }
    }
    if !realtime_plugins.is_empty() && requested == Some(riffra_core::RenderMode::Offline) {
        return Err(format!(
            "offline rendering would produce broken audio for {}, which the plugin catalog marks as synthesizing in wall-clock time; do not request renderMode offline for this signal path",
            realtime_plugins.join(", ")
        ));
    }
    let render_mode = if !realtime_plugins.is_empty() {
        riffra_core::RenderMode::Realtime
    } else if !cached_instruments.is_empty() {
        riffra_core::RenderMode::Offline
    } else {
        requested.unwrap_or_default()
    };
    Ok(RenderPacing {
        render_mode,
        plugin_warm_up_seconds: warm_up,
        realtime_plugins,
        cached_instruments,
    })
}

pub(crate) fn resolve_range(
    session: &CreativeSession,
    work: &WorkState,
    range: &RenderRange,
) -> Result<(u64, u64), String> {
    match range {
        RenderRange::EntireArrangement => {
            let end_tick = riffra_core::entire_arrangement_end_tick(session);
            if end_tick == 0 {
                return Err("Entire Arrangement has no positive-duration clips.".into());
            }
            Ok((0, end_tick))
        }
        RenderRange::LoopRange => {
            let loop_range = work.loop_range;
            if !loop_range.enabled || loop_range.end_tick <= loop_range.start_tick {
                return Err("Loop Range must be enabled and have a positive duration.".into());
            }
            Ok((loop_range.start_tick.0, loop_range.end_tick.0))
        }
        RenderRange::TimeSelection { start, end } => {
            let start_tick = session
                .arrangement
                .timebase
                .musical_position_to_tick(*start)
                .map_err(|error| error.to_string())?
                .0;
            let end_tick = session
                .arrangement
                .timebase
                .musical_position_to_tick(*end)
                .map_err(|error| error.to_string())?
                .0;
            if end_tick <= start_tick {
                return Err("Time Selection must have a positive duration.".into());
            }
            Ok((start_tick, end_tick))
        }
        RenderRange::Section { name, occurrence } => {
            if session.score_source.is_none() {
                return Err("Section render requires a Project created from a Score.".into());
            }
            if name.is_empty() {
                return Err("Section name must not be empty.".into());
            }
            if *occurrence == 0 {
                return Err("Section occurrence must be positive.".into());
            }
            let index = usize::try_from(*occurrence - 1)
                .map_err(|_| "Section occurrence is out of range.".to_string())?;
            let region = session
                .arrangement
                .regions
                .iter()
                .filter(|region| region.name == *name)
                .nth(index)
                .ok_or_else(|| {
                    format!("Score section '{name}' occurrence {occurrence} does not exist.")
                })?;
            if region.end_tick.0 <= region.start_tick.0 {
                return Err(format!(
                    "Score section '{name}' occurrence {occurrence} has no positive duration."
                ));
            }
            Ok((region.start_tick.0, region.end_tick.0))
        }
    }
}

fn greatest_common_divisor(mut left: u64, mut right: u64) -> u64 {
    while right != 0 {
        (left, right) = (right, left % right);
    }
    left
}

fn section_identity(range: &RenderRange) -> (Option<String>, Option<u32>) {
    match range {
        RenderRange::Section { name, occurrence } => (Some(name.clone()), Some(*occurrence)),
        _ => (None, None),
    }
}

fn validate_render_dependencies(
    session: &CreativeSession,
    diagnostics: &ProjectionDiagnostics,
) -> Result<Vec<String>, String> {
    if !diagnostics.unavailable_clip_ids.is_empty() {
        return Err(format!(
            "Offline Render cannot resolve clip assets: {}",
            diagnostics
                .unavailable_clip_ids
                .iter()
                .map(|id| id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }

    let midi_source_tracks = session
        .arrangement
        .midi_clips
        .iter()
        .filter(|clip| !clip.muted)
        .map(|clip| clip.track_id.clone())
        .collect::<BTreeSet<_>>();
    let instrument_ids = session
        .arrangement
        .tracks
        .iter()
        .filter_map(|track| track.instrument.as_ref())
        .map(|instrument| instrument.id.as_str())
        .collect::<Vec<_>>();
    let missing_instruments = session
        .arrangement
        .tracks
        .iter()
        .filter(|track| midi_source_tracks.contains(&track.id))
        .filter_map(|track| track.instrument.as_ref())
        .filter(|instrument| {
            diagnostics
                .missing_device_ids
                .iter()
                .any(|id| id == &instrument.id)
        })
        .map(|instrument| instrument.id.as_str())
        .collect::<Vec<_>>();
    if !missing_instruments.is_empty() {
        return Err(format!(
            "Offline Render cannot load Track Instruments: {}",
            missing_instruments.join(", ")
        ));
    }

    let missing_effects = diagnostics
        .missing_device_ids
        .iter()
        .filter(|id| !instrument_ids.contains(&id.as_str()))
        .map(|id| id.as_str())
        .collect::<Vec<_>>();
    if missing_effects.is_empty() {
        return Ok(Vec::new());
    }
    Ok(vec![format!(
        "Missing Effects were omitted from Offline Render: {}",
        missing_effects.join(", ")
    )])
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use riffra_api::output::CachedInstrumentOrigin;
    use riffra_core::{
        AudioClip, EffectDevice, MidiClip, MidiNote, TimelineLoopRange, TimelineTick, Track,
        TrackInstrument,
    };

    use std::sync::{Mutex, atomic::AtomicUsize};

    fn test_db(root: &Path) -> LibraryDb {
        LibraryDb::open(root).unwrap()
    }

    impl OfflineRenderRequest {
        pub(crate) fn destination(&self) -> &Path {
            match &self.output {
                OfflineRenderTarget::Mixdown(path) => path,
                OfflineRenderTarget::Captures { .. } => panic!("expected mixdown"),
            }
        }

        pub(crate) fn capture_outputs(&self) -> &[(CaptureTarget, PathBuf)] {
            match &self.output {
                OfflineRenderTarget::Captures { outputs, .. } => outputs,
                OfflineRenderTarget::Mixdown(_) => panic!("expected captures"),
            }
        }
    }

    #[test]
    fn stem_names_are_portable_and_distinct() {
        assert_eq!(stem_filename(1, "歌 🎵"), "stem-001-歌 🎵.wav");
        assert_eq!(stem_filename(2, " a:/\\?*. "), "stem-002-a_____.wav");
        assert_eq!(stem_filename(3, " ... "), "stem-003-Track.wav");
        // The numeric prefix also prevents Windows device names from being special.
        assert_eq!(stem_filename(4, "CON"), "stem-004-CON.wav");
        assert_eq!(stem_filename(5, "CON"), "stem-005-CON.wav");
        assert!(stem_filename(6, &"歌".repeat(100)).len() <= 137);
    }
    pub(super) fn session_with_clips() -> CreativeSession {
        let mut session = CreativeSession::new(1);
        session.arrangement.tracks.push(Track::instrument(
            "instrument".try_into().unwrap(),
            "Instrument".into(),
        ));
        session.arrangement.midi_clips.push(MidiClip {
            instrument_control_events: Vec::new(),
            id: "clip".try_into().unwrap(),
            name: "Clip".into(),
            track_id: "instrument".try_into().unwrap(),
            asset_id: None,
            start_tick: TimelineTick(480),
            duration_ticks: 1_920,
            notes: Vec::new(),
            events: Vec::new(),
            muted: false,
            loop_enabled: false,
            recording_take_id: None,
        });
        session
    }

    fn empty_catalog() -> &'static BuiltInInstrumentCatalog {
        crate::test_support::empty_built_in_catalog()
    }

    fn test_cache() -> &'static InstrumentCache {
        static CACHE: std::sync::OnceLock<InstrumentCache> = std::sync::OnceLock::new();
        CACHE.get_or_init(InstrumentCache::default)
    }

    fn timeline_render_context<'a>(
        data_root: &'a Path,
        built_in_instruments: &'a BuiltInInstrumentCatalog,
        session: &'a CreativeSession,
        work: &'a WorkState,
        created_at_ms: u64,
        options: RenderOptions,
    ) -> TimelineRenderContext<'a> {
        TimelineRenderContext {
            library_db: test_db(data_root),
            built_in_instruments,
            instrument_cache: test_cache(),
            session,
            work,
            project_id: None,
            source_revision: None,
            created_at_ms,
            options,
            scope: None,
            song_warnings: Vec::new(),
        }
    }

    fn render_timeline_with_renderer(
        context: TimelineRenderContext<'_>,
        render: impl Fn(OfflineRenderRequest, &CancelCheck<'_>) -> Result<Vec<String>, String> + Sync,
        cancelled: Option<&AtomicBool>,
    ) -> Result<RenderResult, String> {
        let mut pending = render_timeline_pending(context, render, cancelled, |_, _| {})?;
        pending.output.commit();
        Ok(pending.result)
    }

    pub(super) fn wav(sample_rate: u32, frames: u32) -> Vec<u8> {
        let data_len = frames * 4;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16_u32.to_le_bytes());
        bytes.extend_from_slice(&1_u16.to_le_bytes());
        bytes.extend_from_slice(&2_u16.to_le_bytes());
        bytes.extend_from_slice(&sample_rate.to_le_bytes());
        bytes.extend_from_slice(&(sample_rate * 4).to_le_bytes());
        bytes.extend_from_slice(&4_u16.to_le_bytes());
        bytes.extend_from_slice(&16_u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        bytes.resize(bytes.len() + data_len as usize, 0);
        bytes
    }

    /// Writes the one-hop trace a finished engine leaves for a requested effect.
    fn write_trace((device_id, path): &(DeviceId, PathBuf), sample_rate: u32, frames: u64) {
        let trace = serde_json::json!({
            "schemaVersion": 1,
            "deviceId": device_id,
            "sampleRate": sample_rate,
            "frames": frames,
            "hopFrames": 192,
            "peakDb": [-2.0],
            "averageDb": [-1.0],
        });
        fs::write(path, trace.to_string()).unwrap();
    }

    #[test]
    fn capture_preserves_mute_and_solo_and_registers_one_aligned_render() {
        let root =
            std::env::temp_dir().join(format!("riffra-capture-{}", riffra_core::new_instance_id()));
        let mut session = session_with_clips();
        let compressor =
            riffra_core::InternalEffectType::Compressor(riffra_core::CompressorMode::Clean);
        session.arrangement.mixer.master_effects.push(
            EffectDevice::internal(
                "device:glue".try_into().unwrap(),
                "Compressor".into(),
                riffra_core::InternalEffect::new(compressor),
            )
            .unwrap(),
        );
        let mut work = WorkState::for_song(&session);
        work.track_mut(&"instrument".try_into().unwrap()).muted = true;
        work.track_mut(&"instrument".try_into().unwrap()).solo = true;
        let params = riffra_api::params::RenderCaptureParams {
            targets: vec![
                CaptureTarget::Track {
                    id: "instrument".try_into().unwrap(),
                },
                CaptureTarget::Master,
            ],
            gain_reduction: vec!["device:glue".try_into().unwrap()],
            ..Default::default()
        };
        let calls = AtomicUsize::new(0);
        let pending = render_capture_pending(
            CaptureRenderContext {
                library_db: test_db(&root),
                built_in_instruments: empty_catalog(),
                instrument_cache: test_cache(),
                session: &session,
                work: &work,
                project_id: "project",
                source_revision: 42,
                created_at_ms: 1,
                params,
                song_warnings: Vec::new(),
            },
            |request, _| {
                calls.fetch_add(1, Ordering::Relaxed);
                assert!(request.graph.tracks[0].muted);
                assert!(request.graph.tracks[0].solo);
                let OfflineRenderTarget::Captures {
                    outputs,
                    gain_reductions,
                } = request.output
                else {
                    panic!("expected captures")
                };
                assert_eq!(outputs.len(), 2);
                for (_, path) in outputs {
                    fs::write(path, wav(request.sample_rate, 128)).unwrap();
                }
                write_trace(&gain_reductions[0], request.sample_rate, 128);
                Ok(Vec::new())
            },
            None,
            |_, _| {},
        )
        .unwrap();
        assert_eq!(calls.into_inner(), 1);
        assert_eq!(pending.result.source_revision, 42);
        assert_eq!(pending.result.captures.len(), 2);
        assert_eq!(pending.result.frames, 128);
        let reduction = &pending.result.gain_reductions[0];
        assert_eq!(reduction.name, "Master - Compressor");
        assert_eq!(reduction.summary.peak_db, -2.0);
        let entries = history::list_renders(&test_db(&root)).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, riffra_api::output::RenderKind::Capture);
        assert_eq!(entries[0].file_count, 2);
        let exported = root.join("exports").join("copies");
        assert_eq!(
            history::export_render(
                &root,
                &pending.result.render_id,
                &exported.to_string_lossy()
            )
            .unwrap()
            .file_count,
            4
        );
        let trace_name = Path::new(&reduction.path).file_name().unwrap();
        assert_eq!(
            fs::read(exported.join(trace_name)).unwrap(),
            fs::read(&reduction.path).unwrap()
        );
        assert!(exported.join(history::MANIFEST).is_file());
        let ids = pending
            .result
            .captures
            .iter()
            .map(|capture| capture.asset_id.clone())
            .collect::<Vec<_>>();
        let render_id = pending.result.render_id.clone();
        let directory = pending.output.directory.clone();
        let jobs = crate::jobs::JobRegistry::default();
        let (job_id, _) = jobs.start(riffra_api::output::JobKind::RenderCapture);
        let value = crate::jobs::serialize_result(&pending.result).unwrap();
        let mut output = pending.output;
        assert!(jobs.complete_if_not_cancelled(&job_id, value, "done", move || output.commit()));
        let riffra_api::output::BackgroundJobStatus::RenderCapture {
            result: Some(result),
            ..
        } = crate::jobs::to_background_status(jobs.status(&job_id).unwrap()).unwrap()
        else {
            panic!("capture job must return the typed result");
        };
        assert_eq!(result.render_id, render_id);
        assert!(directory.is_dir());
        assert!(
            ids.iter()
                .all(|id| riffra_host::load(&test_db(&root), id).unwrap().is_some())
        );
        let store = riffra_host::ProjectStore::new(test_db(&root));
        let project = store.initialize().unwrap();
        let deleted = history::delete_render(
            &test_db(&root),
            &store,
            &project.project_id,
            &project.loaded.head,
            |render_id| jobs.render_deletion_blockers(render_id),
            &render_id,
        )
        .unwrap();
        assert_eq!(deleted.deleted_file_count, 4);
        assert!(!directory.exists());
        assert!(
            ids.iter()
                .all(|id| riffra_host::load(&test_db(&root), id).unwrap().is_none())
        );
        let failure = render_capture_pending(
            CaptureRenderContext {
                library_db: test_db(&root),
                built_in_instruments: empty_catalog(),
                instrument_cache: test_cache(),
                session: &session,
                work: &work,
                project_id: "project",
                source_revision: 42,
                created_at_ms: 2,
                params: riffra_api::params::RenderCaptureParams {
                    targets: vec![
                        CaptureTarget::Track {
                            id: "instrument".try_into().unwrap(),
                        },
                        CaptureTarget::Master,
                    ],
                    all_gain_reductions: true,
                    ..Default::default()
                },
                song_warnings: Vec::new(),
            },
            |request, _| {
                let OfflineRenderTarget::Captures {
                    outputs,
                    gain_reductions,
                } = request.output
                else {
                    panic!("expected captures")
                };
                write_trace(&gain_reductions[0], request.sample_rate, 128);
                for (index, (_, path)) in outputs.into_iter().enumerate() {
                    fs::write(
                        path,
                        wav(request.sample_rate, if index == 0 { 128 } else { 64 }),
                    )
                    .unwrap();
                }
                Ok(Vec::new())
            },
            None,
            |_, _| {},
        );
        assert!(failure.is_err());
        assert_eq!(fs::read_dir(root.join("renders")).unwrap().count(), 0);
        assert!(
            crate::library::search(&test_db(&root), "Instrument capture")
                .unwrap()
                .is_empty()
        );
        let silent = render_capture_pending(
            CaptureRenderContext {
                library_db: test_db(&root),
                built_in_instruments: empty_catalog(),
                instrument_cache: test_cache(),
                session: &session,
                work: &work,
                project_id: "project",
                source_revision: 42,
                created_at_ms: 3,
                params: riffra_api::params::RenderCaptureParams {
                    targets: vec![CaptureTarget::Master],
                    ..Default::default()
                },
                song_warnings: Vec::new(),
            },
            |request, _| {
                assert!(request.graph.tracks[0].muted);
                let OfflineRenderTarget::Captures { outputs, .. } = request.output else {
                    panic!("expected captures")
                };
                fs::write(&outputs[0].1, wav(request.sample_rate, 128)).unwrap();
                Ok(Vec::new())
            },
            None,
            |_, _| {},
        )
        .unwrap();
        assert_eq!(silent.result.captures.len(), 1);
        drop(silent);

        session.arrangement.mixer.master_effects.push(
            EffectDevice::new(
                "device:missing".try_into().unwrap(),
                "Missing FX".into(),
                "fx.vst3".into(),
            )
            .unwrap(),
        );
        let unavailable = render_capture_pending(
            CaptureRenderContext {
                library_db: test_db(&root),
                built_in_instruments: empty_catalog(),
                instrument_cache: test_cache(),
                session: &session,
                work: &work,
                project_id: "project",
                source_revision: 42,
                created_at_ms: 4,
                params: riffra_api::params::RenderCaptureParams {
                    targets: vec![CaptureTarget::EffectOutput {
                        device_id: "device:missing".try_into().unwrap(),
                    }],
                    ..Default::default()
                },
                song_warnings: Vec::new(),
            },
            |_, _| unreachable!("a missing plugin fails before rendering"),
            None,
            |_, _| {},
        );
        assert_eq!(
            unavailable.err().unwrap(),
            "capture effect 'device:missing' is unavailable: its plugin is missing"
        );
        drop(project);
        drop(store);
        assert_eq!(fs::read_dir(root.join("renders")).unwrap().count(), 0);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn render_omits_missing_effects_but_rejects_missing_sources_and_instruments() {
        // Arrange
        let mut session = session_with_clips();
        session.arrangement.tracks[0].effects.push(
            EffectDevice::new(
                "effect:missing".try_into().unwrap(),
                "Missing FX".into(),
                "fx.vst3".into(),
            )
            .unwrap(),
        );
        let mut unused_instrument =
            Track::instrument("track:unused".try_into().unwrap(), "Unused".into());
        unused_instrument.instrument = Some(
            TrackInstrument::vst3(
                "instrument:unused".try_into().unwrap(),
                "Unused Synth".into(),
                "unused.vst3".into(),
            )
            .unwrap(),
        );
        session.arrangement.tracks.push(unused_instrument);
        let effect_diagnostics = ProjectionDiagnostics {
            missing_device_ids: vec![
                riffra_core::DeviceId::new("effect:missing").unwrap(),
                riffra_core::DeviceId::new("instrument:unused").unwrap(),
            ],
            ..ProjectionDiagnostics::default()
        };

        // Act
        let effect_result = validate_render_dependencies(&session, &effect_diagnostics);

        // Assert
        assert_eq!(
            effect_result.unwrap(),
            ["Missing Effects were omitted from Offline Render: effect:missing"]
        );

        // Arrange: an unavailable instrument is required to produce the MIDI source.
        session.arrangement.tracks[0].instrument = Some(
            TrackInstrument::vst3(
                "instrument:missing".try_into().unwrap(),
                "Missing Synth".into(),
                "synth.vst3".into(),
            )
            .unwrap(),
        );
        let instrument_diagnostics = ProjectionDiagnostics {
            missing_device_ids: vec![
                riffra_core::DeviceId::new("effect:missing").unwrap(),
                riffra_core::DeviceId::new("instrument:missing").unwrap(),
            ],
            ..ProjectionDiagnostics::default()
        };

        // Assert
        assert!(
            validate_render_dependencies(&session, &instrument_diagnostics)
                .unwrap_err()
                .contains("Track Instruments: instrument:missing")
        );
        assert!(
            validate_render_dependencies(
                &session,
                &ProjectionDiagnostics {
                    unavailable_clip_ids: vec![
                        riffra_core::ClipId::new("clip:missing-source").unwrap(),
                    ],
                    ..ProjectionDiagnostics::default()
                },
            )
            .unwrap_err()
            .contains("clip:missing-source")
        );
    }

    #[test]
    fn missing_effect_diagnostics_reach_mixdown_and_stem_results() {
        // Arrange
        let root = std::env::temp_dir().join(format!(
            "riffra-missing-effect-render-{}",
            riffra_core::new_instance_id()
        ));
        let mut session = session_with_clips();
        session.arrangement.tracks[0].effects.push(
            EffectDevice::new(
                "effect:missing".try_into().unwrap(),
                "Missing FX".into(),
                "missing-effect.vst3".into(),
            )
            .unwrap(),
        );
        let warning = "Missing Effects were omitted from Offline Render: effect:missing";

        // Act
        let mixdown = render_timeline_with_renderer(
            timeline_render_context(
                &root,
                empty_catalog(),
                &session,
                &WorkState::for_song(&session),
                20,
                RenderOptions::default(),
            ),
            |request, _| {
                fs::write(request.destination(), wav(request.sample_rate, 128)).unwrap();
                Ok(Vec::new())
            },
            None,
        )
        .unwrap();
        let mut pending_stems = render_stems_pending(
            StemRenderContext {
                library_db: test_db(&root),
                built_in_instruments: empty_catalog(),
                instrument_cache: test_cache(),
                session: &session,
                work: &WorkState::for_song(&session),
                project_id: "project:missing-effect",
                source_revision: 1,
                created_at_ms: 21,
                selection: select_stem_tracks(&session, true, &[]).unwrap(),
                range: RenderRange::EntireArrangement,
                output_directory: None,
                song_warnings: Vec::new(),
            },
            |request, _| {
                for (_, path) in request.capture_outputs() {
                    fs::write(path, wav(request.sample_rate, 128)).unwrap();
                }
                Ok(Vec::new())
            },
            None,
            |_, _| {},
        )
        .unwrap();

        // Assert
        assert!(mixdown.warnings.iter().any(|item| item == warning));
        assert_eq!(pending_stems.result.stems.len(), 1);
        assert!(
            pending_stems.result.stems[0]
                .warnings
                .iter()
                .any(|item| item == warning)
        );
        pending_stems.output.commit();
        drop(pending_stems);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stem_keeps_sidechain_sources_and_their_external_inputs_without_unmuting_them() {
        // Arrange
        let root = std::env::temp_dir().join(format!(
            "riffra-sidechain-stem-{}",
            riffra_core::new_instance_id()
        ));
        let source = register_source(&root, "source", 48_000, 48_000);
        let mut session = CreativeSession::new(1);
        for id in ["target", "sidechain", "external", "muted", "unrelated"] {
            session
                .arrangement
                .tracks
                .push(Track::audio(id.try_into().unwrap(), id.into()));
            session.arrangement.audio_clips.push(AudioClip::full_source(
                format!("clip:{id}").try_into().unwrap(),
                id.into(),
                id.try_into().unwrap(),
                source.clone(),
                TimelineTick(0),
                48_000,
                48_000,
            ));
        }
        session.arrangement.tracks[1].external_audio_source_track_ids =
            vec!["external".try_into().unwrap()];
        let mut work = WorkState::for_song(&session);
        work.track_mut(&"muted".try_into().unwrap()).muted = true;
        session.arrangement.tracks[0].effects.push(
            EffectDevice::new(
                "fx:target".try_into().unwrap(),
                "Target".into(),
                "missing.vst3".into(),
            )
            .unwrap(),
        );
        session.arrangement.mixer.sidechain_sends = ["sidechain", "muted"]
            .into_iter()
            .map(|id| riffra_core::SidechainSend {
                id: format!("send:{id}").try_into().unwrap(),
                source_track_id: id.try_into().unwrap(),
                target_device_id: "fx:target".try_into().unwrap(),
                level_db: 0.0,
                position: riffra_core::SendPosition::PostFader,
                enabled: true,
            })
            .collect();

        // Act
        let plan = build_render_plan(
            &test_db(&root),
            empty_catalog(),
            &session,
            &work,
            1,
            &RenderOptions {
                track_id: Some("target".try_into().unwrap()),
                ..RenderOptions::default()
            },
            None,
        )
        .unwrap();

        // Assert: solo isolates the main output while sidechain dependencies keep content.
        let target = &plan.graph.tracks[0];
        assert!(target.solo && !target.muted);
        assert_eq!(plan.graph.tracks[1].audio_clips.len(), 1);
        assert!(!plan.graph.tracks[1].solo);
        assert_eq!(plan.graph.tracks[2].audio_clips.len(), 1);
        assert!(plan.graph.tracks[3].muted);
        assert!(plan.graph.tracks[3].audio_clips.is_empty());
        assert!(plan.graph.tracks[4].audio_clips.is_empty());
        assert!(work.tracks.values().all(|track| !track.solo));
        fs::remove_dir_all(root).unwrap();
    }

    fn register_source(root: &Path, name: &str, sample_rate: u32, frames: u32) -> AssetId {
        let path = root.join("sources").join(format!("{name}.wav"));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, wav(sample_rate, frames)).unwrap();
        riffra_host::register(
            &test_db(root),
            riffra_core::AssetKind::Audio,
            name,
            &path.to_string_lossy(),
            None,
        )
        .unwrap()
    }

    #[test]
    fn stem_for_a_track_under_a_muted_group_bus_keeps_its_clips() {
        let root = std::env::temp_dir().join(format!(
            "riffra-muted-bus-stem-{}",
            riffra_core::new_instance_id()
        ));
        let source = register_source(&root, "target", 48_000, 48_000);
        let mut session = CreativeSession::new(1);
        let mut track = Track::audio("target".try_into().unwrap(), "Target".into());
        track.output_bus_id = Some("bus:group".into());
        session.arrangement.tracks.push(track);
        session.arrangement.audio_clips.push(AudioClip::full_source(
            "clip:target".try_into().unwrap(),
            "Target".into(),
            "target".try_into().unwrap(),
            source,
            TimelineTick(0),
            48_000,
            48_000,
        ));
        session.arrangement.mixer.buses.push(riffra_core::MixBus {
            id: "bus:group".into(),
            name: "Group".into(),
            kind: riffra_core::MixBusKind::Group,
            gain_db: 0.0,
            pan: 0.0,
            pan_law: riffra_core::PanLaw::UnityCenterStereo,
            effects: vec![
                EffectDevice::new(
                    "fx:muted".try_into().unwrap(),
                    "Muted".into(),
                    "missing.vst3".into(),
                )
                .unwrap(),
            ],
        });
        let mut work = WorkState::for_song(&session);
        work.bus_mut("bus:group").muted = true;
        let selection = select_stem_tracks(&session, true, &[]).unwrap();

        let mut pending = render_stems_pending(
            StemRenderContext {
                library_db: test_db(&root),
                built_in_instruments: empty_catalog(),
                instrument_cache: test_cache(),
                session: &session,
                work: &work,
                project_id: "project-1",
                source_revision: 1,
                created_at_ms: 1,
                selection,
                range: RenderRange::EntireArrangement,
                output_directory: None,
                song_warnings: Vec::new(),
            },
            |request, _| {
                assert_eq!(request.graph.tracks[0].audio_clips.len(), 1);
                assert!(request.graph.mixer.buses[0].muted);
                assert!(request.graph.mixer.buses[0].effects.is_empty());
                for (_, path) in request.capture_outputs() {
                    fs::write(path, wav(request.sample_rate, 128)).unwrap();
                }
                Ok(Vec::new())
            },
            None,
            |_, _| {},
        )
        .unwrap();

        assert_eq!(pending.result.stems.len(), 1);
        pending.output.commit();
        drop(pending);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stem_selection_is_canonical_and_rejects_unrenderable_explicit_tracks() {
        let mut session = session_with_clips();
        session
            .arrangement
            .tracks
            .push(Track::audio("empty".try_into().unwrap(), "Empty".into()));
        session.arrangement.tracks.push(Track::instrument(
            "muted".try_into().unwrap(),
            "Muted".into(),
        ));
        let mut muted_clip = session.arrangement.midi_clips[0].clone();
        muted_clip.id = "muted-clip".try_into().unwrap();
        muted_clip.track_id = "muted".try_into().unwrap();
        muted_clip.muted = true;
        session.arrangement.midi_clips.push(muted_clip);

        let all = select_stem_tracks(&session, true, &[]).unwrap();
        assert_eq!(
            all.track_ids
                .iter()
                .map(TrackId::as_str)
                .collect::<Vec<_>>(),
            ["instrument"]
        );
        assert_eq!(
            all.skipped_track_ids
                .iter()
                .map(TrackId::as_str)
                .collect::<Vec<_>>(),
            ["empty", "muted"]
        );
        assert!(matches!(
            select_stem_tracks(&session, false, &["empty".try_into().unwrap(), "instrument".try_into().unwrap()]),
            Err(error) if error == "Track has no renderable Clips: empty"
        ));
        assert!(
            select_stem_tracks(
                &session,
                false,
                &[
                    "instrument".try_into().unwrap(),
                    "instrument".try_into().unwrap()
                ]
            )
            .is_err()
        );
        assert!(select_stem_tracks(&session, false, &["unknown".try_into().unwrap()]).is_err());
        assert!(select_stem_tracks(&session, false, &[]).is_err());
        assert!(select_stem_tracks(&session, true, &["instrument".try_into().unwrap()]).is_err());
    }

    #[test]
    fn stem_wavs_share_mixdown_conditions_and_cancelled_jobs_clean_outputs() {
        let root = std::env::temp_dir().join(format!(
            "riffra-stems-aligned-{}",
            riffra_core::new_instance_id()
        ));
        let mut session = CreativeSession::new(1);
        session.arrangement.tracks = vec![
            Track::audio("muted".try_into().unwrap(), "Muted".into()),
            Track::audio("solo".try_into().unwrap(), "Solo".into()),
            Track::audio("other".try_into().unwrap(), "Other".into()),
        ];
        let mut work = WorkState::for_song(&session);
        work.track_mut(&"muted".try_into().unwrap()).muted = true;
        work.track_mut(&"solo".try_into().unwrap()).solo = true;
        let muted_asset = register_source(&root, "muted", 22_050, 22_050);
        let solo_asset = register_source(&root, "solo", 44_100, 44_100);
        let other_asset = register_source(&root, "other", 96_000, 192_000);
        session.arrangement.audio_clips = vec![
            AudioClip::full_source(
                "muted-clip".try_into().unwrap(),
                "Muted".into(),
                "muted".try_into().unwrap(),
                muted_asset,
                TimelineTick(0),
                22_050,
                22_050,
            ),
            AudioClip::full_source(
                "solo-clip".try_into().unwrap(),
                "Solo".into(),
                "solo".try_into().unwrap(),
                solo_asset,
                TimelineTick(0),
                44_100,
                44_100,
            ),
            AudioClip::full_source(
                "other-clip".try_into().unwrap(),
                "Other".into(),
                "other".try_into().unwrap(),
                other_asset,
                TimelineTick(0),
                96_000,
                192_000,
            ),
        ];
        let selection = select_stem_tracks(
            &session,
            false,
            &[
                "other".try_into().unwrap(),
                "solo".try_into().unwrap(),
                "muted".try_into().unwrap(),
            ],
        )
        .unwrap();
        let requests = Mutex::new(Vec::new());
        let calls = AtomicUsize::new(0);
        let mut stages = Vec::new();
        let pending = render_stems_pending(
            StemRenderContext {
                library_db: test_db(&root),
                built_in_instruments: empty_catalog(),
                instrument_cache: test_cache(),
                session: &session,
                work: &work,
                project_id: "project-1",
                source_revision: 7,
                created_at_ms: 10,
                selection,
                range: RenderRange::EntireArrangement,
                output_directory: None,
                song_warnings: Vec::new(),
            },
            |request, _| {
                calls.fetch_add(1, Ordering::Relaxed);
                assert!(
                    request
                        .graph
                        .tracks
                        .iter()
                        .all(|track| !track.solo && !track.muted)
                );
                for (target, path) in request.capture_outputs() {
                    requests.lock().unwrap().push((
                        target.clone(),
                        request.start_tick,
                        request.end_tick,
                        request.sample_rate,
                        request.block_size,
                        request.tail_seconds,
                        request.normalize,
                    ));
                    fs::write(path, wav(request.sample_rate, 128)).unwrap();
                }
                Ok(Vec::new())
            },
            None,
            |p, message| stages.push((p, message)),
        )
        .unwrap();

        assert_eq!(calls.into_inner(), 1);
        let requests = requests.into_inner().unwrap();
        assert_eq!(
            requests
                .iter()
                .map(|request| request.0.clone())
                .collect::<Vec<_>>(),
            ["muted", "solo", "other"].map(|id| CaptureTarget::Track {
                id: TrackId::new(id).unwrap()
            })
        );
        assert!(requests.iter().all(|request| {
            request.1 == 0
                && request.2 == pending.result.end_tick
                && request.3 == 44_100
                && request.4 == requests[0].4
                && request.5 == requests[0].5
                && !request.6
        }));
        assert!(stages.windows(2).all(|pair| pair[0].0 <= pair[1].0));
        assert!(
            stages
                .iter()
                .any(|(_, message)| message == "rendering 3 stems")
        );
        assert!(
            stages
                .iter()
                .any(|(_, message)| message == "measuring 3 stems")
        );
        assert!(
            stages
                .iter()
                .any(|(_, message)| message == "completed 3/3 stems")
        );
        assert_eq!(pending.result.start_tick, 0);
        assert_eq!(pending.result.end_tick, 3_840);
        assert_eq!(pending.result.sample_rate, 44_100);
        assert_eq!(pending.result.frames, 128);
        assert_eq!(pending.result.source_revision, 7);
        assert_eq!(
            pending
                .result
                .stems
                .iter()
                .map(|stem| stem.track_id.as_str())
                .collect::<Vec<_>>(),
            ["muted", "solo", "other"]
        );
        for stem in &pending.result.stems {
            let metadata = riffra_host::parse_wav(&fs::read(&stem.path).unwrap()).unwrap();
            assert_eq!(metadata.channels, 2);
            assert_eq!(metadata.sample_rate, pending.result.sample_rate);
            assert_eq!(metadata.frame_count, pending.result.frames);
            let registered = riffra_host::load(&test_db(&root), &stem.asset_id)
                .unwrap()
                .unwrap();
            assert_eq!(registered.content_location, stem.path);
        }
        let manifest: serde_json::Value = serde_json::from_slice(
            &fs::read(pending.output.directory.join(history::MANIFEST)).unwrap(),
        )
        .unwrap();
        assert_eq!(
            manifest["musicalRange"]["startTick"],
            pending.result.start_tick
        );
        assert_eq!(manifest["musicalRange"]["endTick"], pending.result.end_tick);
        assert_eq!(
            manifest["musicalRange"]["timebase"],
            serde_json::to_value(&session.arrangement.timebase).unwrap()
        );
        let render_id = Path::new(&pending.result.directory)
            .file_name()
            .unwrap()
            .to_str()
            .unwrap();
        let params = riffra_api::params::AnalysisMeasureParams {
            render_id: Some(render_id.into()),
            paths: None,
            ranges: vec![riffra_api::params::MeasurementRange {
                name: None,
                start_seconds: 0.0,
                end_seconds: 128.0 / 44_100.0,
            }],
        };
        let sources = crate::analysis::measurement_sources(&root, &params).unwrap();
        assert_eq!(sources.len(), 3);
        for (source, stem) in sources.iter().zip(&pending.result.stems) {
            assert_eq!(source.path, Path::new(&stem.path).canonicalize().unwrap());
            assert_eq!(source.track_id.as_ref(), Some(&stem.track_id));
            assert_eq!(source.track_name.as_deref(), Some(stem.track_name.as_str()));
        }
        let mut invalid_params = params.clone();
        invalid_params.paths = Some(vec!["unused.wav".into()]);
        assert!(crate::analysis::measurement_sources(&root, &invalid_params).is_err());
        invalid_params = params;
        invalid_params.ranges[0].end_seconds = 1.0;
        assert!(crate::analysis::measurement_sources(&root, &invalid_params).is_err());
        let directory = PathBuf::from(&pending.result.directory);
        let asset_ids = pending
            .result
            .stems
            .iter()
            .map(|stem| stem.asset_id.clone())
            .collect::<Vec<_>>();
        let value = crate::jobs::serialize_result(&pending.result).unwrap();
        let mut output = pending.output;
        let registry = crate::jobs::JobRegistry::default();
        let (job_id, _) = registry.start(riffra_api::output::JobKind::RenderStems);
        registry.set_running(&job_id, "rendering");
        registry.cancel(&job_id).unwrap();
        assert!(
            !registry.complete_if_not_cancelled(&job_id, value, "done", move || output.commit(),)
        );
        assert!(!directory.exists());
        assert!(
            asset_ids
                .iter()
                .all(|id| riffra_host::load(&test_db(&root), id).unwrap().is_none())
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stems_with_different_frame_counts_fail_before_asset_registration() {
        let root = std::env::temp_dir().join(format!(
            "riffra-stems-failed-{}",
            riffra_core::new_instance_id()
        ));
        let mut session = session_with_clips();
        session
            .arrangement
            .tracks
            .push(Track::instrument("bass".try_into().unwrap(), "Bass".into()));
        let mut second_clip = session.arrangement.midi_clips[0].clone();
        second_clip.id = "bass-clip".try_into().unwrap();
        second_clip.track_id = "bass".try_into().unwrap();
        session.arrangement.midi_clips.push(second_clip);
        let selection = select_stem_tracks(&session, true, &[]).unwrap();
        let calls = AtomicUsize::new(0);
        let result = render_stems_pending(
            StemRenderContext {
                library_db: test_db(&root),
                built_in_instruments: empty_catalog(),
                instrument_cache: test_cache(),
                session: &session,
                work: &WorkState::for_song(&session),
                project_id: "project-1",
                source_revision: 3,
                created_at_ms: 11,
                selection,
                range: RenderRange::EntireArrangement,
                output_directory: None,
                song_warnings: Vec::new(),
            },
            |request, _| {
                calls.fetch_add(1, Ordering::Relaxed);
                for (index, (_, path)) in request.capture_outputs().iter().enumerate() {
                    let frames = if index == 0 { 64 } else { 32 };
                    fs::write(path, wav(request.sample_rate, frames)).unwrap();
                }
                Ok(Vec::new())
            },
            None,
            |_, _| {},
        );

        let Err(error) = result else {
            panic!("different frame counts should fail the stem render");
        };
        assert!(
            error.contains("bass")
                && error.contains("wav validation failed")
                && error.contains("shared frame count")
        );
        assert_eq!(calls.into_inner(), 1);
        assert_eq!(fs::read_dir(root.join("renders")).unwrap().count(), 0);
        assert!(
            crate::library::search(&test_db(&root), "Instrument stem")
                .unwrap()
                .is_empty()
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_stem_asset_registration_removes_prior_assets_and_wavs() {
        let root = std::env::temp_dir().join(format!(
            "riffra-stems-registration-failed-{}",
            riffra_core::new_instance_id()
        ));
        let first_asset = register_source(&root, "first", 48_000, 48_000);
        let second_asset = register_source(&root, "second", 48_000, 48_000);
        let second_source_path = root.join("sources").join("second.wav");
        let mut session = CreativeSession::new(1);
        session.arrangement.tracks = vec![
            Track::audio("first".try_into().unwrap(), "First".into()),
            Track::audio("second".try_into().unwrap(), "Second".into()),
        ];
        session.arrangement.audio_clips = vec![
            AudioClip::full_source(
                "first-clip".try_into().unwrap(),
                "First".into(),
                "first".try_into().unwrap(),
                first_asset.clone(),
                TimelineTick(0),
                48_000,
                48_000,
            ),
            AudioClip::full_source(
                "second-clip".try_into().unwrap(),
                "Second".into(),
                "second".try_into().unwrap(),
                second_asset.clone(),
                TimelineTick(0),
                48_000,
                48_000,
            ),
        ];
        let selection = select_stem_tracks(
            &session,
            false,
            &["first".try_into().unwrap(), "second".try_into().unwrap()],
        )
        .unwrap();

        let result = render_stems_pending(
            StemRenderContext {
                library_db: test_db(&root),
                built_in_instruments: empty_catalog(),
                instrument_cache: test_cache(),
                session: &session,
                work: &WorkState::for_song(&session),
                project_id: "project-1",
                source_revision: 4,
                created_at_ms: 12,
                selection,
                range: RenderRange::EntireArrangement,
                output_directory: None,
                song_warnings: Vec::new(),
            },
            |request, _| {
                for (_, path) in request.capture_outputs() {
                    fs::write(path, wav(request.sample_rate, 128)).unwrap();
                }
                {
                    riffra_host::discard_output_registration(
                        &test_db(&root),
                        &second_asset,
                        &second_source_path.to_string_lossy(),
                    )
                    .unwrap();
                }
                Ok(Vec::new())
            },
            None,
            |_, _| {},
        );

        assert!(matches!(
            result,
            Err(error) if error == format!("Source asset is not registered: {second_asset}")
        ));
        assert_eq!(fs::read_dir(root.join("renders")).unwrap().count(), 0);
        assert!(
            riffra_host::load(&test_db(&root), &first_asset)
                .unwrap()
                .is_some()
        );
        assert!(
            riffra_host::load(&test_db(&root), &second_asset)
                .unwrap()
                .is_none()
        );
        assert!(
            crate::library::search(&test_db(&root), "First stem")
                .unwrap()
                .is_empty()
        );
        assert!(
            crate::library::search(&test_db(&root), "Second stem")
                .unwrap()
                .is_empty()
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_stem_asset_cleanup_preserves_output_files() {
        let root = std::env::temp_dir().join(format!(
            "riffra-stems-cleanup-failed-{}",
            riffra_core::new_instance_id()
        ));
        let source_asset = register_source(&root, "source", 48_000, 48_000);
        let directory = root.join("renders").join("stem-output");
        fs::create_dir_all(&directory).unwrap();
        let output_path = directory.join("stem.wav");
        fs::write(&output_path, wav(48_000, 128)).unwrap();
        let output_asset = riffra_host::register_derived(
            &test_db(&root),
            &[source_asset],
            riffra_core::AssetKind::Audio,
            "Instrument stem",
            &output_path.to_string_lossy(),
            riffra_core::ProvenanceOperation::Rendered,
            serde_json::Map::new(),
        )
        .unwrap();
        let dependent_path = root.join("renders").join("dependent.wav");
        fs::write(&dependent_path, wav(48_000, 128)).unwrap();
        let dependent_asset = riffra_host::register_derived(
            &test_db(&root),
            std::slice::from_ref(&output_asset),
            riffra_core::AssetKind::Audio,
            "Dependent render",
            &dependent_path.to_string_lossy(),
            riffra_core::ProvenanceOperation::Rendered,
            serde_json::Map::new(),
        )
        .unwrap();
        let pending = PendingRenderOutput {
            library_db: test_db(&root),
            directory: directory.clone(),
            registrations: vec![(output_asset.clone(), output_path.clone())],
            external_files: Vec::new(),
            committed: false,
        };

        drop(pending);

        assert!(directory.exists());
        assert!(output_path.exists());
        assert!(
            riffra_host::load(&test_db(&root), &output_asset)
                .unwrap()
                .is_some()
        );
        assert!(
            riffra_host::load(&test_db(&root), &dependent_asset)
                .unwrap()
                .is_some()
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_render_range_resolves_from_the_arrangement_extent_and_the_meter() {
        // Arrange: a MIDI clip whose explicit end is shorter than its content.
        let mut session = session_with_clips();
        session
            .arrangement
            .resize_midi_clip(&"clip".try_into().unwrap(), None, Some(TimelineTick(1_920)))
            .unwrap();

        // Act
        let entire = resolve_range(
            &session,
            &WorkState::for_song(&session),
            &RenderRange::EntireArrangement,
        )
        .unwrap();
        let selection = resolve_range(
            &session,
            &WorkState::for_song(&session),
            &RenderRange::TimeSelection {
                start: "1:2+1/2".parse().unwrap(),
                end: "2:1".parse().unwrap(),
            },
        )
        .unwrap();

        // Assert: the explicit clip end wins over the content extent.
        assert_eq!(entire, (0, 1_920));
        assert_eq!(selection, (1_440, 3_840));

        // Time signatures are read in the project's own meter.
        session.arrangement.timebase.time_signature_changes[0].numerator = 3;
        assert_eq!(
            resolve_range(
                &session,
                &WorkState::for_song(&session),
                &RenderRange::TimeSelection {
                    start: "3:1".parse().unwrap(),
                    end: "4:1".parse().unwrap(),
                },
            )
            .unwrap(),
            (5_760, 8_640)
        );
    }

    #[test]
    fn processing_starts_a_pre_roll_before_the_range_or_where_a_sounding_note_began() {
        // Arrange: at 120 bpm ten seconds are 19,200 ticks, so a range at tick 30,000 pre-rolls
        // from tick 10,800.
        struct Clip {
            start: u64,
            duration: u64,
            looped: bool,
            notes: &'static [(u64, u64)],
        }
        let clip = |start, duration, looped, notes| Clip {
            start,
            duration,
            looped,
            notes,
        };
        let cases = [
            ("short of a pre-roll", 4_800, clip(0, 9_600, false, &[]), 0),
            ("no note", 30_000, clip(0, 9_600, false, &[]), 10_800),
            (
                "held notes",
                30_000,
                clip(
                    960,
                    20_000,
                    false,
                    &[(8_000, 4_000), (7_000, 3_000), (7_200, 9_600)],
                ),
                7_960,
            ),
            (
                "ended and later notes",
                30_000,
                clip(960, 20_000, false, &[(0, 9_840), (9_840, 960)]),
                10_800,
            ),
            (
                "note cut by its clip",
                30_000,
                clip(0, 9_600, false, &[(9_000, 4_000)]),
                10_800,
            ),
            (
                "looped note",
                30_000,
                clip(0, 4_000, true, &[(2_000, 1_500)]),
                10_000,
            ),
        ];

        for (label, start_tick, clip, expected) in cases {
            let mut session = session_with_clips();
            assert_eq!(session.arrangement.timebase.ppq, 960);
            let midi = &mut session.arrangement.midi_clips[0];
            midi.start_tick = TimelineTick(clip.start);
            midi.duration_ticks = clip.duration;
            midi.loop_enabled = clip.looped;
            midi.notes = clip
                .notes
                .iter()
                .enumerate()
                .map(|(index, (start, duration))| MidiNote {
                    lyric: None,
                    id: format!("note:{index}"),
                    note: 60,
                    start_tick: TimelineTick(*start),
                    duration_ticks: *duration,
                    velocity: 100,
                    channel: 1,
                })
                .collect();
            let path = signal_path(
                &session,
                &WorkState::for_song(&session),
                &[SignalTarget::Master],
            );

            // Act
            let start = process_start_tick(&session, &path, start_tick);

            // Assert
            assert_eq!(start, expected, "{label}");
            assert_eq!(
                process_start_tick(&session, &SignalPath::default(), start_tick),
                start_tick.saturating_sub(19_200),
                "{label}"
            );
        }
    }

    #[test]
    fn loop_range_requires_an_enabled_positive_range() {
        let session = session_with_clips();
        let mut work = WorkState::for_song(&session);
        assert!(resolve_range(&session, &work, &RenderRange::LoopRange).is_err());
        work.loop_range = TimelineLoopRange {
            enabled: true,
            start_tick: TimelineTick(960),
            end_tick: TimelineTick(1_920),
        };
        assert_eq!(
            resolve_range(&session, &work, &RenderRange::LoopRange).unwrap(),
            (960, 1_920)
        );
    }

    #[test]
    fn time_selection_rejects_an_empty_range() {
        assert!(
            resolve_range(
                &session_with_clips(),
                &WorkState::for_song(&session_with_clips()),
                &RenderRange::TimeSelection {
                    start: "1:1".parse().unwrap(),
                    end: "1:1".parse().unwrap(),
                },
            )
            .is_err()
        );
    }

    #[test]
    fn section_range_resolves_score_regions_by_occurrence() {
        let mut session = session_with_clips();
        let range = RenderRange::Section {
            name: "walk".into(),
            occurrence: 2,
        };
        assert!(resolve_range(&session, &WorkState::for_song(&session), &range).is_err());
        session.score_source = Some(riffra_core::ScoreSource {
            file_name: "score.yaml".into(),
            yaml: "".into(),
            path: None,
            bindings: Default::default(),
            production_inputs: Default::default(),
        });
        session.arrangement.regions = vec![
            riffra_core::TimelineRegion {
                id: "walk-1".into(),
                name: "walk".into(),
                start_tick: TimelineTick(0),
                end_tick: TimelineTick(960),
            },
            riffra_core::TimelineRegion {
                id: "walk-2".into(),
                name: "walk".into(),
                start_tick: TimelineTick(960),
                end_tick: TimelineTick(1_920),
            },
        ];

        assert_eq!(
            resolve_range(&session, &WorkState::for_song(&session), &range).unwrap(),
            (960, 1_920)
        );
        assert!(
            resolve_range(
                &session,
                &WorkState::for_song(&session),
                &RenderRange::Section {
                    name: "walk".into(),
                    occurrence: 3,
                }
            )
            .is_err()
        );
        assert!(
            resolve_range(
                &session,
                &WorkState::for_song(&session),
                &RenderRange::Section {
                    name: "missing".into(),
                    occurrence: 1,
                }
            )
            .is_err()
        );
        assert!(
            resolve_range(
                &session,
                &WorkState::for_song(&session),
                &RenderRange::Section {
                    name: "walk".into(),
                    occurrence: 0,
                }
            )
            .is_err()
        );
    }

    #[test]
    fn section_render_records_its_range_and_score_occurrence() {
        let root = std::env::temp_dir().join(format!(
            "riffra-section-render-{}",
            riffra_core::new_instance_id()
        ));
        let mut session = session_with_clips();
        session.score_source = Some(riffra_core::ScoreSource {
            file_name: "score.yaml".into(),
            yaml: "".into(),
            path: None,
            bindings: Default::default(),
            production_inputs: Default::default(),
        });
        session.arrangement.regions = vec![riffra_core::TimelineRegion {
            id: "score:region:walk".into(),
            name: "walk".into(),
            start_tick: TimelineTick(0),
            end_tick: TimelineTick(960),
        }];
        let options = RenderOptions {
            range: RenderRange::Section {
                name: "walk".into(),
                occurrence: 1,
            },
            ..RenderOptions::default()
        };

        let result = render_timeline_with_renderer(
            timeline_render_context(
                &root,
                empty_catalog(),
                &session,
                &WorkState::for_song(&session),
                51,
                options,
            ),
            |request, _| {
                assert_eq!((request.start_tick, request.end_tick), (0, 960));
                fs::write(request.destination(), wav(request.sample_rate, 128)).unwrap();
                Ok(Vec::new())
            },
            None,
        )
        .unwrap();

        assert_eq!(result.range_kind, "section");
        assert_eq!(result.section_name.as_deref(), Some("walk"));
        assert_eq!(result.section_occurrence, Some(1));
        let render_id = Path::new(&result.path)
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let history = super::history::list_renders(&test_db(&root)).unwrap();
        let entry = history
            .iter()
            .find(|entry| entry.render_id == render_id)
            .expect("section render is listed");
        assert_eq!(entry.range_kind.as_deref(), Some("section"));
        assert_eq!(entry.section_name.as_deref(), Some("walk"));
        assert_eq!(entry.section_occurrence, Some(1));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn midi_session_data_does_not_invent_an_asset_source() {
        let root = std::env::temp_dir().join("riffra-midi-render-plan");
        let catalog = empty_catalog();
        let plan = build_render_plan(
            &test_db(&root),
            catalog,
            &session_with_clips(),
            &WorkState::for_song(&session_with_clips()),
            1,
            &RenderOptions::default(),
            None,
        )
        .unwrap();
        assert!(plan.source_ids.is_empty());
        assert_eq!(plan.conditions.sample_rate, DEFAULT_OFFLINE_SAMPLE_RATE);
        assert_eq!(plan.pacing.render_mode, riffra_core::RenderMode::Offline);
        assert_eq!(plan.output_path.file_name().unwrap(), "timeline.wav");
        assert!(
            plan.output_path
                .parent()
                .unwrap()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("render-1-")
        );
    }

    #[test]
    fn pacing_follows_the_plugins_on_the_rendered_signal_path() {
        // Arrange
        let root = std::env::temp_dir().join(format!(
            "riffra-render-pacing-plan-{}",
            riffra_core::new_instance_id()
        ));
        let vocal_synth = root.join("Vocal Synth.vst3").to_string_lossy().into_owned();
        riffra_catalog::plugins::save(
            &root,
            &riffra_api::output::ScanReport {
                root: root.to_string_lossy().into_owned(),
                started_at_ms: 0,
                finished_at_ms: 0,
                plugins: vec![riffra_api::output::PluginEntry {
                    id: "vst3-vocal".into(),
                    name: "Vocal Synth".into(),
                    vendor: None,
                    version: None,
                    identifier: None,
                    format: riffra_api::output::PluginFormat::Vst3,
                    role: Some(riffra_api::output::PluginRole::Effect),
                    path: vocal_synth.clone(),
                    bundle: true,
                    modified_at_ms: None,
                    scan_state: riffra_api::output::PluginScanState::Validated,
                    realtime_warm_up_seconds: Some(30.0),
                    plays_own_score: false,
                }],
                issues: Vec::new(),
            },
        )
        .unwrap();
        let mut session = session_with_clips();
        let mut vocal = Track::audio("vocal".try_into().unwrap(), "Vocal".into());
        vocal.effects.push(
            riffra_core::EffectDevice::new(
                "vocal-synth".try_into().unwrap(),
                "Vocal Synth".into(),
                vocal_synth,
            )
            .unwrap(),
        );
        session.arrangement.tracks.push(vocal);
        session.arrangement.midi_clips.push(MidiClip {
            id: "vocal-clip".try_into().unwrap(),
            track_id: "vocal".try_into().unwrap(),
            ..session.arrangement.midi_clips[0].clone()
        });
        let plan = |options: RenderOptions| {
            build_render_plan(
                &test_db(&root),
                empty_catalog(),
                &session,
                &WorkState::for_song(&session),
                1,
                &options,
                None,
            )
        };

        // Act
        let whole = plan(RenderOptions::default()).unwrap();
        let without_vocal = plan(RenderOptions {
            track_id: Some("instrument".try_into().unwrap()),
            ..Default::default()
        })
        .unwrap();
        let forced_offline = plan(RenderOptions {
            render_mode: Some(riffra_core::RenderMode::Offline),
            ..Default::default()
        });

        // Assert
        assert_eq!(
            whole.pacing,
            RenderPacing {
                render_mode: riffra_core::RenderMode::Realtime,
                plugin_warm_up_seconds: 30.0,
                realtime_plugins: vec!["Vocal Synth".into()],
                cached_instruments: Vec::new(),
            }
        );
        assert_eq!(whole.graph.mixdown.plugin_warm_up_seconds, 30.0);
        assert_eq!(
            without_vocal.pacing,
            RenderPacing {
                render_mode: riffra_core::RenderMode::Offline,
                plugin_warm_up_seconds: 0.0,
                realtime_plugins: Vec::new(),
                cached_instruments: Vec::new(),
            }
        );
        assert_eq!(without_vocal.graph.mixdown.plugin_warm_up_seconds, 0.0);
        assert!(forced_offline.err().unwrap().contains("Vocal Synth"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn track_render_loads_only_the_plugins_on_the_selected_signal_path() {
        let root = std::env::temp_dir().join(format!(
            "riffra-track-render-plan-{}",
            riffra_core::new_instance_id()
        ));
        fs::create_dir_all(&root).unwrap();
        let plugin = root.join("effect.vst3");
        fs::write(&plugin, b"").unwrap();
        let effect = |id: &str| riffra_core::EffectDevice {
            id: id.try_into().unwrap(),
            name: "Effect".into(),
            bypassed: false,
            source: riffra_core::EffectDeviceSource::Vst3(riffra_core::Vst3Plugin {
                plugin_identifier: None,
                path: plugin.to_string_lossy().into_owned(),
                parameter_values: Vec::new(),
                state_data: None,
                program_index: None,
                disabled_placeholder: false,
            }),
        };
        let mut session = session_with_clips();
        session.arrangement.tracks[0]
            .effects
            .push(effect("selected-effect"));
        let mut unrelated = Track::audio("unrelated".try_into().unwrap(), "Unrelated".into());
        unrelated.effects.push(effect("unrelated-effect"));
        session.arrangement.tracks.push(unrelated);
        session
            .arrangement
            .automation_lanes
            .push(riffra_core::AutomationLane {
                id: "master-lane".try_into().unwrap(),
                target: riffra_core::AutomationTarget::MasterGain,
                interpolation: riffra_core::AutomationInterpolation::Step,
                points: vec![riffra_core::AutomationPoint {
                    id: "master-point".into(),
                    tick: TimelineTick(120),
                    value: -9.0,
                }],
            });
        let catalog = empty_catalog();
        let plan = build_render_plan(
            &test_db(&root),
            catalog,
            &session,
            &WorkState::for_song(&session),
            1,
            &RenderOptions {
                track_id: Some("instrument".try_into().unwrap()),
                ..Default::default()
            },
            None,
        )
        .unwrap();

        let tracks = &plan.graph.tracks;
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].id.as_str(), "instrument");
        assert!(!tracks[0].muted);
        assert!(tracks[0].solo);
        assert_eq!(tracks[0].effects.len(), 1);
        assert_eq!(tracks[1].id.as_str(), "unrelated");
        assert!(!tracks[1].solo);
        assert!(tracks[1].audio_clips.is_empty() && tracks[1].midi_clips.is_empty());
        assert!(tracks[1].effects.is_empty());
        assert_eq!(plan.graph.automation.len(), 1);
        assert_eq!(
            plan.graph.automation[0].target,
            riffra_core::AutomationTarget::MasterGain
        );
        assert_eq!(plan.graph.automation[0].points[0].value, -9.0);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_render_removes_empty_output_directory() {
        let root = std::env::temp_dir().join(format!(
            "riffra-failed-render-{}",
            riffra_core::new_instance_id()
        ));
        let catalog = empty_catalog();
        for failure in 0..3 {
            let cancelled = AtomicBool::new(false);
            let result = render_timeline_with_renderer(
                timeline_render_context(
                    &root,
                    catalog,
                    &session_with_clips(),
                    &WorkState::for_song(&session_with_clips()),
                    1,
                    RenderOptions::default(),
                ),
                |request, _| {
                    fs::write(request.destination(), b"incomplete wav").unwrap();
                    if failure == 0 {
                        return Err("render failed".into());
                    }
                    if failure == 1 {
                        cancelled.store(true, Ordering::Release);
                    }
                    Ok(Vec::new())
                },
                Some(&cancelled),
            );
            assert!(result.is_err());
            assert_eq!(fs::read_dir(root.join("renders")).unwrap().count(), 0);
            assert!(!root.join("exports").exists());
        }
        let _ = fs::remove_dir_all(root);
    }

    pub(super) fn create_managed_render(
        data_root: &Path,
        session: &CreativeSession,
        created_at_ms: u64,
    ) -> RenderResult {
        render_timeline_with_renderer(
            timeline_render_context(
                data_root,
                empty_catalog(),
                session,
                &WorkState::for_song(session),
                created_at_ms,
                RenderOptions::default(),
            ),
            |request, _| {
                fs::write(request.destination(), wav(request.sample_rate, 128)).unwrap();
                Ok(Vec::new())
            },
            None,
        )
        .unwrap()
    }

    #[test]
    fn render_outputs_and_exports_never_clobber_and_roll_back_partial_copies() {
        let root = std::env::temp_dir().join(format!(
            "riffra-render-export-{}",
            riffra_core::new_instance_id()
        ));
        let exports = root.join("exports");
        fs::create_dir_all(&exports).unwrap();
        let session = session_with_clips();
        let catalog = empty_catalog();
        let requested_output = exports.join("mix.wav");

        let rendered = render_timeline_with_renderer(
            timeline_render_context(
                &root,
                catalog,
                &session,
                &WorkState::for_song(&session),
                1,
                RenderOptions {
                    output_path: Some(requested_output.to_string_lossy().into_owned()),
                    ..RenderOptions::default()
                },
            ),
            |request, _| {
                fs::write(request.destination(), wav(request.sample_rate, 128)).unwrap();
                Ok(Vec::new())
            },
            None,
        )
        .unwrap();
        assert_eq!(
            PathBuf::from(rendered.exported_path.unwrap())
                .canonicalize()
                .unwrap(),
            requested_output.canonicalize().unwrap()
        );
        assert_eq!(
            fs::read(&requested_output).unwrap(),
            fs::read(&rendered.path).unwrap()
        );
        let manifest: serde_json::Value = serde_json::from_slice(
            &fs::read(
                Path::new(&rendered.path)
                    .parent()
                    .unwrap()
                    .join(history::MANIFEST),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(manifest["musicalRange"]["startTick"], 0);
        assert_eq!(manifest["musicalRange"]["endTick"], 2_400);
        assert_eq!(
            manifest["musicalRange"]["timebase"],
            serde_json::to_value(&session.arrangement.timebase).unwrap()
        );

        let cancelled_output = exports.join("cancelled.wav");
        let pending = render_timeline_pending(
            timeline_render_context(
                &root,
                catalog,
                &session,
                &WorkState::for_song(&session),
                4,
                RenderOptions {
                    output_path: Some(cancelled_output.to_string_lossy().into_owned()),
                    ..RenderOptions::default()
                },
            ),
            |request, _| {
                fs::write(request.destination(), wav(request.sample_rate, 128)).unwrap();
                Ok(Vec::new())
            },
            None,
            |_, _| {},
        )
        .unwrap();
        let cancelled_internal = PathBuf::from(&pending.result.path);
        let cancelled_asset = pending.result.asset_id.clone();
        let value = crate::jobs::serialize_result(&pending.result).unwrap();
        let mut output = pending.output;
        let registry = crate::jobs::JobRegistry::default();
        let (id, _) = registry.start(riffra_api::output::JobKind::Render);
        registry.cancel(&id).unwrap();
        assert!(!registry.complete_if_not_cancelled(&id, value, "done", move || output.commit()));
        assert!(!cancelled_internal.exists());
        assert!(!cancelled_output.exists());
        assert!(
            riffra_host::load(&test_db(&root), &cancelled_asset)
                .unwrap()
                .is_none()
        );

        let existing_output = exports.join("already-there.wav");
        fs::write(&existing_output, b"preserve existing file").unwrap();
        let failed_copy = render_timeline_with_renderer(
            timeline_render_context(
                &root,
                catalog,
                &session,
                &WorkState::for_song(&session),
                2,
                RenderOptions {
                    output_path: Some(existing_output.to_string_lossy().into_owned()),
                    ..RenderOptions::default()
                },
            ),
            |_, _| unreachable!("an existing output fails before rendering"),
            None,
        );
        assert!(
            failed_copy
                .unwrap_err()
                .contains("render output already exists")
        );
        assert_eq!(
            fs::read(&existing_output).unwrap(),
            b"preserve existing file"
        );
        let partial_output = exports.join("partial.wav");
        let render_output = PathBuf::from(&rendered.path);
        let failed_batch = history::copy_files_no_clobber(&[
            (render_output.clone(), partial_output.clone()),
            (render_output, existing_output.clone()),
        ]);
        assert!(
            failed_batch
                .unwrap_err()
                .contains("render output already exists")
        );
        assert!(!partial_output.exists());
        assert_eq!(
            fs::read(&existing_output).unwrap(),
            b"preserve existing file"
        );
        assert!(
            !fs::read_dir(root.join("renders"))
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .any(|path| {
                    path.file_name()
                        .unwrap()
                        .to_string_lossy()
                        .starts_with("render-2-")
                })
        );

        let stem_directory = exports.join("new").join("stems");
        let selection = select_stem_tracks(&session, true, &[]).unwrap();
        let mut stems = render_stems_pending(
            StemRenderContext {
                library_db: test_db(&root),
                built_in_instruments: catalog,
                instrument_cache: test_cache(),
                session: &session,
                work: &WorkState::for_song(&session),
                project_id: "project-render-export",
                source_revision: 3,
                created_at_ms: 3,
                selection,
                range: RenderRange::EntireArrangement,
                output_directory: Some(stem_directory.to_string_lossy().into_owned()),
                song_warnings: Vec::new(),
            },
            |request, _| {
                for (_, path) in request.capture_outputs() {
                    fs::write(path, wav(request.sample_rate, 128)).unwrap();
                }
                Ok(Vec::new())
            },
            None,
            |_, _| {},
        )
        .unwrap();
        assert_eq!(
            PathBuf::from(stems.result.exported_directory.as_ref().unwrap())
                .canonicalize()
                .unwrap(),
            stem_directory.canonicalize().unwrap()
        );
        assert_eq!(fs::read_dir(&stem_directory).unwrap().count(), 2);
        let internal_stem = PathBuf::from(&stems.result.stems[0].path);
        let exported_stem = stem_directory.join(internal_stem.file_name().unwrap());
        assert_eq!(
            fs::read(exported_stem).unwrap(),
            fs::read(&internal_stem).unwrap()
        );
        assert_eq!(
            fs::read(stem_directory.join(history::MANIFEST)).unwrap(),
            fs::read(internal_stem.parent().unwrap().join(history::MANIFEST)).unwrap()
        );
        stems.output.commit();

        let mut multi = session.clone();
        multi.arrangement.tracks[0].name = "First vocal".into();
        multi.arrangement.tracks.push(Track::instrument(
            "second".try_into().unwrap(),
            "Second vocal".into(),
        ));
        let mut second_clip = multi.arrangement.midi_clips[0].clone();
        second_clip.id = "second-clip".try_into().unwrap();
        second_clip.track_id = "second".try_into().unwrap();
        multi.arrangement.midi_clips.push(second_clip);
        let existing_stem = stem_directory.join("stem-002-Second vocal.wav");
        fs::write(&existing_stem, b"existing").unwrap();
        let failed = render_stems_pending(
            StemRenderContext {
                library_db: test_db(&root),
                built_in_instruments: catalog,
                instrument_cache: test_cache(),
                session: &multi,
                work: &WorkState::for_song(&multi),
                project_id: "project-render-export",
                source_revision: 5,
                created_at_ms: 5,
                selection: select_stem_tracks(&multi, true, &[]).unwrap(),
                range: RenderRange::EntireArrangement,
                output_directory: Some(stem_directory.to_string_lossy().into_owned()),
                song_warnings: Vec::new(),
            },
            |_, _| unreachable!("an existing stem fails before rendering"),
            None,
            |_, _| {},
        );
        assert!(matches!(failed, Err(error) if error.contains("render output already exists")));
        assert_eq!(fs::read(existing_stem).unwrap(), b"existing");
        assert!(!stem_directory.join("stem-001-First vocal.wav").exists());
        assert!(!fs::read_dir(root.join("renders")).unwrap().any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("render-5-")
        }));
        assert!(
            crate::library::search(&test_db(&root), "First vocal stem")
                .unwrap()
                .is_empty()
        );
        assert!(
            crate::library::search(&test_db(&root), "Second vocal stem")
                .unwrap()
                .is_empty()
        );
        drop(stems);
        fs::remove_dir_all(root).unwrap();
    }
    fn cache_test_root(label: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("riffra-{label}-{}", riffra_core::new_instance_id()));
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn save_realtime_instrument_catalog(root: &Path, plugin_path: &str, name: &str) {
        riffra_catalog::plugins::save(
            root,
            &riffra_api::output::ScanReport {
                root: root.to_string_lossy().into_owned(),
                started_at_ms: 0,
                finished_at_ms: 0,
                plugins: vec![riffra_api::output::PluginEntry {
                    id: "vst3-vocal-synth".into(),
                    name: name.into(),
                    vendor: None,
                    version: None,
                    identifier: None,
                    format: riffra_api::output::PluginFormat::Vst3,
                    role: Some(riffra_api::output::PluginRole::Instrument),
                    path: plugin_path.into(),
                    bundle: false,
                    modified_at_ms: None,
                    scan_state: riffra_api::output::PluginScanState::Validated,
                    realtime_warm_up_seconds: Some(30.0),
                    plays_own_score: false,
                }],
                issues: Vec::new(),
            },
        )
        .unwrap();
    }

    fn cached_instrument_session(plugin_path: &str) -> CreativeSession {
        let mut session = CreativeSession::new(1);
        let mut track = Track::instrument("instrument".try_into().unwrap(), "Vocal".into());
        track.instrument = Some(
            TrackInstrument::vst3(
                "instrument:vst3".try_into().unwrap(),
                "Vocal Synth".into(),
                plugin_path.into(),
            )
            .unwrap(),
        );
        session.arrangement.tracks.push(track);
        session.arrangement.midi_clips.push(MidiClip {
            instrument_control_events: Vec::new(),
            id: "clip:voice".try_into().unwrap(),
            name: "Voice".into(),
            track_id: "instrument".try_into().unwrap(),
            asset_id: None,
            start_tick: TimelineTick(0),
            duration_ticks: 1_920,
            notes: Vec::new(),
            events: Vec::new(),
            muted: false,
            loop_enabled: false,
            recording_take_id: None,
        });
        session
    }

    type CacheRenderCall = (riffra_core::RenderMode, bool, f64, Vec<String>);

    fn render_cached_timeline(
        root: &Path,
        project_id: &str,
        session: &CreativeSession,
        calls: &mut Vec<CacheRenderCall>,
    ) -> Result<RenderResult, String> {
        let calls = Mutex::new(calls);
        let work = WorkState::for_song(session);
        let mut context = timeline_render_context(
            root,
            empty_catalog(),
            session,
            &work,
            10,
            RenderOptions::default(),
        );
        context.project_id = Some(project_id);
        render_timeline_with_renderer(
            context,
            |request, _| {
                let instrument = request
                    .graph
                    .tracks
                    .first()
                    .is_some_and(|track| track.instrument.is_some());
                let clips = request
                    .graph
                    .tracks
                    .first()
                    .map(|track| {
                        track
                            .audio_clips
                            .iter()
                            .map(|clip| clip.path.clone())
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                calls.lock().unwrap().push((
                    request.render_mode,
                    instrument,
                    request.graph.mixdown.plugin_warm_up_seconds,
                    clips,
                ));
                let frames = if request.render_mode == riffra_core::RenderMode::Realtime {
                    let musical = request.graph.timebase.ticks_to_frames_between(
                        0,
                        request.end_tick,
                        request.sample_rate,
                    );
                    let tail =
                        (request.tail_seconds * f64::from(request.sample_rate)).round() as u64;
                    (musical + tail) as u32
                } else {
                    128
                };
                fs::write(request.destination(), wav(request.sample_rate, frames)).unwrap();
                Ok(Vec::new())
            },
            None,
        )
    }

    #[test]
    fn caches_realtime_instrument_before_mixdown_and_reuses_hit() {
        // Arrange
        let root = cache_test_root("render-cache-flow");
        let plugin_path = root.join("Vocal Synth.vst3");
        fs::write(&plugin_path, b"plugin").unwrap();
        let plugin_path = plugin_path.to_string_lossy().into_owned();
        save_realtime_instrument_catalog(&root, &plugin_path, "Vocal Synth");
        let session = cached_instrument_session(&plugin_path);
        let project_id = riffra_core::new_instance_id();
        let mut first_calls = Vec::new();

        // Act: the first render bakes the instrument cache, then renders the mixdown offline.
        let first = render_cached_timeline(&root, &project_id, &session, &mut first_calls).unwrap();

        // Assert
        assert_eq!(first_calls.len(), 2);
        assert_eq!(first_calls[0].0, riffra_core::RenderMode::Realtime);
        assert!(first_calls[0].1);
        assert_eq!(first_calls[0].2, 30.0);
        assert_eq!(first_calls[1].0, riffra_core::RenderMode::Offline);
        assert!(!first_calls[1].1);
        assert_eq!(first_calls[1].2, 0.0);
        assert_eq!(first_calls[1].3.len(), 1);
        assert!(first_calls[1].3[0].ends_with(".wav"));
        let synthesized_at_ms = first.pacing.cached_instruments[0].synthesized_at_ms;
        assert_eq!(
            first.pacing,
            RenderPacing {
                render_mode: riffra_core::RenderMode::Offline,
                plugin_warm_up_seconds: 0.0,
                realtime_plugins: Vec::new(),
                cached_instruments: vec![CachedInstrumentUse {
                    track_id: "instrument".try_into().unwrap(),
                    origin: CachedInstrumentOrigin::Synthesized,
                    synthesized_at_ms,
                }],
            }
        );
        let cache_dir = root
            .join("projects")
            .join(&project_id)
            .join("cache")
            .join("track-instruments");
        assert_eq!(fs::read_dir(&cache_dir).unwrap().count(), 2);

        // Act: a downstream EQ change reuses the cached Pre-FX instrument audio.
        let mut changed = session.clone();
        changed.arrangement.tracks[0].effects.push(
            EffectDevice::internal(
                "device:eq".try_into().unwrap(),
                "EQ".into(),
                riffra_core::InternalEffect::new(riffra_core::InternalEffectType::Eq),
            )
            .unwrap(),
        );
        let mut second_calls = Vec::new();
        let second =
            render_cached_timeline(&root, &project_id, &changed, &mut second_calls).unwrap();

        // Assert
        assert_eq!(second_calls.len(), 1);
        assert_eq!(second_calls[0].0, riffra_core::RenderMode::Offline);
        assert!(!second_calls[0].1);
        assert_eq!(second_calls[0].2, 0.0);
        assert_eq!(second_calls[0].3, first_calls[1].3);
        assert_eq!(
            second.pacing,
            RenderPacing {
                render_mode: riffra_core::RenderMode::Offline,
                plugin_warm_up_seconds: 0.0,
                realtime_plugins: Vec::new(),
                cached_instruments: vec![CachedInstrumentUse {
                    track_id: "instrument".try_into().unwrap(),
                    origin: CachedInstrumentOrigin::Reused,
                    synthesized_at_ms,
                }],
            }
        );
        assert_eq!(fs::read_dir(&cache_dir).unwrap().count(), 2);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stems_leave_unselected_instruments_with_controls_unsynthesized() {
        // Arrange: the unselected vocal plays longer than the selected bass.
        let root = cache_test_root("render-stems-unselected");
        let plugin_path = root.join("Vocal Synth.vst3");
        fs::write(&plugin_path, b"plugin").unwrap();
        let plugin_path = plugin_path.to_string_lossy().into_owned();
        save_realtime_instrument_catalog(&root, &plugin_path, "Vocal Synth");
        let mut session = cached_instrument_session(&plugin_path);
        let arrangement = &mut session.arrangement;
        arrangement.midi_clips[0].instrument_control_events =
            vec![riffra_core::InstrumentControlEvent {
                id: "control:pedal".into(),
                tick: TimelineTick(0),
                source_order: 0,
                kind: riffra_core::InstrumentControlEventKind::SustainPedal { down: true },
            }];
        arrangement
            .tracks
            .push(Track::instrument("bass".try_into().unwrap(), "Bass".into()));
        arrangement.midi_clips.push(MidiClip {
            id: "clip:bass".try_into().unwrap(),
            track_id: "bass".try_into().unwrap(),
            duration_ticks: 960,
            instrument_control_events: Vec::new(),
            ..arrangement.midi_clips[0].clone()
        });
        let calls = AtomicUsize::new(0);

        // Act
        let pending = render_stems_pending(
            StemRenderContext {
                library_db: test_db(&root),
                built_in_instruments: empty_catalog(),
                instrument_cache: test_cache(),
                session: &session,
                work: &WorkState::for_song(&session),
                project_id: &riffra_core::new_instance_id(),
                source_revision: 1,
                created_at_ms: 10,
                selection: select_stem_tracks(&session, false, &["bass".try_into().unwrap()])
                    .unwrap(),
                range: RenderRange::EntireArrangement,
                output_directory: None,
                song_warnings: Vec::new(),
            },
            |request, _| {
                calls.fetch_add(1, Ordering::Relaxed);
                let [vocal, bass] = request.graph.tracks.as_slice() else {
                    panic!("every Track keeps its channel");
                };
                assert!(vocal.instrument.is_none());
                assert!(vocal.midi_clips.is_empty() && vocal.audio_clips.is_empty());
                assert_eq!(bass.midi_clips.len(), 1);
                assert_eq!(request.graph.mixdown.musical_end_tick, 1_920);
                for (_, path) in request.capture_outputs() {
                    fs::write(path, wav(request.sample_rate, 128)).unwrap();
                }
                Ok(Vec::new())
            },
            None,
            |_, _| {},
        )
        .unwrap();

        // Assert
        assert_eq!(calls.into_inner(), 1);
        assert_eq!(pending.result.end_tick, 1_920);
        assert_eq!(
            pending.result.pacing.render_mode,
            riffra_core::RenderMode::Offline
        );
        drop(pending);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn explicit_offline_miss_requires_an_initial_cache_bake() {
        // Arrange
        let root = cache_test_root("render-cache-offline-miss");
        let plugin_path = root.join("Vocal Synth.vst3");
        fs::write(&plugin_path, b"plugin").unwrap();
        let plugin_path = plugin_path.to_string_lossy().into_owned();
        save_realtime_instrument_catalog(&root, &plugin_path, "Vocal Synth");
        let session = cached_instrument_session(&plugin_path);
        let work = WorkState::for_song(&session);
        let project_id = riffra_core::new_instance_id();
        let mut context = timeline_render_context(
            &root,
            empty_catalog(),
            &session,
            &work,
            10,
            RenderOptions {
                render_mode: Some(riffra_core::RenderMode::Offline),
                ..RenderOptions::default()
            },
        );
        context.project_id = Some(&project_id);
        let rendered = AtomicBool::new(false);

        // Act
        let result = render_timeline_with_renderer(
            context,
            |_, _| {
                rendered.store(true, Ordering::Relaxed);
                Ok(Vec::new())
            },
            None,
        );

        // Assert
        let error = result.expect_err("offline cache miss must fail");
        assert!(error.contains("Vocal Synth"));
        assert!(error.contains("initial real-time cache bake"));
        assert!(!rendered.into_inner());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cancelled_cache_bake_removes_the_staged_file() {
        // Arrange
        let root = cache_test_root("render-cache-cancel");
        let plugin_path = root.join("Vocal Synth.vst3");
        fs::write(&plugin_path, b"plugin").unwrap();
        let plugin_path = plugin_path.to_string_lossy().into_owned();
        save_realtime_instrument_catalog(&root, &plugin_path, "Vocal Synth");
        let session = cached_instrument_session(&plugin_path);
        let work = WorkState::for_song(&session);
        let project_id = riffra_core::new_instance_id();
        let mut context = timeline_render_context(
            &root,
            empty_catalog(),
            &session,
            &work,
            10,
            RenderOptions::default(),
        );
        context.project_id = Some(&project_id);
        let cancelled = AtomicBool::new(false);
        let mut progress_messages = Vec::new();

        // Act
        let result = render_timeline_pending(
            context,
            |request, _| {
                let musical = request.graph.timebase.ticks_to_frames_between(
                    0,
                    request.end_tick,
                    request.sample_rate,
                );
                let tail = (request.tail_seconds * f64::from(request.sample_rate)).round() as u64;
                fs::write(
                    request.destination(),
                    wav(request.sample_rate, (musical + tail) as u32),
                )
                .unwrap();
                cancelled.store(true, Ordering::Release);
                Ok(Vec::new())
            },
            Some(&cancelled),
            |_, message| progress_messages.push(message),
        );

        // Assert
        assert!(result.is_err());
        assert!(
            progress_messages
                .iter()
                .any(|message| message.contains("synthesizing Track Instruments"))
        );
        let cache_dir = root
            .join("projects")
            .join(&project_id)
            .join("cache")
            .join("track-instruments");
        if cache_dir.exists() {
            assert_eq!(fs::read_dir(&cache_dir).unwrap().count(), 0);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn pre_fx_mini_session_isolates_the_target_instrument() {
        // Arrange
        let root = cache_test_root("render-cache-mini-session");
        save_realtime_instrument_catalog(&root, "instrument.vst3", "Vocal Synth");
        let mut session = cached_instrument_session("instrument.vst3");
        let track_id: TrackId = "instrument".try_into().unwrap();
        session.arrangement.tracks[0].gain_db = 6.0;
        session.arrangement.tracks[0].pan = 0.5;
        session.arrangement.tracks[0].pan_law = riffra_core::PanLaw::EqualPower;
        session.arrangement.tracks[0].output_bus_id = Some("bus:group".into());
        session.arrangement.tracks[0].effects.push(
            EffectDevice::internal(
                "device:eq".try_into().unwrap(),
                "EQ".into(),
                riffra_core::InternalEffect::new(riffra_core::InternalEffectType::Eq),
            )
            .unwrap(),
        );
        session.arrangement.audio_clips.push(AudioClip::full_source(
            "clip:audio".try_into().unwrap(),
            "Audio".into(),
            track_id.clone(),
            riffra_core::mint_asset_id(),
            TimelineTick(0),
            48_000,
            48_000,
        ));
        session
            .arrangement
            .tracks
            .push(Track::audio("other".try_into().unwrap(), "Other".into()));
        session.arrangement.mixer.buses.push(riffra_core::MixBus {
            id: "bus:group".into(),
            name: "Group".into(),
            kind: riffra_core::MixBusKind::Group,
            gain_db: -6.0,
            pan: 0.0,
            pan_law: riffra_core::PanLaw::EqualPower,
            effects: vec![
                EffectDevice::internal(
                    "bus:eq".try_into().unwrap(),
                    "EQ".into(),
                    riffra_core::InternalEffect::new(riffra_core::InternalEffectType::Eq),
                )
                .unwrap(),
            ],
        });
        session.arrangement.mixer.master_effects.push(
            EffectDevice::internal(
                "master:eq".try_into().unwrap(),
                "EQ".into(),
                riffra_core::InternalEffect::new(riffra_core::InternalEffectType::Eq),
            )
            .unwrap(),
        );
        session.arrangement.mixer.sends.push(riffra_core::Send {
            id: "send:1".try_into().unwrap(),
            track_id: track_id.clone(),
            return_bus_id: "bus:return".into(),
            level_db: -3.0,
            position: riffra_core::SendPosition::PostFader,
            enabled: true,
        });
        session
            .arrangement
            .mixer
            .sidechain_sends
            .push(riffra_core::SidechainSend {
                id: "sidechain:1".try_into().unwrap(),
                source_track_id: "other".try_into().unwrap(),
                target_device_id: "bus:eq".try_into().unwrap(),
                level_db: -6.0,
                position: riffra_core::SendPosition::PreFader,
                enabled: true,
            });
        session.arrangement.automation_lanes = vec![
            riffra_core::AutomationLane {
                id: "lane:instrument".try_into().unwrap(),
                target: riffra_core::AutomationTarget::DeviceParameter {
                    device_id: "instrument:vst3".try_into().unwrap(),
                    parameter_id: "Gain".into(),
                },
                interpolation: riffra_core::AutomationInterpolation::Linear,
                points: vec![riffra_core::AutomationPoint {
                    id: "point:instrument".into(),
                    tick: TimelineTick(0),
                    value: 0.5,
                }],
            },
            riffra_core::AutomationLane {
                id: "lane:track".try_into().unwrap(),
                target: riffra_core::AutomationTarget::TrackMix {
                    track_id: track_id.clone(),
                    parameter: riffra_core::TrackMixParameter::Volume,
                },
                interpolation: riffra_core::AutomationInterpolation::Linear,
                points: vec![riffra_core::AutomationPoint {
                    id: "point:track".into(),
                    tick: TimelineTick(0),
                    value: -6.0,
                }],
            },
            riffra_core::AutomationLane {
                id: "lane:effect".try_into().unwrap(),
                target: riffra_core::AutomationTarget::DeviceParameter {
                    device_id: "device:eq".try_into().unwrap(),
                    parameter_id: "gain".into(),
                },
                interpolation: riffra_core::AutomationInterpolation::Linear,
                points: vec![riffra_core::AutomationPoint {
                    id: "point:effect".into(),
                    tick: TimelineTick(0),
                    value: 0.5,
                }],
            },
        ];
        session.settings.master_db = -6.0;
        session.settings.mixdown.musical_end_tick = 100;
        session.settings.mixdown.fade_out_seconds = 1.0;
        session.settings.mixdown.mastering = Some(riffra_core::LoudnessMastering {
            integrated_lufs: -14.0,
            true_peak_db: -1.0,
            loudness_range_lu: None,
        });
        let mut work = WorkState::for_song(&session);
        work.loop_range = riffra_core::TimelineLoopRange {
            enabled: true,
            start_tick: TimelineTick(0),
            end_tick: TimelineTick(480),
        };
        work.metronome_enabled = true;
        let track_work = work.track_mut(&track_id);
        track_work.muted = true;
        track_work.solo = true;
        let target = instrument_cache::cache_targets(
            &session,
            &root,
            &SharedRenderConditions {
                process_start_tick: 0,
                start_tick: 0,
                end_tick: 3_840,
                song_end_tick: 3_840,
                tail_seconds: 0.25,
                block_size: 512,
                sample_rate: 48_000,
            },
        )
        .unwrap()
        .remove(0);

        // Act
        let (mini, mini_work) = pre_fx_mini_session(&session, &target).unwrap();

        // Assert
        assert_eq!(mini.arrangement.tracks.len(), 1);
        let track = &mini.arrangement.tracks[0];
        assert_eq!(track.id, track_id);
        assert_eq!(track.gain_db, 0.0);
        assert_eq!(track.pan, 0.0);
        assert_eq!(track.pan_law, riffra_core::PanLaw::UnityCenterStereo);
        assert!(track.effects.is_empty());
        assert!(track.output_bus_id.is_none());
        assert!(track.external_audio_source_track_ids.is_empty());
        assert!(mini.arrangement.audio_clips.is_empty());
        assert_eq!(mini.arrangement.midi_clips.len(), 1);
        assert_eq!(mini.arrangement.midi_clips[0].track_id, track_id);
        assert_eq!(mini.arrangement.automation_lanes.len(), 1);
        assert_eq!(
            mini.arrangement.automation_lanes[0].target,
            riffra_core::AutomationTarget::DeviceParameter {
                device_id: "instrument:vst3".try_into().unwrap(),
                parameter_id: "Gain".into(),
            }
        );
        assert!(mini.arrangement.mixer.buses.is_empty());
        assert!(mini.arrangement.mixer.sends.is_empty());
        assert!(mini.arrangement.mixer.sidechain_sends.is_empty());
        assert!(mini.arrangement.mixer.master_effects.is_empty());
        assert_eq!(mini.settings.master_db, 0.0);
        assert_eq!(mini.settings.mixdown.musical_end_tick, 3_840);
        assert_eq!(mini.settings.mixdown.fade_out_seconds, 0.0);
        assert!(mini.settings.mixdown.mastering.is_none());
        assert!(!mini_work.loop_range.enabled);
        assert!(!mini_work.metronome_enabled);
        assert_eq!(
            mini_work.render.tail_seconds,
            target.range.synthesis_tail_seconds
        );
        assert_eq!(mini_work.render.sample_rate, Some(48_000));
        assert!(!mini_work.track(&track_id).muted);
        assert!(!mini_work.track(&track_id).solo);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn capture_reports_cache_progress_and_renders_offline() {
        // Arrange
        let root = cache_test_root("render-cache-capture");
        let plugin_path = root.join("Vocal Synth.vst3");
        fs::write(&plugin_path, b"plugin").unwrap();
        let plugin_path = plugin_path.to_string_lossy().into_owned();
        save_realtime_instrument_catalog(&root, &plugin_path, "Vocal Synth");
        let session = cached_instrument_session(&plugin_path);
        let work = WorkState::for_song(&session);
        let project_id = riffra_core::new_instance_id();
        let params = riffra_api::params::RenderCaptureParams {
            targets: vec![CaptureTarget::Master],
            ..Default::default()
        };
        let mut progress_messages = Vec::new();
        let render_calls = AtomicUsize::new(0);

        // Act
        let pending = render_capture_pending(
            CaptureRenderContext {
                library_db: test_db(&root),
                built_in_instruments: empty_catalog(),
                instrument_cache: test_cache(),
                session: &session,
                work: &work,
                project_id: &project_id,
                source_revision: 1,
                created_at_ms: 10,
                params,
                song_warnings: Vec::new(),
            },
            |request, _| {
                render_calls.fetch_add(1, Ordering::Relaxed);
                match &request.output {
                    OfflineRenderTarget::Mixdown(path) => {
                        assert_eq!(request.render_mode, riffra_core::RenderMode::Realtime);
                        let musical = request.graph.timebase.ticks_to_frames_between(
                            0,
                            request.end_tick,
                            request.sample_rate,
                        );
                        let tail =
                            (request.tail_seconds * f64::from(request.sample_rate)).round() as u64;
                        fs::write(path, wav(request.sample_rate, (musical + tail) as u32)).unwrap();
                    }
                    OfflineRenderTarget::Captures { outputs, .. } => {
                        assert_eq!(request.render_mode, riffra_core::RenderMode::Offline);
                        for (_, path) in outputs {
                            fs::write(path, wav(request.sample_rate, 128)).unwrap();
                        }
                    }
                }
                Ok(Vec::new())
            },
            None,
            |_, message| progress_messages.push(message),
        )
        .unwrap();

        // Assert
        assert_eq!(render_calls.into_inner(), 2);
        assert!(
            progress_messages
                .iter()
                .any(|message| message.contains("synthesizing Track Instruments"))
        );
        assert_eq!(
            pending.result.pacing.render_mode,
            riffra_core::RenderMode::Offline
        );
        assert_eq!(
            pending.result.pacing.cached_instruments[0].origin,
            CachedInstrumentOrigin::Synthesized
        );
        drop(pending);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn plugin_identifier_selects_the_catalog_component_for_cache_and_pacing() {
        // Arrange
        let root = cache_test_root("render-cache-components");
        let plugin_path = root.join("Voice.vst3");
        fs::write(&plugin_path, b"plugin").unwrap();
        let plugin_path = plugin_path.to_string_lossy().into_owned();
        let entry = |id: &str, name: &str, identifier: &str, warm_up_seconds: Option<f64>| {
            riffra_api::output::PluginEntry {
                id: id.into(),
                name: name.into(),
                vendor: None,
                version: None,
                identifier: Some(identifier.into()),
                format: riffra_api::output::PluginFormat::Vst3,
                role: Some(riffra_api::output::PluginRole::Instrument),
                path: plugin_path.clone(),
                bundle: true,
                modified_at_ms: None,
                scan_state: riffra_api::output::PluginScanState::Validated,
                realtime_warm_up_seconds: warm_up_seconds,
                plays_own_score: false,
            }
        };
        riffra_catalog::plugins::save(
            &root,
            &riffra_api::output::ScanReport {
                root: root.to_string_lossy().into_owned(),
                started_at_ms: 0,
                finished_at_ms: 0,
                plugins: vec![
                    entry("voice-a", "Voice A", "class-a", None),
                    entry("voice-b", "Voice B", "class-b", Some(12.0)),
                ],
                issues: Vec::new(),
            },
        )
        .unwrap();
        let mut session_b = cached_instrument_session(&plugin_path);
        session_b.arrangement.tracks[0]
            .instrument
            .as_mut()
            .and_then(TrackInstrument::as_vst3_mut)
            .unwrap()
            .plugin_identifier = Some("class-b".into());
        let mut session_a = session_b.clone();
        session_a.arrangement.tracks[0]
            .instrument
            .as_mut()
            .and_then(TrackInstrument::as_vst3_mut)
            .unwrap()
            .plugin_identifier = Some("class-a".into());
        let project_id = riffra_core::new_instance_id();

        // Act
        let mut calls_b = Vec::new();
        let _ = render_cached_timeline(&root, &project_id, &session_b, &mut calls_b).unwrap();
        let mut calls_a = Vec::new();
        let _ = render_cached_timeline(&root, &project_id, &session_a, &mut calls_a).unwrap();
        let pacing_b = resolve_pacing(&root, &session_b, None, Vec::new()).unwrap();
        let pacing_a = resolve_pacing(&root, &session_a, None, Vec::new()).unwrap();

        // Assert
        assert_eq!(calls_b.len(), 2);
        assert_eq!(calls_b[0].0, riffra_core::RenderMode::Realtime);
        assert_eq!(calls_b[0].2, 12.0);
        assert_eq!(calls_b[1].0, riffra_core::RenderMode::Offline);
        assert_eq!(calls_a.len(), 1);
        assert_eq!(calls_a[0].0, riffra_core::RenderMode::Offline);
        assert_eq!(pacing_b.plugin_warm_up_seconds, 12.0);
        assert_eq!(pacing_b.render_mode, riffra_core::RenderMode::Realtime);
        assert_eq!(pacing_a.render_mode, riffra_core::RenderMode::Offline);
        assert_eq!(pacing_a.plugin_warm_up_seconds, 0.0);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn pacing_excludes_cached_instrument_tracks() {
        // Arrange
        let root = cache_test_root("render-cache-pacing");
        let plugin_path = root.join("Vocal Synth.vst3");
        fs::write(&plugin_path, b"plugin").unwrap();
        let plugin_path = plugin_path.to_string_lossy().into_owned();
        save_realtime_instrument_catalog(&root, &plugin_path, "Vocal Synth");
        let session = cached_instrument_session(&plugin_path);
        let cached_instruments = vec![CachedInstrumentUse {
            track_id: "instrument".try_into().unwrap(),
            origin: CachedInstrumentOrigin::Reused,
            synthesized_at_ms: 7,
        }];

        // Act
        let uncached = resolve_pacing(&root, &session, None, Vec::new()).unwrap();
        let cached = resolve_pacing(&root, &session, None, cached_instruments.clone()).unwrap();
        let cached_realtime = resolve_pacing(
            &root,
            &session,
            Some(riffra_core::RenderMode::Realtime),
            cached_instruments.clone(),
        )
        .unwrap();

        // Assert
        assert_eq!(
            uncached,
            RenderPacing {
                render_mode: riffra_core::RenderMode::Realtime,
                plugin_warm_up_seconds: 30.0,
                realtime_plugins: vec!["Vocal Synth".into()],
                cached_instruments: Vec::new(),
            }
        );
        assert_eq!(
            cached,
            RenderPacing {
                render_mode: riffra_core::RenderMode::Offline,
                plugin_warm_up_seconds: 0.0,
                realtime_plugins: Vec::new(),
                cached_instruments,
            }
        );
        assert_eq!(cached_realtime, cached);
        fs::remove_dir_all(root).unwrap();
    }
}
