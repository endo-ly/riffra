use super::ProjectionDriver;
use super::projection_machine::{CanonicalSubmit, Effect, Input, Machine, ProjectionOperation};
use super::{PROJECTION_IDLE_POLL_INTERVAL, RuntimeError, is_retryable_native_kind, now_ms};
use crate::execution::ProjectedTimeline;
use riffra_api::output::RuntimeProjectionStatus;
use riffra_core::ProjectionKey;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub type ProjectionStatusHook = Arc<dyn Fn(RuntimeProjectionStatus) + Send + Sync>;

/// Outcome of waiting for a projection keyed by [`ProjectionKey`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProjectionWait {
    /// The projected graph for the requested key is active and idle.
    Ready,
    /// Nothing prepares the requested key and the runtime holds no projection
    /// for it, for example in Safe Mode or before the first commit. Native
    /// device reads may proceed with the live timeline state.
    Missing,
}

struct ProjectionCoordinatorSync {
    state: Mutex<Machine>,
    worker_wake: Condvar,
    operation_wake: Condvar,
}

pub(crate) struct ProjectionCoordinator<D: ProjectionDriver> {
    driver: Arc<D>,
    state: Arc<ProjectionCoordinatorSync>,
    worker: Mutex<Option<JoinHandle<()>>>,
    status_hook: ProjectionStatusHook,
    audition_epoch: AtomicU64,
}

impl<D: ProjectionDriver> ProjectionCoordinator<D> {
    pub(crate) fn new_with_status_hook(
        driver: Arc<D>,
        status_hook: ProjectionStatusHook,
    ) -> Result<Self, RuntimeError> {
        let state = Arc::new(ProjectionCoordinatorSync {
            state: Mutex::new(Machine::new(
                driver.runtime_generation(),
                Instant::now(),
                now_ms(),
            )),
            worker_wake: Condvar::new(),
            operation_wake: Condvar::new(),
        });
        let worker_state = state.clone();
        let worker_driver = driver.clone();
        let worker_hook = status_hook.clone();
        let worker = thread::Builder::new()
            .name("riffra-runtime-projection".into())
            .spawn(move || worker_loop(worker_driver, worker_state, worker_hook))
            .map_err(|error| {
                RuntimeError::Internal(format!("projection worker could not start: {error}"))
            })?;
        Ok(Self {
            driver,
            state,
            worker: Mutex::new(Some(worker)),
            status_hook,
            audition_epoch: AtomicU64::new(0),
        })
    }

    /// Submits `input` and returns its outcome. `input` receives the operation
    /// its waiter completes under when `wait` is set.
    fn submit(
        &self,
        wait: bool,
        input: impl FnOnce(Option<u64>) -> Input,
    ) -> Result<CanonicalSubmit, RuntimeError> {
        let mut machine = self.state.state.lock().expect("projection lock poisoned");
        let mut effects = machine.step(
            Input::GenerationObserved(self.driver.runtime_generation()),
            Instant::now(),
        );
        let operation = machine.next_operation();
        let submitted = machine.step(input(wait.then_some(operation)), Instant::now());
        let result = response(&submitted);
        effects.extend(submitted);
        if matches!(result, Ok(Some(CanonicalSubmit::Adopted)) | Err(_)) {
            machine.remove_waiter(operation);
        }
        let status = machine.status();
        drop(machine);
        notify_effects(&self.state, &self.status_hook, effects, status);
        result.map(|result| result.expect("submission produces a submission result"))
    }

    pub(crate) fn submit_operation(
        &self,
        projection: Arc<ProjectedTimeline>,
        key: ProjectionKey,
        canonical: bool,
    ) -> Result<ProjectionOperation, RuntimeError> {
        let submitted = self.submit(true, |waiter| {
            if canonical {
                Input::SubmitCanonical {
                    key,
                    projection,
                    waiter,
                }
            } else {
                Input::SubmitCandidate {
                    key,
                    projection,
                    waiter,
                }
            }
        })?;
        Ok(match submitted {
            CanonicalSubmit::Deferred(operation) | CanonicalSubmit::Queued(operation) => operation,
            CanonicalSubmit::Adopted => ProjectionOperation {
                operation_id: 0,
                key,
            },
        })
    }

    /// Projects `projection` as an audition graph on the current canonical key
    /// and waits until the native runtime has committed it.
    ///
    /// # Errors
    ///
    /// Returns the projection error when no canonical projection exists to
    /// audition, when the preparation fails, or when newer work replaced it.
    pub(crate) fn submit_audition(
        &self,
        projection: Arc<ProjectedTimeline>,
        expected_epoch: u64,
    ) -> Result<RuntimeProjectionStatus, RuntimeError> {
        let observed = self
            .audition_epoch
            .fetch_max(expected_epoch, Ordering::AcqRel);
        if expected_epoch < observed {
            return Err(RuntimeError::Superseded {
                message: "a newer audition replaced this audition".into(),
            });
        }
        let submitted = self.submit(true, |waiter| Input::SubmitAudition { projection, waiter })?;
        match submitted {
            CanonicalSubmit::Deferred(operation) | CanonicalSubmit::Queued(operation) => {
                self.wait_for_operation(operation.operation_id, None)
            }
            CanonicalSubmit::Adopted => Ok(self.status()),
        }
    }

    /// Projects the stored canonical graph again, replacing an audition graph.
    pub(crate) fn end_audition(&self) {
        self.step(Input::EndAudition);
    }

    pub(crate) fn submit_canonical(
        &self,
        projection: Arc<ProjectedTimeline>,
        key: ProjectionKey,
    ) -> Result<CanonicalSubmit, RuntimeError> {
        self.submit(false, |waiter| Input::SubmitCanonical {
            key,
            projection,
            waiter,
        })
    }

    fn step(&self, input: Input) {
        transition(&self.state, &self.status_hook, input);
    }

    pub(crate) fn status(&self) -> RuntimeProjectionStatus {
        self.step(Input::GenerationObserved(self.driver.runtime_generation()));
        self.state
            .state
            .lock()
            .expect("projection lock poisoned")
            .status()
    }

    pub(crate) fn is_ready_for(&self, key: ProjectionKey) -> bool {
        self.step(Input::GenerationObserved(self.driver.runtime_generation()));
        self.state
            .state
            .lock()
            .expect("projection lock poisoned")
            .ready_for(key)
    }

    pub(crate) fn pending_work_for(&self, key: ProjectionKey) -> bool {
        self.step(Input::GenerationObserved(self.driver.runtime_generation()));
        self.state
            .state
            .lock()
            .expect("projection lock poisoned")
            .pending_for(key)
    }

    pub(crate) fn wait_for_operation(
        &self,
        operation_id: u64,
        deadline: Option<Instant>,
    ) -> Result<RuntimeProjectionStatus, RuntimeError> {
        if operation_id == 0 {
            return Ok(self.status());
        }
        loop {
            self.step(Input::GenerationObserved(self.driver.runtime_generation()));
            let mut machine = self.state.state.lock().expect("projection lock poisoned");
            if let Some(result) = machine.result(operation_id).cloned() {
                machine.remove_waiter(operation_id);
                return result;
            }
            let remaining = deadline.map_or(Duration::from_millis(50), |deadline| {
                deadline.saturating_duration_since(Instant::now())
            });
            if remaining.is_zero() {
                drop(machine);
                self.step(Input::WaitExpired(operation_id));
                continue;
            }
            let (next, _) = self
                .state
                .operation_wake
                .wait_timeout(machine, remaining.min(Duration::from_millis(50)))
                .map_err(|_| {
                    RuntimeError::Internal("projection condition variable poisoned".into())
                })?;
            drop(next);
        }
    }

    /// Blocks while the projection for `key` is still being prepared and
    /// returns once its graph is active or nothing can produce it any more.
    /// Completion is signalled through the coordinator wake instead of a fixed
    /// polling sleep.
    ///
    /// # Errors
    ///
    /// Returns the recorded projection error when the projection for `key`
    /// failed or was replaced by a newer canonical state, and
    /// [`RuntimeError::Timeout`] when `timeout` elapses while it is still
    /// being prepared.
    pub(crate) fn wait_for_projection(
        &self,
        key: ProjectionKey,
        timeout: Option<Duration>,
    ) -> Result<ProjectionWait, RuntimeError> {
        let deadline = timeout.map(|timeout| Instant::now() + timeout);
        loop {
            self.step(Input::GenerationObserved(self.driver.runtime_generation()));
            let machine = self.state.state.lock().expect("projection lock poisoned");
            if machine.ready_for(key) {
                return Ok(ProjectionWait::Ready);
            }
            if !machine.pending_for(key) {
                let status = machine.status();
                drop(machine);
                if status.last_error.is_none() && status.target_projection_sequence.is_none() {
                    return Ok(ProjectionWait::Missing);
                }
                return Err(unreachable_projection(key, status));
            }
            let remaining = deadline.map_or(Duration::from_millis(50), |deadline| {
                deadline.saturating_duration_since(Instant::now())
            });
            if remaining.is_zero() {
                return Err(RuntimeError::Timeout {
                    message: format!(
                        "projection for sequence {} did not become ready before the caller deadline",
                        key.sequence
                    ),
                });
            }
            let (next, _) = self
                .state
                .operation_wake
                .wait_timeout(machine, remaining.min(Duration::from_millis(50)))
                .map_err(|_| {
                    RuntimeError::Internal("projection condition variable poisoned".into())
                })?;
            drop(next);
        }
    }

    pub(crate) fn notify(&self) {
        self.state.operation_wake.notify_all();
    }
    pub(crate) fn mark_failed(&self, message: String) {
        self.step(Input::Committed {
            operation: 0,
            result: Err(RuntimeError::NativeRejected(message)),
        });
    }
    pub(crate) fn advance_audio_environment(&self) -> u64 {
        self.step(Input::GenerationObserved(self.driver.runtime_generation()));
        self.step(Input::AudioEnvironmentAdvanced);
        self.status().audio_environment_revision
    }
    /// Rewinds a promoted canonical key so an older Session can be resubmitted.
    pub(crate) fn restore_canonical(&self, key: ProjectionKey) {
        self.step(Input::GenerationObserved(self.driver.runtime_generation()));
        self.step(Input::RestoreCanonical { key });
    }

    pub(crate) fn commit_candidate_as_canonical(
        &self,
        key: ProjectionKey,
    ) -> Result<(), RuntimeError> {
        self.step(Input::GenerationObserved(self.driver.runtime_generation()));
        let mut machine = self.state.state.lock().expect("projection lock poisoned");
        let effects = machine.step(Input::PromoteCandidate { key }, Instant::now());
        let result = response(&effects);
        let status = machine.status();
        drop(machine);
        notify_effects(&self.state, &self.status_hook, effects, status);
        result.map(|_| ())
    }
}

impl<D: ProjectionDriver> Drop for ProjectionCoordinator<D> {
    fn drop(&mut self) {
        self.step(Input::Stop);
        self.driver.force_shutdown();
        // Native plugins may remain inside foreign code during shutdown.
        // Detaching avoids an unbounded join on the closing thread.
        if let Ok(mut worker) = self.worker.lock() {
            let _ = worker.take();
        }
    }
}

fn transition(
    sync: &ProjectionCoordinatorSync,
    hook: &ProjectionStatusHook,
    input: Input,
) -> Vec<Effect> {
    let mut machine = sync.state.lock().expect("projection lock poisoned");
    let effects = machine.step(input, Instant::now());
    let status = machine.status();
    drop(machine);
    let mut native = Vec::new();
    let mut notifications = Vec::new();
    for effect in effects {
        match effect {
            Effect::Commit(_) | Effect::Discard(_) => native.push(effect),
            _ => notifications.push(effect),
        }
    }
    notify_effects(sync, hook, notifications, status);
    native
}

fn notify_effects(
    sync: &ProjectionCoordinatorSync,
    hook: &ProjectionStatusHook,
    effects: Vec<Effect>,
    status: RuntimeProjectionStatus,
) {
    sync.worker_wake.notify_one();
    for effect in effects {
        match effect {
            Effect::Complete { waiter, result } => {
                let _ = (waiter, result);
                sync.operation_wake.notify_all();
            }
            Effect::PublishStatus => hook(status.clone()),
            Effect::Prepare(_)
            | Effect::Commit(_)
            | Effect::Discard(_)
            | Effect::Respond { .. } => {}
        }
    }
}

fn response(effects: &[Effect]) -> Result<Option<CanonicalSubmit>, RuntimeError> {
    effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Respond { result } => Some(result.clone()),
            _ => None,
        })
        .expect("command transition produces a response")
}

fn unreachable_projection(key: ProjectionKey, status: RuntimeProjectionStatus) -> RuntimeError {
    let message = match status.last_error.as_deref() {
        Some(error) => format!(
            "projection for sequence {} cannot become ready: {error}",
            key.sequence
        ),
        None => format!(
            "projection for sequence {} cannot become ready and nothing prepares it",
            key.sequence
        ),
    };
    let targeting_other_key = matches!(
        (status.target_projection_sequence, status.target_session_revision),
        (Some(sequence), Some(revision))
            if sequence != key.sequence || revision != key.session_revision
    );
    if status.last_error.is_some() && !targeting_other_key {
        RuntimeError::Native {
            kind: status
                .last_error_code
                .clone()
                .unwrap_or_else(|| String::from("runtime")),
            message,
            operation: String::from("runtime.projection"),
            details: None,
        }
    } else {
        RuntimeError::Superseded { message }
    }
}

fn worker_loop<D: ProjectionDriver>(
    driver: Arc<D>,
    sync: Arc<ProjectionCoordinatorSync>,
    hook: ProjectionStatusHook,
) {
    loop {
        let request = {
            let mut machine = sync.state.lock().expect("projection lock poisoned");
            loop {
                let effects = machine.step(Input::WorkRequested, Instant::now());
                if let Some(work) = effects.into_iter().find_map(|effect| match effect {
                    Effect::Prepare(request) => Some(Ok(request)),
                    Effect::Respond { result: Err(error) } => Some(Err(error)),
                    _ => None,
                }) {
                    match work {
                        Ok(request) => break request,
                        Err(_) => return,
                    }
                }
                machine = sync
                    .worker_wake
                    .wait(machine)
                    .expect("projection condition variable poisoned");
            }
        };
        let result = driver.prepare_timeline_snapshot(&request.projection.snapshot, &|progress| {
            transition(
                &sync,
                &hook,
                Input::PreparationProgress {
                    operation: request.operation,
                    progress,
                },
            );
        });
        if matches!(&result, Err(RuntimeError::Native { kind, .. }) if is_retryable_native_kind(kind))
        {
            let idle = driver.wait_for_timeline_idle(PROJECTION_IDLE_POLL_INTERVAL);
            if let Err(error) = idle {
                if matches!(error, RuntimeError::Timeout { .. })
                    || matches!(&error, RuntimeError::Native { kind, operation, .. }
                        if kind == "runtimeLifecycle" && operation == "runtime.timeline.waitForIdle")
                {
                    continue;
                }
                transition(
                    &sync,
                    &hook,
                    Input::Prepared {
                        operation: request.operation,
                        result: Err(error),
                    },
                );
                continue;
            }
        }
        transition(
            &sync,
            &hook,
            Input::GenerationObserved(driver.runtime_generation()),
        );
        let effects = transition(
            &sync,
            &hook,
            Input::Prepared {
                operation: request.operation,
                result,
            },
        );
        for effect in effects {
            match effect {
                Effect::Commit(operation) => {
                    let result = driver.commit_timeline_snapshot(Duration::from_secs(3));
                    if matches!(&result, Err(RuntimeError::Native { kind, .. }) if is_retryable_native_kind(kind))
                    {
                        let _ = driver.wait_for_timeline_idle(PROJECTION_IDLE_POLL_INTERVAL);
                    }
                    transition(
                        &sync,
                        &hook,
                        Input::GenerationObserved(driver.runtime_generation()),
                    );
                    for effect in transition(&sync, &hook, Input::Committed { operation, result }) {
                        if let Effect::Discard(_) = effect {
                            let _ = driver.discard_timeline_snapshot(Duration::from_secs(3));
                        }
                    }
                }
                Effect::Discard(operation) => {
                    debug_assert_eq!(operation, request.operation);
                    let _ = driver.discard_timeline_snapshot(Duration::from_secs(3));
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_api::output::RuntimeProjectionState;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::thread;

    struct FakeProjectionDriver {
        loaded: Mutex<Vec<u64>>,
        pending: Mutex<Option<u64>>,
        prepare_delay: Duration,
        prepare_started: AtomicU64,
        busy_prepare_count: AtomicU64,
        failed_prepare_count: AtomicU64,
        wait_for_idle_count: AtomicU64,
    }

    impl FakeProjectionDriver {
        fn new(prepare_delay: Duration) -> Self {
            Self {
                loaded: Mutex::new(Vec::new()),
                pending: Mutex::new(None),
                prepare_delay,
                prepare_started: AtomicU64::new(0),
                busy_prepare_count: AtomicU64::new(0),
                failed_prepare_count: AtomicU64::new(0),
                wait_for_idle_count: AtomicU64::new(0),
            }
        }
    }

    impl ProjectionDriver for FakeProjectionDriver {
        fn prepare_timeline_snapshot(
            &self,
            snapshot: &crate::execution::TimelineSnapshot,
            _progress: &dyn Fn(riffra_api::output::RuntimeLoadStep),
        ) -> Result<(), RuntimeError> {
            self.prepare_started.fetch_add(1, Ordering::Release);
            thread::sleep(self.prepare_delay);
            let mut busy_count = self.busy_prepare_count.load(Ordering::Acquire);
            while busy_count > 0 {
                match self.busy_prepare_count.compare_exchange(
                    busy_count,
                    busy_count - 1,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                ) {
                    Ok(_) => {
                        return Err(RuntimeError::Native {
                            kind: "timelineBusy".into(),
                            message: "another timeline operation is running".into(),
                            operation: "timeline.prepare".into(),
                            details: None,
                        });
                    }
                    Err(next) => busy_count = next,
                }
            }
            let mut failed_count = self.failed_prepare_count.load(Ordering::Acquire);
            while failed_count > 0 {
                match self.failed_prepare_count.compare_exchange(
                    failed_count,
                    failed_count - 1,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                ) {
                    Ok(_) => {
                        return Err(RuntimeError::Native {
                            kind: "timeline".into(),
                            message: "VST failed to initialize".into(),
                            operation: "timeline.prepare".into(),
                            details: None,
                        });
                    }
                    Err(next) => failed_count = next,
                }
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

        fn wait_for_timeline_idle(&self, _timeout: Duration) -> Result<(), RuntimeError> {
            self.wait_for_idle_count.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }

        fn runtime_generation(&self) -> u64 {
            1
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

    fn reidentify(projection: &Arc<ProjectedTimeline>, revision: u64) -> Arc<ProjectedTimeline> {
        let mut projection = projection.as_ref().clone();
        projection.snapshot.revision = revision;
        Arc::new(projection)
    }

    fn submit_canonical<D: ProjectionDriver>(
        coordinator: &ProjectionCoordinator<D>,
        projection: Arc<ProjectedTimeline>,
        key: ProjectionKey,
    ) -> RuntimeProjectionStatus {
        let _ = coordinator.submit_operation(projection, key, true);
        coordinator.status()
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
    fn a_stale_audition_epoch_is_rejected() {
        // Arrange: no canonical projection exists, so the first submission
        // only records its epoch.
        let coordinator = ProjectionCoordinator::new_with_status_hook(
            Arc::new(FakeProjectionDriver::new(Duration::from_millis(1))),
            Arc::new(|_| {}),
        )
        .unwrap();
        let _ = coordinator.submit_audition(snapshot(1), 5);

        // Act
        let stale = coordinator.submit_audition(snapshot(1), 4);

        // Assert
        assert!(matches!(stale, Err(RuntimeError::Superseded { .. })));
    }

    #[test]
    fn a_caller_wait_expiring_does_not_cancel_a_queued_or_running_load() {
        let driver = Arc::new(FakeProjectionDriver::new(Duration::from_millis(40)));
        let coordinator =
            ProjectionCoordinator::new_with_status_hook(driver.clone(), Arc::new(|_| {})).unwrap();
        let operation = coordinator
            .submit_operation(snapshot(1), key(1, 1), true)
            .unwrap();
        assert!(matches!(
            coordinator.wait_for_operation(
                operation.operation_id,
                Some(Instant::now() + Duration::from_millis(5))
            ),
            Err(RuntimeError::Timeout { .. })
        ));
        assert!(matches!(
            coordinator.wait_for_projection(key(1, 1), Some(Duration::from_secs(1))),
            Ok(ProjectionWait::Ready)
        ));
        assert_eq!(coordinator.status().active_session_revision, Some(1));
        assert!(coordinator.status().last_error.is_none());
    }

    #[test]
    fn prepares_only_the_newest_snapshot_and_keeps_the_active_projection_usable() {
        // Arrange: submissions that overlap one preparation collapse onto the
        // newest snapshot only.
        let driver = Arc::new(FakeProjectionDriver::new(Duration::from_millis(20)));
        let coordinator =
            ProjectionCoordinator::new_with_status_hook(Arc::clone(&driver), Arc::new(|_| {}))
                .unwrap();
        submit_canonical(&coordinator, snapshot(1), key(1, 1));
        submit_canonical(&coordinator, snapshot(2), key(2, 2));
        submit_canonical(&coordinator, snapshot(3), key(3, 3));

        // Act / Assert
        wait_until(|| coordinator.status().active_session_revision == Some(3));
        let initial_loads = driver.loaded.lock().unwrap();
        assert_eq!(initial_loads.last(), Some(&3));
        assert!(!initial_loads.contains(&2));
        drop(initial_loads);

        // A prepare rejected as busy is reported as loading and retried once the
        // timeline is idle again.
        driver.busy_prepare_count.store(1, Ordering::Release);
        let busy = Arc::new(snapshot(4));
        submit_canonical(&coordinator, Arc::clone(&busy), key(4, 4));

        wait_until(|| coordinator.status().active_session_revision == Some(4));
        assert_eq!(driver.wait_for_idle_count.load(Ordering::Acquire), 1);
        assert_eq!(driver.loaded.lock().unwrap().last(), Some(&4));
        let retried = coordinator.status();
        assert_eq!(retried.state, RuntimeProjectionState::Active);
        assert_eq!(retried.last_error, None);
        assert_eq!(retried.last_error_code, None);

        // A failing prepare keeps the last active projection playable.
        driver.failed_prepare_count.store(1, Ordering::Release);
        submit_canonical(&coordinator, snapshot(5), key(5, 5));

        wait_until(|| coordinator.status().state == RuntimeProjectionState::Failed);
        let failed = coordinator.status();
        assert_eq!(failed.active_session_revision, Some(4));
        assert_eq!(failed.last_error_code.as_deref(), Some("timeline"));
        assert_eq!(driver.loaded.lock().unwrap().last(), Some(&4));
        let prepares_after_failure = driver.prepare_started.load(Ordering::Acquire);

        // Resubmitting the same graph under a new revision is adopted instead of
        // prepared again, which clears the failure.
        let adopted = coordinator
            .submit_canonical(reidentify(&busy, 6), key(6, 6))
            .unwrap();

        assert!(matches!(adopted, CanonicalSubmit::Adopted));
        let restored = coordinator.status();
        assert_eq!(restored.state, RuntimeProjectionState::Active);
        assert_eq!(restored.active_session_revision, Some(6));
        assert_eq!(restored.last_error, None);
        assert_eq!(restored.last_error_code, None);
        assert_eq!(
            driver.prepare_started.load(Ordering::Acquire),
            prepares_after_failure
        );
        assert_eq!(driver.loaded.lock().unwrap().last(), Some(&4),);
    }

    #[test]
    fn wait_for_projection_unblocks_when_the_requested_key_becomes_active() {
        // Arrange
        let coordinator = ProjectionCoordinator::new_with_status_hook(
            Arc::new(FakeProjectionDriver::new(Duration::from_millis(5))),
            Arc::new(|_| {}),
        )
        .unwrap();
        submit_canonical(&coordinator, snapshot(1), key(1, 1));

        // Act
        let wait = coordinator.wait_for_projection(key(1, 1), Some(Duration::from_secs(2)));

        // Assert
        assert!(matches!(wait, Ok(ProjectionWait::Ready)));
    }

    #[test]
    fn wait_for_projection_when_the_runtime_holds_no_projection_lifecycle() {
        // Arrange
        let coordinator = ProjectionCoordinator::new_with_status_hook(
            Arc::new(FakeProjectionDriver::new(Duration::from_millis(1))),
            Arc::new(|_| {}),
        )
        .unwrap();

        // Act / Assert
        // Nothing prepared or failed yet (Safe Mode or a fresh runtime):
        // device reads proceed with the live timeline state.
        assert!(matches!(
            coordinator.wait_for_projection(key(1, 1), Some(Duration::from_secs(1))),
            Ok(ProjectionWait::Missing)
        ));
    }

    #[test]
    fn wait_for_projection_reports_a_newer_canonical_state_as_superseded() {
        // Arrange
        let coordinator = ProjectionCoordinator::new_with_status_hook(
            Arc::new(FakeProjectionDriver::new(Duration::from_millis(50))),
            Arc::new(|_| {}),
        )
        .unwrap();
        submit_canonical(&coordinator, snapshot(1), key(1, 1));
        wait_until(|| coordinator.status().state == RuntimeProjectionState::Preparing);
        submit_canonical(&coordinator, snapshot(2), key(2, 2));

        // Act
        let wait = coordinator.wait_for_projection(key(1, 1), Some(Duration::from_secs(2)));

        // Assert
        assert!(matches!(
            wait,
            Err(RuntimeError::Superseded { message }) if message.contains("sequence 1")
        ));
    }

    #[test]
    fn wait_for_projection_reports_remaining_preparation_as_timeout() {
        // Arrange
        let coordinator = ProjectionCoordinator::new_with_status_hook(
            Arc::new(FakeProjectionDriver::new(Duration::from_millis(2_000))),
            Arc::new(|_| {}),
        )
        .unwrap();
        submit_canonical(&coordinator, snapshot(1), key(1, 1));

        // Act
        let wait = coordinator.wait_for_projection(key(1, 1), Some(Duration::from_millis(30)));

        // Assert
        assert!(matches!(
            wait,
            Err(RuntimeError::Timeout { message }) if message.contains("sequence 1")
        ));
    }
}
