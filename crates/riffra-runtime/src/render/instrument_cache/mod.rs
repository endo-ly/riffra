//! Pre-FX audio of instruments that synthesize in wall-clock time, kept per Project.
//!
//! The Jobs of one Host share a cache. It synthesizes missing audio in parallel, never synthesizes
//! the same audio twice at once, and keeps the entries a render plays from being removed.

mod key;
mod store;

pub(super) use key::{CachedTrackSpec, cache_targets};

use super::CancelCheck;
use riffra_api::output::{CachedInstrumentOrigin, CachedInstrumentUse};
use riffra_core::{FrameRange, RenderMode};
use riffra_engine::execution::CachedInstrumentAudio;
use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use store::{EntryId, StagedAudio};
use thiserror::Error;

const CACHE_LIMIT_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// Syntheses the whole Host runs at once. Each one owns a render process.
const MAX_CONCURRENT_SYNTHESES: usize = 4;
/// How often waiting work re-checks cancellation, which arrives without a notification.
const CANCEL_POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Writes the audio of one Track instrument to a path.
pub(super) type Synthesize<'a> =
    dyn Fn(&CachedTrackSpec, &Path, &CancelCheck) -> Result<(), String> + Sync + 'a;

#[derive(Debug, Error)]
enum SynthesisError {
    #[error("render was cancelled")]
    Cancelled,
    #[error("{0}")]
    Failed(String),
}

impl From<String> for SynthesisError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

/// Cached audio one render plays. The audio stays on disk until this is dropped.
pub(super) struct CachedInstrument {
    pub(super) usage: CachedInstrumentUse,
    pub(super) audio: CachedInstrumentAudio,
    pub(super) lease: EntryLease,
}

/// Instrument audio cache shared by the render Jobs of one Host.
#[derive(Clone, Default)]
pub(crate) struct InstrumentCache {
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    leases: HashMap<EntryId, usize>,
    removing: HashSet<EntryId>,
    syntheses: Vec<Synthesis>,
    next_synthesis: u64,
    running: usize,
}

struct Synthesis {
    id: u64,
    directory: PathBuf,
    key: String,
    range: FrameRange,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn update(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.lock());
        self.changed.notify_all();
    }

    /// Waits until `blocked` is false, giving up when `cancelled` reports true.
    fn wait_while<'a>(
        &'a self,
        mut state: MutexGuard<'a, State>,
        cancelled: &CancelCheck,
        blocked: impl Fn(&State) -> bool,
    ) -> Result<MutexGuard<'a, State>, SynthesisError> {
        while blocked(&state) {
            if cancelled() {
                return Err(SynthesisError::Cancelled);
            }
            state = self
                .changed
                .wait_timeout(state, CANCEL_POLL_INTERVAL)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        Ok(state)
    }
}

/// Keeps one entry from being removed.
pub(super) struct EntryLease {
    shared: Arc<Shared>,
    id: EntryId,
}

impl Drop for EntryLease {
    fn drop(&mut self) {
        self.shared.update(|state| {
            if let Some(count) = state.leases.get_mut(&self.id) {
                *count -= 1;
                if *count == 0 {
                    state.leases.remove(&self.id);
                }
            }
        });
    }
}

/// Registration of a running synthesis that others can wait for.
struct SynthesisClaim<'a> {
    shared: &'a Shared,
    id: u64,
}

impl Drop for SynthesisClaim<'_> {
    fn drop(&mut self) {
        self.shared
            .update(|state| state.syntheses.retain(|running| running.id != self.id));
    }
}

/// One of the Host's synthesis slots.
struct SynthesisSlot<'a> {
    shared: &'a Shared,
}

impl Drop for SynthesisSlot<'_> {
    fn drop(&mut self) {
        self.shared.update(|state| state.running -= 1);
    }
}

/// Marks an entry whose files are being removed.
struct Removal<'a> {
    shared: &'a Shared,
    id: &'a EntryId,
}

impl Drop for Removal<'_> {
    fn drop(&mut self) {
        self.shared.update(|state| {
            state.removing.remove(self.id);
        });
    }
}

struct FoundEntry {
    lease: EntryLease,
    range: FrameRange,
    synthesized_at_ms: u64,
    origin: CachedInstrumentOrigin,
}

impl InstrumentCache {
    /// Provides the audio of every target in order, synthesizing what the cache lacks.
    ///
    /// # Errors
    /// Returns an error when a synthesis fails or is cancelled, or when `requested_mode` is
    /// offline and audio is missing.
    pub(super) fn provide(
        &self,
        project_dir: &Path,
        targets: &[CachedTrackSpec],
        requested_mode: Option<RenderMode>,
        cancelled: &(dyn Fn() -> bool + Sync),
        progress: &mut dyn FnMut(f32, String),
        synthesize: &Synthesize,
    ) -> Result<Vec<CachedInstrument>, String> {
        let directory = project_dir.join("cache").join("track-instruments");
        let mut found = targets
            .iter()
            .map(|target| self.find(&directory, target))
            .collect::<Result<Vec<_>, _>>()?;
        let missing = targets
            .iter()
            .zip(&mut found)
            .filter(|(_, entry)| entry.is_none())
            .collect::<Vec<_>>();
        if !missing.is_empty() {
            if requested_mode == Some(RenderMode::Offline) {
                return Err(format!(
                    "offline rendering requires an initial real-time cache bake for {}, which the plugin catalog marks as synthesizing in wall-clock time; request realtime or auto render mode to create the Track Instrument cache",
                    missing
                        .iter()
                        .map(|(target, _)| target.plugin_name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            self.synthesize_missing(&directory, missing, cancelled, progress, synthesize)
                .map_err(|error| error.to_string())?;
        }
        let synthesized = found
            .iter()
            .flatten()
            .filter(|entry| entry.origin == CachedInstrumentOrigin::Synthesized)
            .map(|entry| entry.lease.id.clone())
            .collect::<HashSet<_>>();
        Ok(targets
            .iter()
            .zip(found.into_iter().flatten())
            .map(|(target, entry)| {
                let range = &target.range;
                CachedInstrument {
                    usage: CachedInstrumentUse {
                        track_id: target.track_id.clone(),
                        origin: if synthesized.contains(&entry.lease.id) {
                            CachedInstrumentOrigin::Synthesized
                        } else {
                            CachedInstrumentOrigin::Reused
                        },
                        synthesized_at_ms: entry.synthesized_at_ms,
                    },
                    audio: CachedInstrumentAudio {
                        path: entry.lease.id.wav_path(),
                        sample_rate: range.sample_rate,
                        start_tick: range.play_start_tick,
                        source_start_frame: range.required.start - entry.range.start,
                        source_end_frame: range.required.end - entry.range.start,
                    },
                    lease: entry.lease,
                }
            })
            .collect())
    }

    /// Fills every missing entry in parallel. The first failure stops the others.
    fn synthesize_missing(
        &self,
        directory: &Path,
        missing: Vec<(&CachedTrackSpec, &mut Option<FoundEntry>)>,
        cancelled: &(dyn Fn() -> bool + Sync),
        progress: &mut dyn FnMut(f32, String),
        synthesize: &Synthesize,
    ) -> Result<(), SynthesisError> {
        let total = missing.len();
        let aborted = AtomicBool::new(false);
        let stopped = || aborted.load(Ordering::Acquire) || cancelled();
        let mut failure = None;
        thread::scope(|scope| {
            let mut running = missing
                .into_iter()
                .map(|(target, slot)| {
                    let stopped = &stopped;
                    let handle =
                        scope.spawn(move || self.obtain(directory, target, stopped, synthesize));
                    (target, slot, handle)
                })
                .collect::<Vec<_>>();
            let mut reported = None;
            while !running.is_empty() {
                if reported != Some(running.len()) {
                    reported = Some(running.len());
                    let names = running
                        .iter()
                        .map(|(target, _, _)| target.track_name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    progress(
                        0.0,
                        format!(
                            "synthesizing Track Instruments {}/{total} ({names})",
                            total - running.len()
                        ),
                    );
                }
                let (finished, pending) = running
                    .into_iter()
                    .partition::<Vec<_>, _>(|(_, _, handle)| handle.is_finished());
                running = pending;
                if finished.is_empty() {
                    thread::sleep(CANCEL_POLL_INTERVAL);
                }
                for (target, slot, handle) in finished {
                    let outcome = handle.join().unwrap_or_else(|_| {
                        Err(SynthesisError::Failed(format!(
                            "synthesis of Track {} panicked",
                            target.track_name
                        )))
                    });
                    match outcome {
                        Ok(entry) => *slot = Some(entry),
                        Err(error) => {
                            aborted.store(true, Ordering::Release);
                            // Aborted siblings report a cancellation after the real cause.
                            if !matches!(failure, Some(SynthesisError::Failed(_))) {
                                failure = Some(error);
                            }
                        }
                    }
                }
            }
        });
        failure.map_or(Ok(()), Err)
    }

    /// Returns a covering entry, waiting for one that is being synthesized or synthesizing it.
    fn obtain(
        &self,
        directory: &Path,
        target: &CachedTrackSpec,
        cancelled: &CancelCheck,
        synthesize: &Synthesize,
    ) -> Result<FoundEntry, SynthesisError> {
        let _claim = loop {
            let claim = self.claim(directory, target, cancelled)?;
            // A synthesis that ended since the last look has published its audio.
            if let Some(entry) = self.find(directory, target)? {
                return Ok(entry);
            }
            if let Some(claim) = claim {
                break claim;
            }
        };
        let slot = self.wait_for_slot(cancelled)?;
        let staged = StagedAudio::create(directory)?;
        let outcome = synthesize(target, staged.path(), cancelled);
        drop(slot);
        if cancelled() {
            return Err(SynthesisError::Cancelled);
        }
        outcome?;
        let sample_rate = target.range.sample_rate;
        let range = staged.range_from(target.range.synthesized.start, sample_rate)?;
        if !covers(range, target.range.required) {
            return Err(SynthesisError::Failed(format!(
                "synthesized audio of Track {} is shorter than the render needs",
                target.track_name
            )));
        }
        let lease = self.lease_unpublished(EntryId::new(directory, &target.cache_key, range));
        let synthesized_at_ms = riffra_core::now_ms();
        staged.publish(&lease.id, synthesized_at_ms)?;
        if let Err(error) = self
            .remove_superseded(directory, &target.cache_key, range)
            .and_then(|()| self.collect_garbage(directory, CACHE_LIMIT_BYTES))
        {
            tracing::warn!(%error, "track instrument cache cleanup failed");
        }
        Ok(FoundEntry {
            lease,
            range,
            synthesized_at_ms,
            origin: CachedInstrumentOrigin::Synthesized,
        })
    }

    /// Finds and leases the widest entry that covers the target, dropping damaged ones.
    fn find(
        &self,
        directory: &Path,
        target: &CachedTrackSpec,
    ) -> Result<Option<FoundEntry>, String> {
        let mut candidates = store::entries_for_key(directory, &target.cache_key)?;
        candidates.retain(|(_, range)| covers(*range, target.range.required));
        candidates.sort_by_key(|(_, range)| Reverse(range.end - range.start));
        for (id, range) in candidates {
            let Some(lease) = self.lease(&id) else {
                continue;
            };
            match store::open_entry(&id, range, target.range.sample_rate) {
                Ok(synthesized_at_ms) => {
                    return Ok(Some(FoundEntry {
                        lease,
                        range,
                        synthesized_at_ms,
                        origin: CachedInstrumentOrigin::Reused,
                    }));
                }
                Err(error) => {
                    tracing::warn!(%error, path = %id.wav_path().display(), "damaged track instrument cache entry is dropped");
                    drop(lease);
                    self.remove(&id);
                }
            }
        }
        Ok(None)
    }

    /// Registers a synthesis of the target, or waits for a running one that covers it and returns
    /// `None`.
    fn claim(
        &self,
        directory: &Path,
        target: &CachedTrackSpec,
        cancelled: &CancelCheck,
    ) -> Result<Option<SynthesisClaim<'_>>, SynthesisError> {
        let mut state = self.shared.lock();
        let covering = state
            .syntheses
            .iter()
            .find(|running| {
                running.directory == directory
                    && running.key == target.cache_key
                    && covers(running.range, target.range.required)
            })
            .map(|running| running.id);
        if let Some(id) = covering {
            drop(self.shared.wait_while(state, cancelled, |state| {
                state.syntheses.iter().any(|running| running.id == id)
            })?);
            return Ok(None);
        }
        let id = state.next_synthesis;
        state.next_synthesis += 1;
        state.syntheses.push(Synthesis {
            id,
            directory: directory.to_owned(),
            key: target.cache_key.clone(),
            range: target.range.synthesized,
        });
        Ok(Some(SynthesisClaim {
            shared: &self.shared,
            id,
        }))
    }

    fn wait_for_slot(&self, cancelled: &CancelCheck) -> Result<SynthesisSlot<'_>, SynthesisError> {
        let mut state = self
            .shared
            .wait_while(self.shared.lock(), cancelled, |state| {
                state.running >= MAX_CONCURRENT_SYNTHESES
            })?;
        state.running += 1;
        Ok(SynthesisSlot {
            shared: &self.shared,
        })
    }

    /// Leases an existing entry unless it is being removed.
    fn lease(&self, id: &EntryId) -> Option<EntryLease> {
        let mut state = self.shared.lock();
        if state.removing.contains(id) {
            return None;
        }
        Some(self.count_lease(&mut state, id.clone()))
    }

    /// Leases the place of an entry about to be published, after any removal there has ended.
    fn lease_unpublished(&self, id: EntryId) -> EntryLease {
        let mut state = self
            .shared
            .changed
            .wait_while(self.shared.lock(), |state| state.removing.contains(&id))
            .unwrap_or_else(PoisonError::into_inner);
        self.count_lease(&mut state, id)
    }

    fn count_lease(&self, state: &mut State, id: EntryId) -> EntryLease {
        *state.leases.entry(id.clone()).or_default() += 1;
        EntryLease {
            shared: Arc::clone(&self.shared),
            id,
        }
    }

    /// Removes an entry unless it is leased. Returns whether it was removed.
    fn remove(&self, id: &EntryId) -> bool {
        {
            let mut state = self.shared.lock();
            if state.leases.contains_key(id) || !state.removing.insert(id.clone()) {
                return false;
            }
        }
        let _removal = Removal {
            shared: &self.shared,
            id,
        };
        store::remove_files(id);
        true
    }

    fn remove_superseded(
        &self,
        directory: &Path,
        key: &str,
        published: FrameRange,
    ) -> Result<(), String> {
        for (id, range) in store::entries_for_key(directory, key)? {
            if range != published && covers(published, range) {
                self.remove(&id);
            }
        }
        Ok(())
    }

    /// Removes the least recently used entries until the folder fits `max_bytes`.
    fn collect_garbage(&self, directory: &Path, max_bytes: u64) -> Result<(), String> {
        let mut entries = store::usages(directory)?;
        let mut total = entries.iter().map(|entry| entry.size).sum::<u64>();
        entries.sort_by_key(|entry| entry.last_used_at_ms);
        for entry in entries {
            if total <= max_bytes {
                break;
            }
            if self.remove(&entry.id) {
                total -= entry.size;
            }
        }
        Ok(())
    }
}

fn covers(outer: FrameRange, inner: FrameRange) -> bool {
    outer.start <= inner.start && outer.end >= inner.end
}

#[cfg(test)]
mod tests {
    use super::key::SynthesisRange;
    use super::*;
    use std::{fs, sync::atomic::AtomicUsize};

    const SAMPLE_RATE: u32 = 48_000;

    struct TestProject(PathBuf);

    impl TestProject {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "riffra-instrument-cache-{}",
                riffra_core::new_instance_id()
            ));
            fs::create_dir_all(&root).unwrap();
            Self(root)
        }

        fn directory(&self) -> PathBuf {
            self.0.join("cache").join("track-instruments")
        }

        /// Ranges of the published entries, sorted.
        fn entries(&self, key: &str) -> Vec<FrameRange> {
            let mut ranges = store::entries_for_key(&self.directory(), key)
                .unwrap()
                .into_iter()
                .map(|(_, range)| range)
                .collect::<Vec<_>>();
            ranges.sort_by_key(|range| (range.start, range.end));
            ranges
        }
    }

    impl Drop for TestProject {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn key(name: char) -> String {
        name.to_string().repeat(64)
    }

    /// A target that plays `start..end` and synthesizes ten frames more at each end.
    fn target(name: char, start: u64, end: u64) -> CachedTrackSpec {
        CachedTrackSpec {
            track_id: format!("track:{name}").try_into().unwrap(),
            track_name: format!("Voice {name}"),
            cache_key: key(name),
            range: SynthesisRange {
                play_start_tick: 0,
                required: FrameRange { start, end },
                synthesis_start_tick: 0,
                end_tick: 0,
                synthesis_tail_seconds: 0.0,
                synthesized: FrameRange {
                    start: start - 10,
                    end: end + 10,
                },
                sample_rate: SAMPLE_RATE,
            },
            warm_up_seconds: 1.0,
            plugin_name: "Voice".into(),
        }
    }

    fn write_audio(target: &CachedTrackSpec, path: &Path) -> Result<(), String> {
        let frames = target.range.synthesized.end - target.range.synthesized.start;
        fs::write(path, crate::render::tests::wav(SAMPLE_RATE, frames as u32))
            .map_err(|error| error.to_string())
    }

    fn provide(
        cache: &InstrumentCache,
        project: &TestProject,
        targets: &[CachedTrackSpec],
        synthesize: &Synthesize,
    ) -> Result<Vec<CachedInstrument>, String> {
        cache.provide(
            &project.0,
            targets,
            None,
            &|| false,
            &mut |_, _| {},
            synthesize,
        )
    }

    fn wait_until(condition: impl Fn() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !condition() {
            assert!(std::time::Instant::now() < deadline, "condition timed out");
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn plays_only_entries_that_cover_the_range_and_replaces_the_ones_it_outgrows() {
        // Arrange
        let project = TestProject::new();
        let cache = InstrumentCache::default();
        let syntheses = AtomicUsize::new(0);
        let play = |start, end| {
            let mut cached = provide(
                &cache,
                &project,
                &[target('a', start, end)],
                &|target, path, _| {
                    syntheses.fetch_add(1, Ordering::Relaxed);
                    write_audio(target, path)
                },
            )
            .unwrap();
            let cached = cached.remove(0);
            (
                cached.usage.origin,
                cached.audio.source_start_frame,
                cached.audio.source_end_frame,
            )
        };

        // Act
        let first = play(100, 200);
        let within = play(120, 210);
        let overlapping = play(150, 300);
        let outgrown = play(50, 400);

        // Assert
        assert_eq!(first, (CachedInstrumentOrigin::Synthesized, 10, 110));
        assert_eq!(within, (CachedInstrumentOrigin::Reused, 30, 120));
        assert_eq!(overlapping.0, CachedInstrumentOrigin::Synthesized);
        assert_eq!(outgrown.0, CachedInstrumentOrigin::Synthesized);
        assert_eq!(syntheses.into_inner(), 3);
        assert_eq!(
            project.entries(&key('a')),
            [FrameRange {
                start: 40,
                end: 410
            }]
        );

        // A damaged entry is synthesized again.
        fs::write(
            EntryId::new(
                &project.directory(),
                &key('a'),
                FrameRange {
                    start: 40,
                    end: 410,
                },
            )
            .wav_path(),
            b"not a wav",
        )
        .unwrap();
        let repaired = provide(
            &cache,
            &project,
            &[target('a', 50, 400)],
            &|target, path, _| write_audio(target, path),
        )
        .unwrap();
        assert_eq!(
            repaired[0].usage.origin,
            CachedInstrumentOrigin::Synthesized
        );
    }

    #[test]
    fn a_waiting_job_reuses_the_running_synthesis_or_replaces_a_failed_one() {
        for first_succeeds in [true, false] {
            // Arrange
            let project = TestProject::new();
            let cache = InstrumentCache::default();
            let started = AtomicBool::new(false);
            let release = AtomicBool::new(false);
            let second_syntheses = AtomicUsize::new(0);

            thread::scope(|scope| {
                let first = scope.spawn(|| {
                    provide(
                        &cache,
                        &project,
                        &[target('a', 100, 200)],
                        &|target, path, _| {
                            started.store(true, Ordering::Release);
                            wait_until(|| release.load(Ordering::Acquire));
                            write_audio(target, path)?;
                            if first_succeeds {
                                Ok(())
                            } else {
                                Err("no voice".into())
                            }
                        },
                    )
                });
                wait_until(|| started.load(Ordering::Acquire));

                // Act
                let cancelled = cache.provide(
                    &project.0,
                    &[target('a', 100, 200)],
                    None,
                    &|| true,
                    &mut |_, _| {},
                    &|_, _, _| unreachable!("a cancelled Job does not synthesize"),
                );
                let second = scope.spawn(|| {
                    provide(
                        &cache,
                        &project,
                        &[target('a', 110, 200)],
                        &|target, path, _| {
                            second_syntheses.fetch_add(1, Ordering::Relaxed);
                            write_audio(target, path)
                        },
                    )
                });
                thread::sleep(CANCEL_POLL_INTERVAL * 2);
                assert_eq!(second_syntheses.load(Ordering::Relaxed), 0);
                release.store(true, Ordering::Release);
                let first = first.join().unwrap();
                let second = second.join().unwrap().unwrap();

                // Assert
                assert_eq!(cancelled.err().unwrap(), "render was cancelled");
                assert_eq!(first.is_ok(), first_succeeds);
                assert_eq!(
                    second[0].usage.origin,
                    if first_succeeds {
                        CachedInstrumentOrigin::Reused
                    } else {
                        CachedInstrumentOrigin::Synthesized
                    }
                );
            });
            assert_eq!(second_syntheses.into_inner(), usize::from(!first_succeeds));
        }
    }

    #[test]
    fn targets_synthesize_in_parallel_within_the_host_limit() {
        // Arrange
        let project = TestProject::new();
        let cache = InstrumentCache::default();
        let targets = ['a', 'b', 'c', 'd', 'e', 'f'].map(|name| target(name, 100, 200));
        let running = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);

        // Act
        let cached = provide(&cache, &project, &targets, &|target, path, _| {
            peak.fetch_max(running.fetch_add(1, Ordering::AcqRel) + 1, Ordering::AcqRel);
            wait_until(|| peak.load(Ordering::Acquire) >= MAX_CONCURRENT_SYNTHESES);
            running.fetch_sub(1, Ordering::AcqRel);
            write_audio(target, path)
        })
        .unwrap();

        // Assert
        assert_eq!(peak.into_inner(), MAX_CONCURRENT_SYNTHESES);
        assert!(
            cached
                .iter()
                .zip(&targets)
                .all(|(cached, target)| cached.usage.track_id == target.track_id)
        );
    }

    #[test]
    fn a_failed_synthesis_stops_its_siblings_and_leaves_nothing_registered() {
        let panicking: &Synthesize = &|_, _, _| panic!("synthesis panics");
        let failing: &Synthesize = &|_, _, _| Err("no voice".into());
        for (fail, expected) in [
            (failing, "no voice"),
            (panicking, "synthesis of Track Voice a panicked"),
        ] {
            // Arrange
            let project = TestProject::new();
            let cache = InstrumentCache::default();
            let sibling_started = AtomicBool::new(false);

            // Act
            let error = provide(
                &cache,
                &project,
                &[target('a', 100, 200), target('b', 100, 200)],
                &|target, path, cancelled| {
                    if target.cache_key == key('a') {
                        wait_until(|| sibling_started.load(Ordering::Acquire));
                        return fail(target, path, cancelled);
                    }
                    sibling_started.store(true, Ordering::Release);
                    wait_until(cancelled);
                    Err("render worker was cancelled".into())
                },
            )
            .err()
            .unwrap();

            // Assert
            assert_eq!(error, expected);
            assert_eq!(fs::read_dir(project.directory()).unwrap().count(), 0);
            let state = cache.shared.lock();
            assert!(state.syntheses.is_empty() && state.leases.is_empty());
            assert_eq!(state.running, 0);
        }
    }

    #[test]
    fn collects_least_recently_used_entries_except_the_ones_in_use() {
        // Arrange: an entry named by its key alone counts toward the limit as the oldest one.
        let project = TestProject::new();
        let cache = InstrumentCache::default();
        let play = |name| {
            provide(
                &cache,
                &project,
                &[target(name, 100, 200)],
                &|target, path, _| write_audio(target, path),
            )
            .unwrap()
        };
        let in_use = play('a');
        drop(play('b'));
        let unranged = project.directory().join(format!("{}.wav", key('c')));
        fs::write(&unranged, [0; 64]).unwrap();

        // Act
        cache.collect_garbage(&project.directory(), 0).unwrap();

        // Assert
        assert!(in_use[0].audio.path.is_file());
        assert!(project.entries(&key('b')).is_empty());
        assert!(!unranged.exists());
        drop(in_use);
        cache.collect_garbage(&project.directory(), 0).unwrap();
        assert_eq!(fs::read_dir(project.directory()).unwrap().count(), 0);
    }
}
