//! Rendered auditions: one range of one revision written to the audition cache.
//!
//! An audition is heard from a plain WAV file, so it never becomes a Render or
//! an Asset. The file is named after the revision, the range, and the part of
//! the work state baked into the audio, which lets an audition whose audio is
//! unchanged reuse the file already rendered. The audio is rendered next to
//! that file and published by a rename, so a cancelled or failed render never
//! leaves audio the next audition would play.

use super::{
    OfflineRenderRequest, PlanOutput, RenderWorker, build_render_plan, render_conditions,
    render_plan_output, resolve_range,
};
use riffra_api::params::{RenderOptions, RenderRange};
use riffra_catalog::instrument::BuiltInInstrumentCatalog;
use riffra_core::{BusWork, CreativeSession, RevisionNumber, TickRange, TrackWork, WorkState};
use riffra_host::LibraryDb;
use sha2::{Digest, Sha256};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::SystemTime;

/// Rendered auditions kept per Project.
const AUDITION_CACHE_LIMIT: usize = 8;

/// Prefix of the hidden file a render fills before the cache file is published.
const STAGING_PREFIX: &str = ".riffra-audition-";

const AUDITION_CACHE_DIRECTORY: &str = "audition";

const RETIRED_CACHE_PREFIX: &str = ".riffra-audition-retired-";

/// The part of a revision an audition file holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AuditionExtent {
    Range(TickRange),
    EntireArrangement,
}

/// The inputs of one rendered audition.
pub(crate) struct AuditionRenderContext<'a> {
    pub(crate) library_db: LibraryDb,
    pub(crate) built_in_instruments: &'a BuiltInInstrumentCatalog,
    /// Song content of the auditioned revision.
    pub(crate) session: &'a CreativeSession,
    /// Work state of the audition, expressed at the revision's PPQ.
    pub(crate) work: &'a WorkState,
    /// Part of the revision the audition file holds.
    pub(crate) extent: AuditionExtent,
}

/// Renders the audition into the file the projection plays.
///
/// # Errors
///
/// Returns an error when the range cannot be rendered or the worker fails. The
/// cache file then stays absent, so the next audition renders again instead of
/// playing the audio that is left.
pub(crate) fn render_audition(
    renderer: &RenderWorker,
    context: AuditionRenderContext<'_>,
    output: &Path,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    render_audition_with(context, output, Some(cancelled), |request| {
        renderer.render_timeline_offline_cancellable(request, cancelled)
    })
}

/// Renders the audition with the renderer a caller supplies.
fn render_audition_with(
    context: AuditionRenderContext<'_>,
    output: &Path,
    cancelled: Option<&AtomicBool>,
    render: impl FnOnce(OfflineRenderRequest) -> Result<Vec<String>, String>,
) -> Result<(), String> {
    let AuditionRenderContext {
        library_db,
        built_in_instruments,
        session,
        work,
        extent,
    } = context;
    let (range, include_end_events) = match extent {
        AuditionExtent::Range(range) => (range, false),
        AuditionExtent::EntireArrangement => {
            let (start_tick, end_tick) =
                resolve_range(session, work, &RenderRange::EntireArrangement)?;
            (
                TickRange {
                    start_tick,
                    end_tick,
                },
                true,
            )
        }
    };
    let conditions = render_conditions(
        session,
        work,
        range.start_tick,
        range.end_tick,
        work.render.tail_seconds,
    )?;
    let plan = build_render_plan(
        &library_db,
        built_in_instruments,
        session,
        work,
        riffra_core::now_ms(),
        &RenderOptions::default(),
        Some(&conditions),
    )?;
    let directory = output
        .parent()
        .ok_or_else(|| "audition output has no parent directory".to_string())?;
    fs::create_dir_all(directory)
        .map_err(|error| format!("audition cache folder could not be created: {error}"))?;
    let staging = StagingAudition::create(directory)?;
    render_plan_output(
        &plan,
        PlanOutput {
            file: &staging.path,
            include_end_events,
            normalize: false,
            cancelled,
        },
        render,
    )?;
    staging.publish(output)?;
    prune_audition_cache(directory);
    Ok(())
}

/// A hidden file a render fills before the audition cache file is published.
struct StagingAudition {
    path: PathBuf,
    published: bool,
}

impl StagingAudition {
    /// Claims a staging name in the directory the cache file belongs to.
    fn create(directory: &Path) -> Result<Self, String> {
        loop {
            let path = directory.join(format!(
                "{STAGING_PREFIX}{}.tmp",
                riffra_core::new_instance_id()
            ));
            match fs::File::create_new(&path) {
                Ok(_) => {
                    return Ok(Self {
                        path,
                        published: false,
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(format!(
                        "audition staging file could not be created: {error}"
                    ));
                }
            }
        }
    }

    /// Publishes the rendered audio as the cache file.
    ///
    /// A cache file already there belongs to another audition of the same
    /// revision, range, and work state, so it holds the same audio and stays.
    fn publish(mut self, destination: &Path) -> Result<(), String> {
        match riffra_host::rename_without_replace(&self.path, destination) {
            Ok(()) => {
                self.published = true;
                Ok(())
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(format!(
                "audition audio could not be published at {}: {error}",
                destination.display()
            )),
        }
    }
}

impl Drop for StagingAudition {
    fn drop(&mut self) {
        if !self.published
            && let Err(error) = fs::remove_file(&self.path)
            && error.kind() != io::ErrorKind::NotFound
        {
            tracing::error!(%error, path = %self.path.display(), "audition staging file cleanup failed");
        }
    }
}

/// Returns the cache file of one audition. The part of the work state baked
/// into the audio is part of the name, so a change heard only at playback or
/// never heard keeps the file.
///
/// # Errors
///
/// Returns an error when the work state cannot be encoded.
pub(crate) fn audition_output_path(
    data_root: &Path,
    project_id: &str,
    revision: RevisionNumber,
    extent: AuditionExtent,
    work: &WorkState,
) -> Result<PathBuf, String> {
    let encoded = serde_json::to_vec(&baked_work(work))
        .map_err(|error| format!("audition work state could not be encoded: {error}"))?;
    let digest = Sha256::digest(encoded);
    let work_hash = digest
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let name = match extent {
        AuditionExtent::Range(range) => format!(
            "{revision}-{}-{}-{work_hash}.wav",
            range.start_tick, range.end_tick
        ),
        AuditionExtent::EntireArrangement => format!("{revision}-entire-{work_hash}.wav"),
    };
    Ok(data_root
        .join("cache")
        .join(AUDITION_CACHE_DIRECTORY)
        .join(project_id)
        .join(name))
}

/// Returns `work` with every part that does not reach the rendered audio reset:
/// the playback settings the audition's projection applies, and the settings
/// for recording and display. The parts left are baked into the audio: mute,
/// solo, and the render conditions. Naming the parts to reset rather than the
/// parts to keep makes a part added later cost a render instead of replaying
/// stale audio.
fn baked_work(work: &WorkState) -> WorkState {
    let mut baked = work.clone();
    baked.loop_range = Default::default();
    baked.punch_range = None;
    baked.markers.clear();
    baked.count_in_beats = 0;
    baked.metronome_enabled = false;
    baked.metronome_sound = Default::default();
    baked.note.clear();
    let reset = TrackWork::default();
    for track in baked.tracks.values_mut() {
        track.armed = reset.armed;
        track.monitoring = reset.monitoring;
        track.color = None;
        track.audio_input = None;
        track.midi_input = reset.midi_input.clone();
    }
    // A Track or Bus without an entry uses the default, so a default entry
    // must not name another file.
    baked.tracks.retain(|_, track| *track != reset);
    baked.buses.retain(|_, bus| *bus != BusWork::default());
    baked
}

/// Drops the rendered auditions of a Project that is closing.
pub(crate) fn remove_audition_cache(data_root: &Path, project_id: &str) {
    remove_directory(
        &data_root
            .join("cache")
            .join(AUDITION_CACHE_DIRECTORY)
            .join(project_id),
    );
}

/// Empties the audition cache of a Host that is starting.
pub(crate) fn clear_audition_cache(data_root: &Path) -> AuditionCacheCleanup {
    let cache_root = data_root.join("cache");
    let mut directories = retired_audition_directories(&cache_root);
    let current = cache_root.join(AUDITION_CACHE_DIRECTORY);
    let retired = cache_root.join(format!(
        "{RETIRED_CACHE_PREFIX}{}",
        riffra_core::new_instance_id()
    ));
    match fs::rename(&current, &retired) {
        Ok(()) => directories.push(retired),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            tracing::warn!(
                %error,
                path = %current.display(),
                "audition cache could not be moved aside"
            );
        }
    }
    if directories.is_empty() {
        return AuditionCacheCleanup { worker: None };
    }
    let worker = std::thread::Builder::new()
        .name("riffra-audition-cache-cleanup".into())
        .spawn(move || {
            for directory in directories {
                remove_directory(&directory);
            }
        })
        .map_err(|error| tracing::warn!(%error, "audition cache cleanup thread could not start"))
        .ok();
    AuditionCacheCleanup { worker }
}

/// Background deletion of audition caches moved aside at Host startup.
pub(crate) struct AuditionCacheCleanup {
    worker: Option<std::thread::JoinHandle<()>>,
}

impl AuditionCacheCleanup {
    /// Waits for the background deletion to finish.
    pub(crate) fn join(mut self) {
        self.join_worker();
    }

    fn join_worker(&mut self) {
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            tracing::warn!("audition cache cleanup thread panicked");
        }
    }
}

impl Drop for AuditionCacheCleanup {
    fn drop(&mut self) {
        self.join_worker();
    }
}

fn retired_audition_directories(cache_root: &Path) -> Vec<PathBuf> {
    let entries = match fs::read_dir(cache_root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => {
            tracing::warn!(
                %error,
                path = %cache_root.display(),
                "audition cache directory could not be read"
            );
            return Vec::new();
        }
    };
    entries
        .filter_map(|entry| match entry {
            Ok(entry)
                if entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(RETIRED_CACHE_PREFIX) =>
            {
                Some(entry.path())
            }
            Ok(_) => None,
            Err(error) => {
                tracing::warn!(
                    %error,
                    path = %cache_root.display(),
                    "audition cache entry could not be read"
                );
                None
            }
        })
        .collect()
}

/// Keeps the newest [`AUDITION_CACHE_LIMIT`] files of one Project's cache folder.
fn prune_audition_cache(directory: &Path) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut files = entries
        .filter_map(Result::ok)
        // A staging file belongs to a render in flight, not to the cache.
        .filter(|entry| {
            !entry
                .file_name()
                .to_string_lossy()
                .starts_with(STAGING_PREFIX)
        })
        .filter_map(|entry| {
            let path = entry.path();
            let modified = entry.metadata().and_then(|data| data.modified()).ok()?;
            path.is_file().then_some((modified, path))
        })
        .collect::<Vec<(SystemTime, PathBuf)>>();
    if files.len() <= AUDITION_CACHE_LIMIT {
        return;
    }
    files.sort_by_key(|file| file.0);
    let excess = files.len() - AUDITION_CACHE_LIMIT;
    for (_, path) in files.into_iter().take(excess) {
        if let Err(error) = fs::remove_file(&path) {
            tracing::warn!(%error, path = %path.display(), "audition cache file could not be removed");
        }
    }
}

/// Removes one cache directory, ignoring its absence.
fn remove_directory(directory: &Path) {
    if let Err(error) = fs::remove_dir_all(directory)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(%error, path = %directory.display(), "audition cache could not be removed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_core::{AssetKind, AudioClip, Marker, TimelineTick, Track};

    struct TempRoot(PathBuf);

    impl TempRoot {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "riffra-audition-render-{}-{}",
                std::process::id(),
                riffra_core::new_instance_id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// A song whose only Clip reads a registered WAV file.
    fn session_with_audio(root: &Path) -> CreativeSession {
        let source = root.join("sources").join("take.wav");
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, crate::render::tests::wav(48_000, 48_000)).unwrap();
        let asset = riffra_host::register(
            &LibraryDb::open(root).unwrap(),
            AssetKind::Audio,
            "Take",
            &source.to_string_lossy(),
            None,
        )
        .unwrap();
        let mut session = CreativeSession::new(1);
        session.arrangement.tracks.push(Track::audio(
            "track:audio".try_into().unwrap(),
            "Audio".into(),
        ));
        session.arrangement.audio_clips.push(AudioClip::full_source(
            "clip:audio".try_into().unwrap(),
            "Take".into(),
            "track:audio".try_into().unwrap(),
            asset,
            TimelineTick(0),
            48_000,
            48_000,
        ));
        session
    }

    fn render_context<'a>(
        root: &Path,
        session: &'a CreativeSession,
        work: &'a WorkState,
        range: TickRange,
    ) -> AuditionRenderContext<'a> {
        AuditionRenderContext {
            library_db: LibraryDb::open(root).unwrap(),
            built_in_instruments: crate::test_support::empty_built_in_catalog(),
            session,
            work,
            extent: AuditionExtent::Range(range),
        }
    }

    #[test]
    fn the_cache_file_changes_only_with_the_work_state_baked_into_the_audio() {
        // Arrange
        let root = TempRoot::new();
        let session = session_with_audio(&root.0);
        let work = WorkState::for_song(&session);
        let range = TickRange {
            start_tick: 0,
            end_tick: 1_920,
        };
        let mut played = work.clone();
        played.loop_range.enabled = true;
        played.metronome_enabled = true;
        played.markers.push(Marker {
            id: "marker:1".into(),
            name: "Verse".into(),
            tick: 0,
        });
        played.track_mut(&"track:audio".try_into().unwrap()).color = Some("#336699".into());
        let mut muted = work.clone();
        muted.track_mut(&"track:audio".try_into().unwrap()).muted = true;
        let path = |work: &WorkState| {
            audition_output_path(&root.0, "project-1", 2, AuditionExtent::Range(range), work)
                .unwrap()
        };

        // Act
        let (base, played, muted) = (path(&work), path(&played), path(&muted));

        // Assert
        assert_eq!(base, played);
        assert_ne!(base, muted);
    }

    /// Names of the files in `directory`, sorted.
    fn file_names(directory: &Path) -> Vec<String> {
        let mut names = fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        names.sort();
        names
    }

    /// Asserts that `output` is the only file next to it.
    fn assert_only_cache_file(output: &Path) {
        assert_eq!(
            file_names(output.parent().unwrap()),
            vec![output.file_name().unwrap().to_string_lossy()]
        );
    }

    #[test]
    fn clearing_the_audition_cache_retires_the_old_cache_and_previous_leftovers() {
        // Arrange
        let root = TempRoot::new();
        let cache_root = root.0.join("cache");
        let cache_directory = cache_root.join(AUDITION_CACHE_DIRECTORY);
        fs::create_dir_all(cache_directory.join("project-1")).unwrap();
        fs::write(cache_directory.join("project-1").join("old.wav"), b"old").unwrap();
        let leftover = cache_root.join(format!("{RETIRED_CACHE_PREFIX}leftover"));
        fs::create_dir_all(&leftover).unwrap();
        fs::write(leftover.join("old.wav"), b"old").unwrap();

        // Act
        let cleanup = clear_audition_cache(&root.0);
        fs::create_dir_all(&cache_directory).unwrap();
        fs::write(cache_directory.join("new.wav"), b"new").unwrap();
        cleanup.join();

        // Assert
        assert!(!leftover.exists());
        assert_eq!(fs::read(cache_directory.join("new.wav")).unwrap(), b"new");
        assert_eq!(
            file_names(&cache_root),
            vec![AUDITION_CACHE_DIRECTORY.to_owned()]
        );
    }

    #[test]
    fn a_rendered_audition_publishes_the_cache_file_under_its_final_name() {
        // Arrange
        let root = TempRoot::new();
        let session = session_with_audio(&root.0);
        let work = WorkState::for_song(&session);
        let range = TickRange {
            start_tick: 0,
            end_tick: 1_920,
        };
        let output =
            audition_output_path(&root.0, "project-1", 2, AuditionExtent::Range(range), &work)
                .unwrap();
        let mut destination = None;

        // Act
        let rendered = render_audition_with(
            render_context(&root.0, &session, &work, range),
            &output,
            None,
            |request| {
                destination = Some(request.destination().to_path_buf());
                fs::write(
                    request.destination(),
                    crate::render::tests::wav(request.sample_rate, 512),
                )
                .unwrap();
                Ok(Vec::new())
            },
        );

        // Assert
        assert_eq!(rendered, Ok(()));
        let destination = destination.expect("the audition renderer was called");
        assert_eq!(destination.parent(), output.parent());
        assert_ne!(destination, output);
        assert!(output.is_file());
        assert_only_cache_file(&output);
        assert!(!root.0.join("renders").exists());
        assert!(
            crate::render::list_renders(&LibraryDb::open(&root.0).unwrap())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_failed_audition_render_leaves_no_cache_file() {
        // Arrange
        let root = TempRoot::new();
        let session = session_with_audio(&root.0);
        let work = WorkState::for_song(&session);
        let range = TickRange {
            start_tick: 0,
            end_tick: 1_920,
        };
        let output =
            audition_output_path(&root.0, "project-1", 2, AuditionExtent::Range(range), &work)
                .unwrap();

        // Act
        let rendered = render_audition_with(
            render_context(&root.0, &session, &work, range),
            &output,
            None,
            |request| {
                fs::write(
                    request.destination(),
                    crate::render::tests::wav(request.sample_rate, 512),
                )
                .unwrap();
                Err("the render failed".into())
            },
        );

        // Assert
        assert_eq!(rendered, Err("the render failed".into()));
        assert!(!output.exists());
        assert!(file_names(output.parent().unwrap()).is_empty());
    }

    #[test]
    fn the_entire_arrangement_and_its_equal_range_have_different_file_names() {
        // Arrange
        let root = TempRoot::new();
        let session = session_with_audio(&root.0);
        let work = WorkState::for_song(&session);
        let (start_tick, end_tick) =
            resolve_range(&session, &work, &RenderRange::EntireArrangement).unwrap();
        let range = TickRange {
            start_tick,
            end_tick,
        };

        // Act
        let ranged =
            audition_output_path(&root.0, "project-1", 2, AuditionExtent::Range(range), &work)
                .unwrap();
        let entire = audition_output_path(
            &root.0,
            "project-1",
            2,
            AuditionExtent::EntireArrangement,
            &work,
        )
        .unwrap();

        // Assert
        assert_ne!(ranged, entire);
        assert!(
            ranged
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(&format!("2-{start_tick}-{end_tick}-"))
        );
        assert!(
            entire
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("2-entire-")
        );
    }

    #[test]
    fn publishing_an_audition_keeps_the_cache_file_already_published() {
        // Arrange
        let root = TempRoot::new();
        let session = session_with_audio(&root.0);
        let work = WorkState::for_song(&session);
        let range = TickRange {
            start_tick: 0,
            end_tick: 1_920,
        };
        let output =
            audition_output_path(&root.0, "project-1", 2, AuditionExtent::Range(range), &work)
                .unwrap();
        let published = b"audio of the audition that published first";
        fs::create_dir_all(output.parent().unwrap()).unwrap();
        fs::write(&output, published).unwrap();

        // Act
        let rendered = render_audition_with(
            render_context(&root.0, &session, &work, range),
            &output,
            None,
            |request| {
                fs::write(
                    request.destination(),
                    crate::render::tests::wav(request.sample_rate, 512),
                )
                .unwrap();
                Ok(Vec::new())
            },
        );

        // Assert
        assert_eq!(rendered, Ok(()));
        assert_eq!(fs::read(&output).unwrap(), published);
        assert_only_cache_file(&output);
    }
}
