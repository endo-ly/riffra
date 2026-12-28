use riffra_api::output::{
    AnalysisLevelsResult, AnalysisMeasureResult, BackgroundJobStatus, JobKind, JobState,
    RenderCaptureResult, RenderResult, RenderStemsResult, ScanReport,
};
use riffra_engine::{HostEvent, NoopHostEventSink, SharedHostEventSink};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::{HashMap, VecDeque},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
};

/// Internal record held by [`JobRegistry`]. The result is kept as an opaque
/// JSON value because the registry is generic over job kinds; the typed
/// [`BackgroundJobStatus`] is produced when a status crosses the IPC boundary.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobStatus {
    pub id: String,
    pub kind: JobKind,
    pub state: JobState,
    pub progress: Option<f32>,
    pub message: String,
    pub result: Option<Value>,
}

/// Promotes an opaque [`JobStatus`] to a typed [`BackgroundJobStatus`]. The
/// result value is decoded into the type fixed by `kind`; a mismatched payload
/// is a worker encoding error and is surfaced as such.
///
/// # Errors
/// Returns a description when the stored result cannot be decoded into the type
/// the job kind demands.
pub fn to_background_status(status: JobStatus) -> Result<BackgroundJobStatus, String> {
    let JobStatus {
        id,
        kind,
        state,
        progress,
        message,
        result,
    } = status;
    Ok(match kind {
        JobKind::Scan => BackgroundJobStatus::Scan {
            id,
            state,
            progress,
            message,
            result: result
                .map(serde_json::from_value::<ScanReport>)
                .transpose()
                .map_err(|error| format!("scan result could not be decoded: {error}"))?,
        },
        JobKind::Render => BackgroundJobStatus::Render {
            id,
            state,
            progress,
            message,
            result: result
                .map(|result| serde_json::from_value::<RenderResult>(result).map(Box::new))
                .transpose()
                .map_err(|error| format!("render result could not be decoded: {error}"))?,
        },
        JobKind::RenderStems => BackgroundJobStatus::RenderStems {
            id,
            state,
            progress,
            message,
            result: result
                .map(serde_json::from_value::<RenderStemsResult>)
                .transpose()
                .map_err(|error| format!("render stems result could not be decoded: {error}"))?,
        },
        JobKind::RenderCapture => BackgroundJobStatus::RenderCapture {
            id,
            state,
            progress,
            message,
            result: result
                .map(serde_json::from_value::<RenderCaptureResult>)
                .transpose()
                .map_err(|error| format!("render capture result could not be decoded: {error}"))?,
        },
        JobKind::AnalysisMeasure => BackgroundJobStatus::AnalysisMeasure {
            id,
            state,
            progress,
            message,
            result: result
                .map(serde_json::from_value::<AnalysisMeasureResult>)
                .transpose()
                .map_err(|error| {
                    format!("analysis measure result could not be decoded: {error}")
                })?,
        },
        JobKind::AnalysisLevels => BackgroundJobStatus::AnalysisLevels {
            id,
            state,
            progress,
            message,
            result: result
                .map(serde_json::from_value::<AnalysisLevelsResult>)
                .transpose()
                .map_err(|error| format!("analysis levels result could not be decoded: {error}"))?,
        },
        JobKind::Audition => BackgroundJobStatus::Audition {
            id,
            state,
            progress,
            message,
            result: result
                .map(serde_json::from_value::<String>)
                .transpose()
                .map_err(|error| format!("audition result could not be decoded: {error}"))?,
        },
    })
}

/// Number of finished jobs whose records are retained.
const MAX_FINISHED_JOBS: usize = 64;

/// Smallest progress change of a job that subscribers are told about.
const PUBLISHED_PROGRESS_STEP: f32 = 0.01;

/// The part of a job status subscribers last received.
struct PublishedStatus {
    state: JobState,
    progress: Option<f32>,
    message: String,
}

impl PublishedStatus {
    fn of(status: &JobStatus) -> Self {
        Self {
            state: status.state,
            progress: status.progress,
            message: status.message.clone(),
        }
    }

    /// Whether `status` tells subscribers nothing they do not already know.
    fn covers(&self, status: &JobStatus) -> bool {
        let same_progress = match (self.progress, status.progress) {
            (Some(published), Some(current)) => {
                (current - published).abs() < PUBLISHED_PROGRESS_STEP
                    && !(current >= 1.0 && published < 1.0)
            }
            (published, current) => published == current,
        };
        self.state == status.state && self.message == status.message && same_progress
    }
}

struct PublicationState {
    covered: PublishedStatus,
    pending: VecDeque<JobStatus>,
    draining: bool,
}

/// Clears `draining` if a sink panics while emitting a queued status.
struct PublicationDrain<'a> {
    published: &'a Mutex<PublicationState>,
    armed: bool,
}

impl Drop for PublicationDrain<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if let Ok(mut publication) = self.published.lock() {
            publication.draining = false;
        }
    }
}

struct JobRecord {
    source_render_id: Option<String>,
    /// Guards transition snapshots and their pending queue. Lock order is
    /// `published` before `status`; neither lock is held while emitting.
    published: Mutex<PublicationState>,
    status: Mutex<JobStatus>,
    cancelled: Arc<AtomicBool>,
    finished_order: AtomicU64,
}

#[derive(Clone)]
pub struct JobRegistry {
    records: Arc<Mutex<HashMap<String, Arc<JobRecord>>>>,
    workers: Arc<Mutex<HashMap<String, JoinHandle<()>>>>,
    sequence: Arc<AtomicU64>,
    completion_sequence: Arc<AtomicU64>,
    render_access: Arc<Mutex<()>>,
    events: SharedHostEventSink,
}

impl Default for JobRegistry {
    fn default() -> Self {
        Self::new(Arc::new(NoopHostEventSink))
    }
}

impl JobRegistry {
    /// Creates a registry that reports every job transition to `events`.
    pub(crate) fn new(events: SharedHostEventSink) -> Self {
        Self {
            records: Arc::default(),
            workers: Arc::default(),
            sequence: Arc::default(),
            completion_sequence: Arc::default(),
            render_access: Arc::default(),
            events,
        }
    }

    pub fn start(&self, kind: JobKind) -> (String, JobStatus) {
        self.start_with_source(kind, None)
    }

    /// Excludes Render deletion while resolving and registering a managed-WAV job.
    pub(crate) fn lock_render_access(&self) -> Result<std::sync::MutexGuard<'_, ()>, String> {
        self.render_access
            .lock()
            .map_err(|_| "render access lock was poisoned".into())
    }

    pub(crate) fn start_analysis_measure(&self, render_id: Option<String>) -> (String, JobStatus) {
        self.start_with_source(JobKind::AnalysisMeasure, render_id)
    }

    pub(crate) fn start_analysis_levels(&self, render_id: String) -> (String, JobStatus) {
        self.start_with_source(JobKind::AnalysisLevels, Some(render_id))
    }

    fn start_with_source(
        &self,
        kind: JobKind,
        source_render_id: Option<String>,
    ) -> (String, JobStatus) {
        let label = kind.label();
        let sequence = self.sequence.fetch_add(1, Ordering::Relaxed);
        let id = format!("job:{label}:{sequence}");
        let status = JobStatus {
            id: id.clone(),
            kind,
            state: JobState::Queued,
            progress: None,
            message: format!("{label} job queued."),
            result: None,
        };
        let record = Arc::new(JobRecord {
            source_render_id,
            published: Mutex::new(PublicationState {
                covered: PublishedStatus::of(&status),
                pending: VecDeque::from([status.clone()]),
                draining: false,
            }),
            status: Mutex::new(status.clone()),
            cancelled: Arc::new(AtomicBool::new(false)),
            finished_order: AtomicU64::new(0),
        });
        self.records
            .lock()
            .expect("job registry lock should not be poisoned")
            .insert(id.clone(), Arc::clone(&record));
        self.drain_publications(&record);
        (id, status)
    }

    pub fn is_cancelled(&self, id: &str) -> bool {
        self.records
            .lock()
            .ok()
            .and_then(|records| records.get(id).cloned())
            .is_some_and(|record| record.cancelled.load(Ordering::Acquire))
    }

    pub fn cancellation_flag(&self, id: &str) -> Option<Arc<AtomicBool>> {
        self.records
            .lock()
            .ok()?
            .get(id)
            .map(|record| Arc::clone(&record.cancelled))
    }

    pub fn set_running(&self, id: &str, message: impl Into<String>) {
        self.update(id, |status, _| {
            if status.state != JobState::Queued {
                return;
            }
            status.state = JobState::Running;
            status.message = message.into();
        });
    }

    /// Updates running work without reviving a cancelled or terminal job.
    pub(crate) fn set_progress(&self, id: &str, progress: f32, message: impl Into<String>) {
        self.update(id, |status, _| {
            if status.state == JobState::Running {
                status.progress =
                    Some(status.progress.unwrap_or(0.0).max(progress.clamp(0.0, 1.0)));
                status.message = message.into();
            }
        });
    }

    pub fn complete(&self, id: &str, result: Value, message: impl Into<String>) {
        self.complete_if_not_cancelled(id, result, message, || {});
    }

    /// Completes the job and promotes its output while cancellation is excluded.
    ///
    /// # Returns
    /// `true` when the job completed and `promote` ran; `false` when cancellation
    /// or a terminal state prevented promotion.
    pub(crate) fn complete_if_not_cancelled(
        &self,
        id: &str,
        result: Value,
        message: impl Into<String>,
        promote: impl FnOnce(),
    ) -> bool {
        let Some(record) = self
            .records
            .lock()
            .ok()
            .and_then(|records| records.get(id).cloned())
        else {
            return false;
        };
        // `None` leaves an already finished job alone.
        let completed = self.transition(&record, |status| {
            if record.cancelled.load(Ordering::Acquire) || status.state == JobState::Cancelling {
                status.state = JobState::Cancelled;
                status.message = "Job cancelled; no partial result was promoted.".into();
                status.result = None;
                self.mark_finished(&record, status);
                return Some(false);
            }
            if matches!(
                status.state,
                JobState::Cancelled | JobState::Completed | JobState::Failed
            ) {
                return None;
            }
            promote();
            status.state = JobState::Completed;
            status.progress = Some(1.0);
            status.message = message.into();
            status.result = Some(result);
            self.mark_finished(&record, status);
            Some(true)
        });
        let Some(completed) = completed.flatten() else {
            return false;
        };
        self.reclaim_finished();
        completed
    }

    pub fn fail(&self, id: &str, message: impl Into<String>) {
        self.update(id, |status, record| {
            if record.cancelled.load(Ordering::Acquire) {
                status.state = JobState::Cancelled;
                status.message = "Job cancelled; no partial result was promoted.".into();
            } else {
                status.state = JobState::Failed;
                status.message = message.into();
            }
        });
    }

    pub fn status(&self, id: &str) -> Option<JobStatus> {
        let record = self.records.lock().ok()?.get(id).cloned()?;
        record.status.lock().ok().map(|status| status.clone())
    }

    pub(crate) fn render_deletion_blockers(&self, render_id: &str) -> Result<Vec<String>, String> {
        let records = self
            .records
            .lock()
            .map_err(|error| format!("render jobs could not be inspected: {error}"))?;
        let mut active = Vec::new();
        for (id, record) in records.iter() {
            let status = record
                .status
                .lock()
                .map_err(|error| format!("render job {id} could not be inspected: {error}"))?;
            if (matches!(
                status.kind,
                JobKind::Render | JobKind::RenderStems | JobKind::RenderCapture
            ) || record.source_render_id.as_deref() == Some(render_id))
                && matches!(
                    status.state,
                    JobState::Queued | JobState::Running | JobState::Cancelling
                )
            {
                active.push(id.clone());
            }
        }
        Ok(active)
    }

    /// Whether any render has not reached a terminal state.
    pub(crate) fn rendering(&self) -> bool {
        let records = self
            .records
            .lock()
            .expect("job registry lock should not be poisoned");
        records.values().any(|record| {
            let status = record
                .status
                .lock()
                .expect("job status lock should not be poisoned");
            matches!(
                status.kind,
                JobKind::Render | JobKind::RenderStems | JobKind::RenderCapture
            ) && matches!(
                status.state,
                JobState::Queued | JobState::Running | JobState::Cancelling
            )
        })
    }

    pub fn cancel(&self, id: &str) -> Option<JobStatus> {
        let record = self.records.lock().ok()?.get(id).cloned()?;
        self.transition(&record, |status| {
            if matches!(
                status.state,
                JobState::Queued | JobState::Running | JobState::Cancelling
            ) {
                record.cancelled.store(true, Ordering::Release);
                status.state = JobState::Cancelling;
                status.message =
                    "Cancellation requested; the worker is finishing its current block.".into();
            }
            status.clone()
        })
    }

    /// Requests cancellation for every non-terminal job owned by the Host.
    pub fn cancel_all(&self) {
        let records = self
            .records
            .lock()
            .map(|records| records.values().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        for record in records {
            self.transition(&record, |status| {
                if matches!(
                    status.state,
                    JobState::Queued | JobState::Running | JobState::Cancelling
                ) {
                    record.cancelled.store(true, Ordering::Release);
                    status.state = JobState::Cancelling;
                    status.message =
                        "Cancellation requested because the Host is shutting down.".into();
                }
            });
        }
    }

    pub(crate) fn spawn_worker<F>(&self, id: &str, name: &str, worker: F) -> Result<(), String>
    where
        F: FnOnce() + Send + 'static,
    {
        let (start_sender, start_receiver) = std::sync::mpsc::sync_channel(0);
        let handle = thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                if start_receiver.recv().is_ok() {
                    worker();
                }
            })
            .map_err(|error| format!("job worker could not start: {error}"))?;
        self.workers
            .lock()
            .map_err(|_| "job worker registry was poisoned".to_owned())?
            .insert(id.to_owned(), handle);
        start_sender
            .send(())
            .map_err(|_| "job worker could not be released".to_owned())
    }

    pub(crate) fn cancel_all_and_wait(&self) {
        self.cancel_all();
        let workers: Vec<JoinHandle<()>> = self
            .workers
            .lock()
            .map(|mut workers| workers.drain().map(|(_, worker)| worker).collect())
            .unwrap_or_default();
        for worker in workers {
            if worker.join().is_err() {
                tracing::warn!("background job worker panicked during Host shutdown");
            }
        }
    }

    pub fn mark_cancelled(&self, id: &str) {
        self.update(id, |status, _| {
            status.state = JobState::Cancelled;
            status.message = "Job cancelled; no partial result was promoted.".into();
            status.result = None;
        });
    }

    fn update(&self, id: &str, update: impl FnOnce(&mut JobStatus, &JobRecord)) {
        let Some(record) = self
            .records
            .lock()
            .ok()
            .and_then(|records| records.get(id).cloned())
        else {
            return;
        };
        let finished = self.transition(&record, |status| {
            if matches!(
                status.state,
                JobState::Completed | JobState::Failed | JobState::Cancelled
            ) {
                return false;
            }
            update(status, &record);
            self.mark_finished(&record, status);
            matches!(
                status.state,
                JobState::Completed | JobState::Failed | JobState::Cancelled
            )
        });
        if finished == Some(true) {
            self.reclaim_finished();
        }
    }

    /// Applies one change to a job and queues the status it produced. Returns
    /// `None` when the record is unreadable.
    fn transition<T>(
        &self,
        record: &JobRecord,
        change: impl FnOnce(&mut JobStatus) -> T,
    ) -> Option<T> {
        let (output, queued) = {
            let mut publication = record.published.lock().ok()?;
            let mut status = record.status.lock().ok()?;
            let output = change(&mut status);
            let snapshot = (!publication.covered.covers(&status)).then(|| status.clone());
            let queued = snapshot.is_some();
            if let Some(snapshot) = snapshot {
                publication.covered = PublishedStatus::of(&snapshot);
                publication.pending.push_back(snapshot);
            }
            (output, queued)
        };
        if queued {
            self.drain_publications(record);
        }
        Some(output)
    }

    /// Emits queued statuses in order without holding any lock during `emit`.
    fn drain_publications(&self, record: &JobRecord) {
        {
            let Ok(mut publication) = record.published.lock() else {
                return;
            };
            if publication.draining || publication.pending.is_empty() {
                return;
            }
            publication.draining = true;
        }
        let mut drain = PublicationDrain {
            published: &record.published,
            armed: true,
        };
        loop {
            let next = {
                let Ok(mut publication) = record.published.lock() else {
                    return;
                };
                match publication.pending.pop_front() {
                    Some(status) => Some(status),
                    None => {
                        publication.draining = false;
                        None
                    }
                }
            };
            let Some(status) = next else {
                drain.armed = false;
                return;
            };
            self.emit_snapshot(status);
        }
    }

    fn emit_snapshot(&self, status: JobStatus) {
        let id = status.id.clone();
        match to_background_status(status) {
            Ok(status) => self
                .events
                .emit(HostEvent::JobStatusChanged(Box::new(status))),
            Err(error) => {
                tracing::warn!(job = %id, %error, "background job status could not be published");
            }
        }
    }

    fn mark_finished(&self, record: &JobRecord, status: &JobStatus) {
        if !matches!(
            status.state,
            JobState::Completed | JobState::Failed | JobState::Cancelled
        ) || record.finished_order.load(Ordering::Acquire) != 0
        {
            return;
        }
        let order = self.completion_sequence.fetch_add(1, Ordering::AcqRel) + 1;
        record.finished_order.store(order, Ordering::Release);
    }

    /// Retains the latest finished records and joins workers that have exited.
    fn reclaim_finished(&self) {
        let removed = {
            let Ok(mut records) = self.records.lock() else {
                return;
            };
            let mut finished = records
                .iter()
                .filter_map(|(id, record)| {
                    let order = record.finished_order.load(Ordering::Acquire);
                    (order != 0).then(|| (order, id.clone()))
                })
                .collect::<Vec<_>>();
            let excess = finished.len().saturating_sub(MAX_FINISHED_JOBS);
            if excess == 0 {
                return;
            }
            finished.sort_by_key(|(order, _)| *order);
            let removed = finished
                .into_iter()
                .take(excess)
                .map(|(_, id)| id)
                .collect::<Vec<_>>();
            for id in &removed {
                records.remove(id);
            }
            removed
        };
        let finished_workers = {
            let Ok(mut workers) = self.workers.lock() else {
                return;
            };
            workers
                .extract_if(|id, worker| removed.contains(id) || worker.is_finished())
                .map(|(_, worker)| worker)
                .collect::<Vec<_>>()
        };
        for worker in finished_workers {
            let _ = worker.join();
        }
    }
}

/// Shared by background-job features: marks the job failed (or cancelled, if
/// the user asked to cancel before the result landed) and records the failure
/// to the diagnostics log so it is not silently swallowed.
pub fn fail(registry: &JobRegistry, data_root: &Path, id: &str, message: String) {
    if registry.is_cancelled(id) {
        registry.mark_cancelled(id);
    } else {
        tracing::warn!(data_root = %data_root.display(), error = %message, "background job failed");
        registry.fail(id, message);
    }
}

/// Shared by background-job features: encodes a strongly typed job result into
/// the [`Value`] shape the registry stores, surfacing encoding failures
/// through the same `fail` path as worker errors.
pub fn serialize_result<T: Serialize>(result: &T) -> Result<Value, String> {
    serde_json::to_value(result)
        .map_err(|error| format!("Job result could not be encoded: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_engine::HostEventSink;

    type Published = (String, JobState, Option<f32>, String);

    #[derive(Default)]
    struct PublishedJobs(Mutex<Vec<Published>>);

    impl PublishedJobs {
        fn take(&self) -> Vec<Published> {
            std::mem::take(&mut self.0.lock().unwrap())
        }
    }

    impl HostEventSink for PublishedJobs {
        fn emit(&self, event: HostEvent) {
            let HostEvent::JobStatusChanged(status) = event else {
                panic!("the job registry only reports job status");
            };
            let payload = serde_json::to_value(&status).unwrap();
            self.0.lock().unwrap().push((
                status.id().to_owned(),
                status.state(),
                payload["progress"].as_f64().map(|progress| progress as f32),
                payload["message"].as_str().unwrap().to_owned(),
            ));
        }
    }

    #[test]
    fn every_job_transition_is_published_in_order_and_small_progress_steps_are_withheld() {
        // Arrange
        let published = Arc::new(PublishedJobs::default());
        let registry = JobRegistry::new(published.clone());
        let step = |id: &str, state, progress, message: &str| {
            (id.to_owned(), state, progress, message.to_owned())
        };

        // Act: progress, completion, and calls a finished job ignores
        let (id, _) = registry.start(JobKind::Audition);
        registry.set_running(&id, "running");
        registry.set_progress(&id, 0.2, "rendering");
        registry.set_progress(&id, 0.205, "rendering");
        registry.set_progress(&id, 0.5, "rendering");
        registry.set_progress(&id, 0.5, "encoding");
        registry.set_progress(&id, 0.995, "encoding");
        registry.set_progress(&id, 1.0, "encoding");
        registry.set_running(&id, "late running");
        registry.complete(&id, serde_json::json!("audition.wav"), "done");
        registry.fail(&id, "late failure");
        registry.cancel(&id);

        // Assert
        assert_eq!(
            published.take(),
            [
                step(&id, JobState::Queued, None, "audition job queued."),
                step(&id, JobState::Running, None, "running"),
                step(&id, JobState::Running, Some(0.2), "rendering"),
                step(&id, JobState::Running, Some(0.5), "rendering"),
                step(&id, JobState::Running, Some(0.5), "encoding"),
                step(&id, JobState::Running, Some(0.995), "encoding"),
                step(&id, JobState::Running, Some(1.0), "encoding"),
                step(&id, JobState::Completed, Some(1.0), "done"),
            ]
        );

        // Act: every way a job can end without completing
        let (failed, _) = registry.start(JobKind::Scan);
        registry.fail(&failed, "broken");
        let (cancelled, _) = registry.start(JobKind::Scan);
        registry.cancel(&cancelled);
        registry.complete(&cancelled, serde_json::json!({}), "done");
        let (marked, _) = registry.start(JobKind::Scan);
        registry.mark_cancelled(&marked);
        let (shut_down, _) = registry.start(JobKind::Scan);
        registry.cancel_all();
        registry.cancel_all();

        // Assert
        let states = published
            .take()
            .into_iter()
            .map(|(id, state, ..)| (id, state))
            .collect::<Vec<_>>();
        assert_eq!(
            states,
            [
                (failed.clone(), JobState::Queued),
                (failed, JobState::Failed),
                (cancelled.clone(), JobState::Queued),
                (cancelled.clone(), JobState::Cancelling),
                (cancelled, JobState::Cancelled),
                (marked.clone(), JobState::Queued),
                (marked, JobState::Cancelled),
                (shut_down.clone(), JobState::Queued),
                (shut_down, JobState::Cancelling),
            ]
        );
    }

    #[derive(Default)]
    struct ReentrantSink {
        events: Mutex<Vec<(String, JobState)>>,
        registry: Mutex<Option<JobRegistry>>,
        trigger: AtomicBool,
    }

    impl HostEventSink for ReentrantSink {
        fn emit(&self, event: HostEvent) {
            let HostEvent::JobStatusChanged(status) = event else {
                panic!("the job registry only reports job status");
            };
            let id = status.id().to_owned();
            let state = status.state();
            self.events.lock().unwrap().push((id.clone(), state));
            if self.trigger.swap(false, Ordering::AcqRel)
                && let Some(registry) = self.registry.lock().unwrap().clone()
            {
                registry.cancel(&id);
            }
        }
    }

    #[test]
    fn a_reentrant_sink_does_not_deadlock_and_keeps_event_order() {
        // Arrange
        let sink = Arc::new(ReentrantSink::default());
        let registry = JobRegistry::new(sink.clone());
        let (id, _) = registry.start(JobKind::Scan);
        *sink.registry.lock().unwrap() = Some(registry.clone());
        sink.trigger.store(true, Ordering::Release);

        // Act
        registry.set_running(&id, "running");

        // Assert
        assert_eq!(
            *sink.events.lock().unwrap(),
            [
                (id.clone(), JobState::Queued),
                (id.clone(), JobState::Running),
                (id.clone(), JobState::Cancelling),
            ]
        );
        assert_eq!(registry.status(&id).unwrap().state, JobState::Cancelling);
    }

    #[derive(Default)]
    struct PanicOnceSink {
        events: Mutex<Vec<JobState>>,
        panic_next: AtomicBool,
    }

    impl HostEventSink for PanicOnceSink {
        fn emit(&self, event: HostEvent) {
            let HostEvent::JobStatusChanged(status) = event else {
                panic!("the job registry only reports job status");
            };
            self.events.lock().unwrap().push(status.state());
            if self.panic_next.swap(false, Ordering::AcqRel) {
                panic!("simulated sink panic");
            }
        }
    }

    #[test]
    fn a_panicking_sink_does_not_leave_the_publication_drain_stuck() {
        // Arrange
        let sink = Arc::new(PanicOnceSink::default());
        let registry = JobRegistry::new(sink.clone());
        let (id, _) = registry.start(JobKind::Scan);
        sink.panic_next.store(true, Ordering::Release);

        // Act: the sink panics while emitting Running
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            registry.set_running(&id, "running");
        }));
        registry.complete(
            &id,
            serde_json::json!({
                "root": "C:/VST3",
                "startedAtMs": 1,
                "finishedAtMs": 2,
                "plugins": [],
                "issues": [],
            }),
            "done",
        );

        // Assert: later events still drain and the job completes
        assert!(panicked.is_err());
        assert_eq!(
            *sink.events.lock().unwrap(),
            [JobState::Queued, JobState::Running, JobState::Completed]
        );
        assert_eq!(registry.status(&id).unwrap().state, JobState::Completed);
    }

    #[test]
    fn render_sources_are_protected_until_the_worker_reaches_a_terminal_state() {
        for (terminal, levels) in [JobState::Completed, JobState::Failed, JobState::Cancelled]
            .into_iter()
            .flat_map(|terminal| [(terminal, false), (terminal, true)])
        {
            let jobs = JobRegistry::default();
            let (id, _) = if levels {
                jobs.start_analysis_levels("render-source".into())
            } else {
                jobs.start_analysis_measure(Some("render-source".into()))
            };
            jobs.start_analysis_measure(None);
            jobs.start_analysis_measure(Some("render-other".into()));

            assert_eq!(
                jobs.render_deletion_blockers("render-source").unwrap(),
                std::slice::from_ref(&id)
            );
            jobs.set_running(&id, "measuring");
            if terminal == JobState::Cancelled {
                jobs.cancel(&id).unwrap();
                assert_eq!(
                    jobs.render_deletion_blockers("render-source").unwrap(),
                    std::slice::from_ref(&id)
                );
                jobs.mark_cancelled(&id);
            } else if terminal == JobState::Completed {
                jobs.complete(&id, serde_json::json!({}), "done");
            } else {
                jobs.fail(&id, "failed");
            }
            assert!(
                jobs.render_deletion_blockers("render-source")
                    .unwrap()
                    .is_empty()
            );
        }
    }

    #[test]
    fn cancellation_prevents_completion_from_promoting_a_result() {
        let registry = JobRegistry::default();
        let (id, status) = registry.start(JobKind::Scan);
        assert_eq!(status.state, JobState::Queued);
        registry.set_running(&id, "running");
        registry.set_progress(&id, 0.5, "half done");
        registry.set_progress(&id, 0.25, "still measuring");
        assert_eq!(registry.status(&id).unwrap().progress, Some(0.5));
        registry.cancel(&id).expect("job should exist");
        registry.set_running(&id, "late running");
        registry.set_progress(&id, 0.75, "late progress");
        assert_eq!(registry.status(&id).unwrap().state, JobState::Cancelling);
        assert_eq!(registry.status(&id).unwrap().progress, Some(0.5));
        let promoted = Arc::new(AtomicBool::new(false));
        let promotion = Arc::clone(&promoted);
        assert!(!registry.complete_if_not_cancelled(
            &id,
            serde_json::json!({"path":"output.wav"}),
            "done",
            move || promotion.store(true, Ordering::Release),
        ));
        let status = registry.status(&id).unwrap();
        assert_eq!(status.state, JobState::Cancelled);
        assert!(status.result.is_none());
        assert!(!promoted.load(Ordering::Acquire));
        registry.set_running(&id, "late running");
        registry.set_progress(&id, 1.0, "late progress");
        registry.fail(&id, "late failure");
        assert_eq!(registry.status(&id).unwrap().state, JobState::Cancelled);
    }

    #[test]
    fn an_uncancelled_stem_job_promotes_its_result_before_completion() {
        let registry = JobRegistry::default();
        let (id, _) = registry.start(JobKind::RenderStems);
        registry.set_running(&id, "rendering");
        let promoted = Arc::new(AtomicBool::new(false));
        let promotion = Arc::clone(&promoted);
        let result = RenderStemsResult {
            render_id: "render-1".into(),
            directory: "renders/render-1".into(),
            exported_directory: None,
            project_id: "project-1".into(),
            created_at_ms: None,
            source_revision: 4,
            sample_rate: 48_000,
            start_tick: 0,
            end_tick: 480,
            range_kind: "entireArrangement".into(),
            frames: 1_024,
            stems: Vec::new(),
            skipped_track_ids: Vec::new(),
            warnings: Vec::new(),
            section_name: None,
            section_occurrence: None,
            pre_roll_seconds: 0.0,
            pacing: riffra_api::output::RenderPacing {
                render_mode: riffra_core::RenderMode::Offline,
                plugin_warm_up_seconds: 0.0,
                realtime_plugins: Vec::new(),
                cached_instruments: Vec::new(),
            },
        };

        assert!(registry.complete_if_not_cancelled(
            &id,
            serialize_result(&result).unwrap(),
            "done",
            move || promotion.store(true, Ordering::Release),
        ));

        let BackgroundJobStatus::RenderStems {
            state,
            result: Some(actual),
            ..
        } = to_background_status(registry.status(&id).unwrap()).unwrap()
        else {
            panic!("render stems jobs preserve their typed result");
        };
        assert_eq!(state, JobState::Completed);
        assert_eq!(actual.project_id, result.project_id);
        assert_eq!(actual.sample_rate, result.sample_rate);
        assert_eq!(actual.frames, result.frames);
        assert!(promoted.load(Ordering::Acquire));
        registry.set_running(&id, "late running");
        registry.set_progress(&id, 0.5, "late progress");
        registry.fail(&id, "late failure");
        assert_eq!(registry.status(&id).unwrap().state, JobState::Completed);
    }

    #[test]
    fn finished_jobs_retain_only_the_latest_records() {
        // Arrange
        let registry = JobRegistry::default();
        let mut ids = Vec::new();

        // Act
        for _ in 0..MAX_FINISHED_JOBS + 2 {
            let (id, _) = registry.start(JobKind::Scan);
            registry.complete(&id, serde_json::json!({}), "done");
            ids.push(id);
        }

        // Assert
        assert!(registry.status(&ids[0]).is_none());
        assert!(registry.status(ids.last().unwrap()).is_some());
        assert_eq!(registry.records.lock().unwrap().len(), MAX_FINISHED_JOBS);
    }

    #[test]
    fn shutdown_waits_for_registered_workers() {
        let registry = JobRegistry::default();
        let (id, _) = registry.start(JobKind::Render);
        let finished = Arc::new(AtomicBool::new(false));
        let worker_finished = Arc::clone(&finished);
        registry
            .spawn_worker(&id, "test-job-worker", move || {
                thread::sleep(std::time::Duration::from_millis(10));
                worker_finished.store(true, Ordering::Release);
            })
            .unwrap();

        registry.cancel_all_and_wait();

        assert!(finished.load(Ordering::Acquire));
    }
}
