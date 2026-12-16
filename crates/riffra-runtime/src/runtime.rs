//! Shared projection reconciliation and transport ordering.

mod projection_coordinator;
mod projection_machine;
mod transport;
mod transport_executor;

pub(crate) use self::projection_coordinator::{ProjectionStatusHook, ProjectionWait};

use crate::execution::TimelineSnapshot;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use thiserror::Error;

/// Poll interval while another lifecycle operation owns the native loader.
pub(crate) const PROJECTION_IDLE_POLL_INTERVAL: Duration = Duration::from_secs(1);

/// Returns whether a native failure kind left the runtime unchanged, so the same
/// request may succeed when retried.
pub(crate) fn is_retryable_native_kind(kind: &str) -> bool {
    matches!(kind, "timelineBusy" | "realtimeQueueFull")
}

/// Errors raised by the live projection and transport boundary.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum RuntimeError {
    #[error("runtime is unavailable: {0}")]
    RuntimeUnavailable(String),
    #[error("runtime operation timed out: {message}")]
    Timeout { message: String },
    #[error("runtime transport was lost: {message}")]
    TransportLost { message: String },
    #[error("runtime generation changed (expected {expected}, actual {actual})")]
    GenerationChanged { expected: u64, actual: u64 },
    #[error("runtime projection was superseded: {message}")]
    Superseded { message: String },
    #[error("runtime operation was cancelled: {message}")]
    Cancelled { message: String },
    #[error("native runtime rejected the operation: {0}")]
    NativeRejected(String),
    #[error("native runtime rejected operation `{operation}`: {message}")]
    Native {
        kind: String,
        message: String,
        operation: String,
        details: Option<Box<Value>>,
    },
    #[error("runtime is shutting down")]
    ShuttingDown,
    #[error("runtime state is unavailable: {0}")]
    Internal(String),
}

impl From<RuntimeError> for String {
    fn from(error: RuntimeError) -> Self {
        error.to_string()
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

use self::projection_coordinator::ProjectionCoordinator;
use self::projection_machine::CanonicalSubmit;
use self::transport::PlayDecision;
use self::transport_executor::TransportExecutor;
use crate::execution::ProjectedTimeline;
use riffra_api::output::{RuntimeProjectionState, RuntimeProjectionStatus};
use riffra_core::ProjectionKey;
use serde_json::Value;
use std::sync::{Arc, Mutex};

/// Port used by the projection coordinator. It contains no Transport
/// operations, so a projection cannot accidentally acquire Transport state.
pub(crate) trait ProjectionDriver: Send + Sync + 'static {
    fn prepare_timeline_snapshot(
        &self,
        snapshot: &TimelineSnapshot,
        progress: &dyn Fn(riffra_api::output::RuntimeLoadStep),
    ) -> Result<(), RuntimeError>;
    fn commit_timeline_snapshot(&self, timeout: Duration) -> Result<(), RuntimeError>;
    fn discard_timeline_snapshot(&self, timeout: Duration) -> Result<(), RuntimeError>;
    fn wait_for_timeline_idle(&self, _timeout: Duration) -> Result<(), RuntimeError> {
        Ok(())
    }
    fn runtime_generation(&self) -> u64;
    fn force_shutdown(&self) {}
}

/// Port used by the Transport executor. It contains no projection operations.
pub(crate) trait TransportDriver: Send + Sync + 'static {
    fn set_transport_starting(&self) -> Result<(), RuntimeError>;
    fn play_timeline(&self) -> Result<(), RuntimeError>;
    fn pause_timeline(&self) -> Result<(), RuntimeError>;
    fn stop_timeline(&self) -> Result<(), RuntimeError>;
}

/// Combined runtime bound for a driver used by both projection and transport.
/// The implementation remains split at the coordinator/executor boundary.
pub(crate) trait RuntimeDriver: ProjectionDriver + TransportDriver {}

impl<T> RuntimeDriver for T where T: ProjectionDriver + TransportDriver {}

pub(crate) struct RuntimeReconciler<D: RuntimeDriver> {
    projection: ProjectionCoordinator<D>,
    transport: Arc<TransportExecutor<D>>,
    transport_failure: Arc<Mutex<Option<String>>>,
}

#[derive(Clone, Debug)]
pub(crate) enum CanonicalProjectionOutcome {
    Adopted,
    Queued,
    Failed {
        status: Box<RuntimeProjectionStatus>,
    },
}

/// Outcome of a Play request for a projection that was not ready yet.
///
/// `Stalled` means nothing in flight can ever produce the requested
/// projection; the caller must resubmit the canonical projection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PlayStart {
    /// The native transport started playback.
    Started,
    /// A matching projection is already being prepared or adopted.
    Waiting,
    /// No in-flight work can produce the requested projection.
    Stalled,
}

impl<D: RuntimeDriver> RuntimeReconciler<D> {
    pub fn with_status_listener(
        driver: Arc<D>,
        status_listener: ProjectionStatusHook,
    ) -> Result<Self, RuntimeError> {
        let transport = Arc::new(TransportExecutor::new(Arc::clone(&driver)));
        let transport_failure = Arc::new(Mutex::new(None));
        let status_transport = Arc::clone(&transport);
        let status_transport_failure = Arc::clone(&transport_failure);
        let projection_status_listener = Arc::new(move |status: RuntimeProjectionStatus| {
            let active_key = status
                .active_projection_sequence
                .zip(status.active_session_revision)
                .map(|(sequence, session_revision)| ProjectionKey {
                    sequence,
                    session_revision,
                });
            let target_key = status
                .target_projection_sequence
                .zip(status.target_session_revision)
                .map(|(sequence, session_revision)| ProjectionKey {
                    sequence,
                    session_revision,
                });
            match status.state {
                RuntimeProjectionState::Active => {
                    if let Some(key) = active_key
                        && let Err(error) = status_transport.play_after_projection(key)
                    {
                        if let Ok(mut failure) = status_transport_failure.lock() {
                            *failure = Some(error.to_string());
                        }
                        tracing::warn!(error = ?error, "transport could not start after graph activation");
                    }
                }
                RuntimeProjectionState::Failed => {
                    if let Some(key) = target_key
                        && let Err(error) = status_transport.fail_play_for_projection(key)
                    {
                        if let Ok(mut failure) = status_transport_failure.lock() {
                            *failure = Some(error.to_string());
                        }
                        tracing::warn!(error = ?error, "transport state could not be cleared after graph projection failure");
                    }
                }
                _ => {}
            }
            status_listener(status);
        });
        let projection =
            ProjectionCoordinator::new_with_status_hook(driver, projection_status_listener)?;
        Ok(Self {
            projection,
            transport,
            transport_failure,
        })
    }

    pub(crate) fn project_canonical(
        &self,
        projection: Arc<ProjectedTimeline>,
        key: ProjectionKey,
    ) -> CanonicalProjectionOutcome {
        match self.projection.submit_canonical(projection, key) {
            Ok(CanonicalSubmit::Adopted) => CanonicalProjectionOutcome::Adopted,
            Ok(CanonicalSubmit::Deferred(_)) => CanonicalProjectionOutcome::Adopted,
            Ok(CanonicalSubmit::Queued(_)) => CanonicalProjectionOutcome::Queued,
            Err(_) => CanonicalProjectionOutcome::Failed {
                status: Box::new(self.status()),
            },
        }
    }

    pub(crate) fn commit_candidate_as_canonical(
        &self,
        key: ProjectionKey,
    ) -> Result<(), RuntimeError> {
        self.projection.commit_candidate_as_canonical(key)
    }

    pub(crate) fn restore_canonical(&self, key: ProjectionKey) {
        self.projection.restore_canonical(key);
    }

    pub fn status(&self) -> RuntimeProjectionStatus {
        if let Ok(mut failure) = self.transport_failure.lock()
            && let Some(message) = failure.take()
        {
            self.projection.mark_failed(message);
        }
        self.projection.status()
    }

    /// Records a projection that failed before the native runtime was asked to
    /// prepare it, so the status reports the same failure as the command.
    pub(crate) fn fail_projection(&self, message: String) {
        self.projection.mark_failed(message);
    }

    /// Invalidates the active graph after the native audio device environment
    /// changes, so the canonical Session is prepared with the new sample rate
    /// and block size.
    pub fn advance_audio_environment(&self) -> u64 {
        self.projection.advance_audio_environment()
    }

    /// Stops transport and discards the pending Play intent before the
    /// active graph is replaced.
    pub fn stop_and_discard_play_intent(&self) -> Result<(), RuntimeError> {
        self.transport.stop_and_discard_play_intent()
    }

    pub fn apply_and_wait(
        &self,
        projection: Arc<ProjectedTimeline>,
        key: ProjectionKey,
    ) -> Result<RuntimeProjectionStatus, RuntimeError> {
        let operation = self.projection.submit_operation(projection, key, true)?;
        self.projection
            .wait_for_operation(operation.operation_id, None)
    }

    /// Applies a proposed graph without making it the restart recovery source.
    pub fn apply_candidate_and_wait(
        &self,
        projection: Arc<ProjectedTimeline>,
        key: ProjectionKey,
    ) -> Result<RuntimeProjectionStatus, RuntimeError> {
        let operation = self.projection.submit_operation(projection, key, false)?;
        self.projection
            .wait_for_operation(operation.operation_id, None)
    }

    /// Projects `projection` as an audition graph on the current canonical key
    /// and waits until the native runtime has committed it. The canonical
    /// projection stays unchanged, so [`Self::end_audition`] returns to it.
    ///
    /// # Errors
    ///
    /// Propagates the projection error when no canonical projection exists to
    /// audition, when the preparation fails, or when newer work replaced it.
    pub fn submit_audition(
        &self,
        projection: Arc<ProjectedTimeline>,
        expected_epoch: u64,
    ) -> Result<RuntimeProjectionStatus, RuntimeError> {
        self.projection.submit_audition(projection, expected_epoch)
    }

    /// Projects the canonical graph again, replacing an active audition.
    pub fn end_audition(&self) {
        self.projection.end_audition();
    }

    /// Waits until the native timeline holds the projected graph for `key` so
    /// native device reads cannot run against a graph that is being replaced,
    /// and lets reads proceed when the runtime holds no projection for that
    /// key (for example in Safe Mode).
    ///
    /// # Errors
    ///
    /// Propagates the projection error when it failed or was replaced by a
    /// newer canonical state. Waiting does not impose a load deadline.
    pub(crate) fn wait_for_native_projection(
        &self,
        key: ProjectionKey,
    ) -> Result<ProjectionWait, RuntimeError> {
        self.projection.wait_for_projection(key, None)
    }

    /// Registers a Play intent without starting a new projection. Canonical
    /// mutations submit projections independently; when that projection is
    /// already active the native transport starts immediately, otherwise the
    /// activation hook starts it after the prepared graph is committed.
    ///
    /// A failed starting announcement rolls the intent back instead of
    /// leaving a wait behind that no activation could ever satisfy.
    pub(crate) fn request_play_when_ready(
        &self,
        projection: ProjectionKey,
    ) -> Result<PlayStart, RuntimeError> {
        let lease = self.transport.acquire()?;
        let PlayDecision { operation } = lease.request_play(Some(projection))?;
        if self.projection.is_ready_for(projection) {
            return match lease.play_if_current(Some(operation), Some(projection)) {
                Ok(true) => Ok(PlayStart::Started),
                Ok(false) => Ok(PlayStart::Waiting),
                Err(error) => {
                    self.projection.mark_failed(error.to_string());
                    Err(error)
                }
            };
        }
        if let Err(error) = lease.set_transport_starting() {
            lease.request_stop()?;
            return Err(error);
        }
        if self.projection.pending_work_for(projection) {
            Ok(PlayStart::Waiting)
        } else {
            Ok(PlayStart::Stalled)
        }
    }

    pub fn stop(&self) -> Result<RuntimeProjectionStatus, RuntimeError> {
        let lease = self.transport.acquire()?;
        let controller_result = lease.request_stop().map(|_| ());
        self.projection.notify();
        lease.run_native_after_stop_request(controller_result, || lease.stop())?;
        drop(lease);
        Ok(self.status())
    }

    /// Pauses playback at the current position while retaining the active projection.
    ///
    /// # Errors
    ///
    /// Returns an error if the active runtime cannot accept the pause request.
    pub fn pause(&self) -> Result<RuntimeProjectionStatus, RuntimeError> {
        let lease = self.transport.acquire()?;
        let controller_result = lease.request_stop().map(|_| ());
        self.projection.notify();
        lease.run_native_after_stop_request(controller_result, || lease.pause())?;
        drop(lease);
        Ok(self.status())
    }

    pub fn stop_and_seek_to_start<F>(&self, seek: F) -> Result<(), RuntimeError>
    where
        F: FnOnce() -> Result<(), RuntimeError>,
    {
        let lease = self.transport.acquire()?;
        let controller_result = lease.request_stop().map(|_| ());
        self.projection.notify();
        lease.run_native_after_stop_request(controller_result, || lease.stop())?;
        seek()
    }
}

#[cfg(test)]
mod tests {
    use super::RuntimeError;
    use super::*;
    use crate::runtime::{ProjectionDriver, TransportDriver};
    use riffra_api::output::RuntimeProjectionState;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    struct FakeDriver {
        generation: AtomicU64,
        loaded: Mutex<Vec<u64>>,
        pending: Mutex<Option<u64>>,
        prepare_delay: Duration,
        prepare_started: AtomicU64,
        transport_failure_once: AtomicU64,
        played: AtomicU64,
        starting: AtomicU64,
        stopped: AtomicU64,
    }

    impl FakeDriver {
        fn new(load_delay: Duration) -> Self {
            Self {
                generation: AtomicU64::new(1),
                loaded: Mutex::new(Vec::new()),
                pending: Mutex::new(None),
                prepare_delay: load_delay,
                prepare_started: AtomicU64::new(0),
                transport_failure_once: AtomicU64::new(0),
                played: AtomicU64::new(0),
                starting: AtomicU64::new(0),
                stopped: AtomicU64::new(0),
            }
        }
    }

    impl ProjectionDriver for FakeDriver {
        fn prepare_timeline_snapshot(
            &self,
            snapshot: &crate::execution::TimelineSnapshot,
            _progress: &dyn Fn(riffra_api::output::RuntimeLoadStep),
        ) -> Result<(), RuntimeError> {
            self.prepare_started.fetch_add(1, Ordering::Release);
            thread::sleep(self.prepare_delay);
            if self
                .transport_failure_once
                .compare_exchange(1, 0, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
            {
                return Err(RuntimeError::TransportLost {
                    message: "Native audio transport was lost.".into(),
                });
            }
            *self.pending.lock().unwrap() = Some(snapshot.revision);
            Ok(())
        }

        fn commit_timeline_snapshot(&self, _timeout: Duration) -> Result<(), RuntimeError> {
            let revision = self.pending.lock().unwrap().take().ok_or_else(|| {
                RuntimeError::NativeRejected("No prepared timeline snapshot is available.".into())
            })?;
            self.loaded.lock().unwrap().push(revision);
            Ok(())
        }

        fn discard_timeline_snapshot(&self, _timeout: Duration) -> Result<(), RuntimeError> {
            self.pending.lock().unwrap().take();
            Ok(())
        }

        fn runtime_generation(&self) -> u64 {
            self.generation.load(Ordering::Relaxed)
        }
    }

    impl TransportDriver for FakeDriver {
        fn set_transport_starting(&self) -> Result<(), RuntimeError> {
            self.starting.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }

        fn play_timeline(&self) -> Result<(), RuntimeError> {
            self.played.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }

        fn pause_timeline(&self) -> Result<(), RuntimeError> {
            Ok(())
        }

        fn stop_timeline(&self) -> Result<(), RuntimeError> {
            self.stopped.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
    }

    fn snapshot(revision: u64) -> Arc<ProjectedTimeline> {
        Arc::new(ProjectedTimeline {
            snapshot: crate::execution::TimelineSnapshot {
                project_id: "project:test".into(),
                revision,
                graph: crate::execution::ExecutionGraph {
                    automation: Vec::new(),
                    mixer: crate::execution::GraphMixer::default(),
                    mixdown: crate::execution::GraphMixdown::default(),
                    timebase: crate::execution::GraphTimebase {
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
                    loop_range: crate::execution::GraphLoopRange {
                        enabled: false,
                        start_tick: 0,
                        end_tick: 0,
                    },
                    punch_range: None,
                    metronome_enabled: false,
                    metronome_sound: riffra_core::MetronomeSound::Beep,
                    master_gain_db: (revision % 115) as f64 - 90.0,
                    tracks: Vec::new(),
                },
            },
            diagnostics: Default::default(),
        })
    }

    fn submit_canonical<D: RuntimeDriver>(
        reconciler: &RuntimeReconciler<D>,
        projection: Arc<ProjectedTimeline>,
        key: ProjectionKey,
    ) -> RuntimeProjectionStatus {
        let _ = reconciler.project_canonical(projection, key);
        reconciler.status()
    }

    fn key(sequence: u64, session_revision: u64) -> ProjectionKey {
        ProjectionKey {
            sequence,
            session_revision,
        }
    }

    fn wait_until(predicate: impl Fn() -> bool) {
        for _ in 0..100 {
            if predicate() {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(predicate());
    }

    #[test]
    fn ignores_a_response_from_an_old_runtime_generation() {
        let driver = Arc::new(FakeDriver::new(Duration::from_millis(20)));
        let reconciler =
            RuntimeReconciler::with_status_listener(Arc::clone(&driver), Arc::new(|_| {})).unwrap();
        submit_canonical(&reconciler, snapshot(4), key(4, 4));
        wait_until(|| driver.prepare_started.load(Ordering::Acquire) == 1);
        driver.generation.store(2, Ordering::Release);

        wait_until(|| {
            matches!(
                reconciler.status().state,
                RuntimeProjectionState::Idle | RuntimeProjectionState::Failed
            )
        });
        assert!(driver.loaded.lock().unwrap().is_empty());
        assert_eq!(reconciler.status().active_projection_sequence, None);
        assert!(reconciler.status().audio_environment_revision > 0);
    }

    #[test]
    fn projection_failure_after_starting_returns_native_transport_to_stopped() {
        // Arrange
        let driver = Arc::new(FakeDriver::new(Duration::from_millis(5)));
        driver.transport_failure_once.store(1, Ordering::Release);
        let reconciler =
            RuntimeReconciler::with_status_listener(Arc::clone(&driver), Arc::new(|_| {})).unwrap();

        // Act
        submit_canonical(&reconciler, snapshot(13), key(13, 13));
        assert!(reconciler.request_play_when_ready(key(13, 13)).is_ok());
        wait_until(|| {
            matches!(reconciler.status().state, RuntimeProjectionState::Failed)
                && driver.stopped.load(Ordering::Acquire) == 1
        });

        // Assert
        assert_eq!(driver.starting.load(Ordering::Relaxed), 1);
        assert_eq!(driver.played.load(Ordering::Relaxed), 0);
        assert_eq!(driver.stopped.load(Ordering::Acquire), 1);
    }

    #[test]
    fn stop_does_not_wait_for_runtime_preparation() {
        let driver = Arc::new(FakeDriver::new(Duration::from_millis(100)));
        let reconciler =
            RuntimeReconciler::with_status_listener(Arc::clone(&driver), Arc::new(|_| {})).unwrap();
        submit_canonical(&reconciler, snapshot(5), key(5, 5));
        wait_until(|| driver.prepare_started.load(Ordering::Acquire) == 1);

        let started = Instant::now();
        reconciler.stop().unwrap();
        assert!(started.elapsed() < Duration::from_millis(50));
        assert_eq!(driver.stopped.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn dropping_the_reconciler_does_not_join_a_stalled_runtime_worker() {
        let driver = Arc::new(FakeDriver::new(Duration::from_millis(500)));
        let reconciler =
            RuntimeReconciler::with_status_listener(Arc::clone(&driver), Arc::new(|_| {})).unwrap();
        submit_canonical(&reconciler, snapshot(6), key(6, 6));
        wait_until(|| driver.prepare_started.load(Ordering::Acquire) == 1);

        let started = Instant::now();
        drop(reconciler);
        assert!(started.elapsed() < Duration::from_millis(100));
    }

    #[test]
    fn an_audition_projects_on_the_canonical_key_until_the_canonical_graph_returns() {
        // Arrange
        let driver = Arc::new(FakeDriver::new(Duration::from_millis(5)));
        let reconciler =
            RuntimeReconciler::with_status_listener(Arc::clone(&driver), Arc::new(|_| {})).unwrap();
        submit_canonical(&reconciler, snapshot(1), key(1, 1));
        wait_until(|| reconciler.status().state == RuntimeProjectionState::Active);

        // Act
        let audition = reconciler.submit_audition(snapshot(7), 1).unwrap();

        // Assert: the audition graph is active on the canonical key.
        assert!(audition.audition);
        assert_eq!(audition.active_projection_sequence, Some(1));
        assert_eq!(driver.loaded.lock().unwrap().last(), Some(&7));

        // Act
        reconciler.end_audition();

        // Assert: the canonical graph is projected again.
        wait_until(|| !reconciler.status().audition);
        assert_eq!(reconciler.status().state, RuntimeProjectionState::Active);
        assert_eq!(reconciler.status().active_projection_sequence, Some(1));
        assert_eq!(driver.loaded.lock().unwrap().last(), Some(&1));
    }
}
