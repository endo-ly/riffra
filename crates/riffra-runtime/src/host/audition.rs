//! Auditioning one revision, live or rendered, without committing it.

use super::HostState;
use super::control::{audio_error, command_error, runtime_error, runtime_unavailable};
use crate::HostEvent;
use crate::jobs::{self, JobStatus};
use crate::render;
use riffra_api::output::{
    ArrangementMutationResult, AuditionState, AuditionStatus, BackgroundJobStatus, JobKind,
    JobState,
};
use riffra_api::params::{AuditionRange, AuditionRenderParams, AuditionStartParams, RevisionRef};
use riffra_control::{ErrorCode, ProtocolError};
use riffra_core::{
    CanonicalState, CommitSource, CreativeSession, EffectOwner, RevisionNumber, TickRange,
    TimelineTick, Vst3Plugin, WorkState,
};
use riffra_engine::execution;
use riffra_host::open_project::{Committed, ProjectWriter};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};

const AUDITION_PREPARED_MESSAGE: &str = "Audition audio prepared.";

/// One audition; a Host runs at most one at a time.
#[derive(Clone)]
pub(super) struct Audition {
    /// Revision whose song is heard.
    revision: RevisionNumber,
    /// Audible range in the ticks of that revision.
    range: TickRange,
    /// Head revision when the audition started; another head ends it.
    head: RevisionNumber,
    /// Song content of the revision, kept so work commits can rebuild the
    /// projection.
    session: Arc<CreativeSession>,
    mode: AuditionMode,
    /// Monotonic identity of this audition.
    epoch: u64,
    /// Render job while a rendered audition is prepared.
    job_id: Option<String>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum AuditionMode {
    Live,
    Rendered,
}

impl Audition {
    fn status(&self) -> AuditionStatus {
        AuditionStatus {
            state: match (self.mode, self.job_id.is_some()) {
                (AuditionMode::Live, _) => AuditionState::Live,
                (AuditionMode::Rendered, true) => AuditionState::Preparing,
                (AuditionMode::Rendered, false) => AuditionState::Rendered,
            },
            revision: Some(self.revision),
            range: Some(self.range),
            job_id: self.job_id.clone(),
        }
    }
}

impl HostState {
    /// Returns the audition the Host runs, or the idle status.
    pub(super) fn audition_status(&self) -> AuditionStatus {
        self.audition
            .lock()
            .expect("audition lock was poisoned")
            .as_ref()
            .map_or_else(AuditionStatus::default, Audition::status)
    }

    /// Starts auditioning the revision and range `params` select.
    ///
    /// # Errors
    ///
    /// Rejects the request in Safe Mode, while recording, for a revision
    /// reference that names no revision, and for a range that has no positive
    /// duration or cannot be expressed in the auditioned revision's PPQ.
    pub(super) fn start_audition(
        self: &Arc<Self>,
        params: AuditionStartParams,
        current: CanonicalState,
        writer: ProjectWriter<'_>,
        source: &CommitSource,
        publish: &dyn Fn(&ProjectWriter<'_>, Committed<()>) -> ArrangementMutationResult,
    ) -> Result<(AuditionStatus, u64), ProtocolError> {
        if self.safe_mode {
            return Err(runtime_unavailable("Safe Mode keeps auditioning offline"));
        }
        let audio = self.audio.query().status().map_err(audio_error)?;
        if audio.recording.active || audio.recording.processing {
            return Err(command_error(
                "Stop recording before auditioning a revision.",
            ));
        }
        let (revision, session) = audition_revision(&params.revision, &writer)?;
        let requested_range = match params.range {
            AuditionRange::Ticks(range) => range,
            AuditionRange::Musical(range) => {
                let timebase = &current.session.arrangement.timebase;
                let start = range
                    .start
                    .parse::<riffra_core::MusicalPosition>()
                    .map_err(|error| {
                        invalid_audition(format!("invalid audition start: {error}"))
                    })?;
                let end = range
                    .end
                    .parse::<riffra_core::MusicalPosition>()
                    .map_err(|error| invalid_audition(format!("invalid audition end: {error}")))?;
                TickRange {
                    start_tick: timebase
                        .musical_position_to_tick(start)
                        .map_err(|error| invalid_audition(error.to_string()))?
                        .0,
                    end_tick: timebase
                        .musical_position_to_tick(end)
                        .map_err(|error| invalid_audition(error.to_string()))?
                        .0,
                }
            }
        };
        if requested_range.end_tick <= requested_range.start_tick {
            return Err(invalid_audition(
                "the audition range must have a positive duration",
            ));
        }
        if revision == current.history.head.number {
            self.end_audition();
            return Ok((AuditionStatus::default(), current.sequence));
        }
        let range = range_in(
            requested_range,
            current.session.arrangement.timebase.ppq,
            session.arrangement.timebase.ppq,
        )?;
        let mode = if plays_live(&current.session, &session) {
            AuditionMode::Live
        } else {
            AuditionMode::Rendered
        };
        let replaced = self.take_audition().is_some();
        if replaced && mode == AuditionMode::Rendered {
            // The previous audition stops sounding while this one renders; a
            // live audition replaces it directly instead.
            self.runtime.end_audition();
        }
        let mut context = self.session_context(Some(writer), current.clone(), publish, source)?;
        let committed = context.commit(|mut app| {
            app.update_loop_range(
                true,
                TimelineTick(requested_range.start_tick),
                TimelineTick(requested_range.end_tick),
            )
        });
        drop(context);
        let (mutation, _) = match committed {
            Ok(committed) => committed,
            Err(error) => {
                self.abort_audition(replaced);
                return Err(error.protocol_error());
            }
        };
        let canonical = mutation.canonical;
        let work = audition_work(&canonical.work, session.arrangement.timebase.ppq);
        let audition = Audition {
            revision,
            range,
            head: current.history.head.number,
            session: Arc::clone(&session),
            mode,
            epoch: self.next_audition_epoch(),
            job_id: None,
        };
        let started = match mode {
            AuditionMode::Live => self
                .project_proposed_session(&canonical.project_id, &session, &work)
                .map(Arc::new)
                .map_err(command_error)
                .and_then(|projection| {
                    self.runtime
                        .submit_audition(projection, audition.epoch)
                        .map_err(runtime_error)
                })
                .map(|_| self.install_audition(Some(audition))),
            AuditionMode::Rendered => {
                self.start_audition_render(audition, work, &canonical.project_id)
            }
        };
        if let Err(error) = started {
            self.abort_audition(replaced);
            return Err(error);
        }
        Ok((self.audition_status(), canonical.sequence))
    }

    /// Renders one whole revision to an audition file without touching playback.
    ///
    /// # Errors
    ///
    /// Fails for a revision reference that names no revision, an invalid work
    /// state, or a render job that cannot be started.
    pub(super) fn start_audition_file_render(
        self: &Arc<Self>,
        params: AuditionRenderParams,
        current: CanonicalState,
        writer: &ProjectWriter<'_>,
    ) -> Result<BackgroundJobStatus, ProtocolError> {
        let (revision, session) = audition_revision(&params.revision, writer)?;
        let work = audition_work(&current.work, session.arrangement.timebase.ppq);
        let extent = render::AuditionExtent::EntireArrangement;
        let output = render::audition_output_path(
            &self.data_root,
            &current.project_id,
            revision,
            extent,
            &work,
        )
        .map_err(command_error)?;
        match self.claim_audition_render_job(&output) {
            AuditionRenderClaim::Existing(status) => {
                jobs::to_background_status(status).map_err(command_error)
            }
            AuditionRenderClaim::Started {
                job_id,
                status,
                guard,
            } => {
                if output.is_file() {
                    let completed = self.complete_audition_render_job(&job_id, &output);
                    drop(guard);
                    completed
                } else {
                    self.spawn_audition_render_job(AuditionRenderJob {
                        job_id,
                        output,
                        project_id: current.project_id,
                        session,
                        work,
                        extent,
                        target: AuditionRenderTarget::File(guard),
                    })?;
                    jobs::to_background_status(status).map_err(command_error)
                }
            }
        }
    }

    fn complete_audition_render_job(
        &self,
        job_id: &str,
        output: &Path,
    ) -> Result<BackgroundJobStatus, ProtocolError> {
        self.jobs.complete(
            job_id,
            serde_json::Value::String(output.to_string_lossy().into_owned()),
            AUDITION_PREPARED_MESSAGE,
        );
        let status = self
            .jobs
            .status(job_id)
            .ok_or_else(|| command_error("audition job could not be read"))?;
        jobs::to_background_status(status).map_err(command_error)
    }

    fn claim_audition_render_job(self: &Arc<Self>, output: &Path) -> AuditionRenderClaim {
        let mut renders = self
            .audition_renders
            .lock()
            .expect("audition render lock was poisoned");
        if let Some(status) = renders.get(output).and_then(|id| self.jobs.status(id))
            && !matches!(status.state, JobState::Failed | JobState::Cancelled)
        {
            return AuditionRenderClaim::Existing(status);
        }
        let (job_id, status) = self.jobs.start(JobKind::Audition);
        renders.insert(output.to_path_buf(), job_id.clone());
        let guard = AuditionRenderGuard {
            host: Arc::downgrade(self),
            output: output.to_path_buf(),
            job_id: job_id.clone(),
        };
        AuditionRenderClaim::Started {
            job_id,
            status,
            guard,
        }
    }

    fn spawn_audition_render_job(
        self: &Arc<Self>,
        job: AuditionRenderJob,
    ) -> Result<(), ProtocolError> {
        let AuditionRenderJob {
            job_id,
            output,
            project_id,
            session,
            work,
            extent,
            target,
        } = job;
        let Some(cancelled) = self.jobs.cancellation_flag(&job_id) else {
            self.jobs
                .fail(&job_id, "audition job could not be registered");
            return Err(command_error("audition job could not be registered"));
        };
        let data_root = self.data_root.clone();
        let library_db = self.library_db.clone();
        let built_in_instruments = Arc::clone(&self.built_in_instruments);
        let worker = self.render_worker.clone();
        let jobs = self.jobs.clone();
        let worker_jobs = jobs.clone();
        let host = Arc::downgrade(self);
        let worker_job = job_id.clone();
        jobs.spawn_worker(&job_id, "riffra-audition-job", move || {
            worker_jobs.set_running(&worker_job, "Rendering the audition.");
            let rendered = render::render_audition(
                &worker,
                render::AuditionRenderContext {
                    library_db: library_db.clone(),
                    built_in_instruments: built_in_instruments.as_ref(),
                    session: &session,
                    work: &work,
                    extent,
                },
                &output,
                cancelled.as_ref(),
            );
            let host = host.upgrade();
            let prepared = match rendered {
                Ok(()) => match &host {
                    Some(host) => match &target {
                        AuditionRenderTarget::File(_) => Ok(true),
                        AuditionRenderTarget::Playback => {
                            host.finish_rendered_audition(&worker_job, &project_id, &output)
                        }
                    },
                    None => return,
                },
                Err(error) => Err(error),
            };
            match prepared {
                Ok(true) => worker_jobs.complete(
                    &worker_job,
                    serde_json::Value::String(output.to_string_lossy().into_owned()),
                    AUDITION_PREPARED_MESSAGE,
                ),
                Ok(false) => jobs::fail(
                    &worker_jobs,
                    &data_root,
                    &worker_job,
                    "Audition was replaced before its audio was ready.".into(),
                ),
                Err(error) => {
                    jobs::fail(&worker_jobs, &data_root, &worker_job, error);
                    if matches!(target, AuditionRenderTarget::Playback)
                        && let Some(host) = host
                    {
                        host.fail_rendered_audition(&worker_job);
                    }
                }
            }
            match target {
                AuditionRenderTarget::File(guard) => drop(guard),
                AuditionRenderTarget::Playback => {}
            }
        })
        .map_err(|error| {
            jobs.fail(&job_id, error.clone());
            command_error(format!("audition job could not start: {error}"))
        })
    }

    /// Ends the audition and returns playback to the head revision.
    pub(super) fn end_audition(&self) {
        if self.take_audition().is_some() {
            self.release_audition();
        }
    }

    /// Ends the audition of a Project that is closing and drops its rendered
    /// cache.
    pub(super) fn end_audition_for_project(&self, project_id: &str) {
        self.end_audition();
        render::remove_audition_cache(&self.data_root, project_id);
    }

    /// Ends the audition when a commit moved the Project to another revision.
    /// Called after the commit's projection was submitted, which an audition
    /// keeps as the canonical intent, so ending it projects the new revision.
    pub(super) fn end_audition_for_revision(&self, history_head: u64) {
        let moved = self
            .audition
            .lock()
            .expect("audition lock was poisoned")
            .as_ref()
            .is_some_and(|audition| audition.head != history_head);
        if moved {
            self.end_audition();
        }
    }

    /// Rebuilds the audition over the work state a commit changed, unless a
    /// newer rebuild made this request stale. The caller runs this outside the
    /// Project writer so a slow native preparation cannot stall canonical
    /// writers.
    pub(super) fn rebuild_audition(&self, revision: u64) {
        if self.audition_rebuild.load(Ordering::Acquire) != revision {
            return;
        }
        let Some(audition) = self
            .audition
            .lock()
            .expect("audition lock was poisoned")
            .clone()
        else {
            return;
        };
        let canonical = self.project.read().canonical.clone();
        let work = audition_work(&canonical.work, audition.session.arrangement.timebase.ppq);
        match audition.mode {
            AuditionMode::Live => {
                let projection =
                    self.project_proposed_session(&canonical.project_id, &audition.session, &work);
                if self.audition_rebuild.load(Ordering::Acquire) != revision {
                    return;
                }
                let projection = match projection {
                    Ok(projection) => projection,
                    Err(error) => {
                        tracing::warn!(%error, "audition projection could not be rebuilt");
                        self.end_audition_if_epoch(audition.epoch);
                        return;
                    }
                };
                match self
                    .runtime
                    .submit_audition(Arc::new(projection), audition.epoch)
                {
                    Ok(_) => {}
                    Err(riffra_engine::RuntimeError::Superseded { .. }) => {}
                    Err(error) => {
                        tracing::warn!(%error, "audition projection could not be rebuilt");
                        self.end_audition_if_epoch(audition.epoch);
                    }
                }
            }
            AuditionMode::Rendered => {
                if self.audition_rebuild.load(Ordering::Acquire) != revision
                    || !self.audition_epoch_matches(audition.epoch)
                {
                    return;
                }
                let Some(host) = self.owner() else {
                    return;
                };
                let epoch = audition.epoch;
                let project_id = canonical.project_id.clone();
                if let Err(error) = host.start_audition_render(audition, work, &project_id) {
                    tracing::warn!(error = %error.message, "audition render could not be restarted");
                    self.end_audition_if_epoch(epoch);
                }
            }
        }
    }

    fn next_audition_epoch(&self) -> u64 {
        self.audition_epoch.fetch_add(1, Ordering::AcqRel) + 1
    }

    fn audition_epoch_matches(&self, epoch: u64) -> bool {
        self.audition
            .lock()
            .expect("audition lock was poisoned")
            .as_ref()
            .is_some_and(|audition| audition.epoch == epoch)
    }

    fn audition_matches(&self, job_id: &str, epoch: u64) -> bool {
        self.audition
            .lock()
            .expect("audition lock was poisoned")
            .as_ref()
            .is_some_and(|audition| {
                audition.job_id.as_deref() == Some(job_id) && audition.epoch == epoch
            })
    }

    /// Renders `work` to the audition cache and plays it once the job is done.
    /// A file already in the cache plays at once, without a job.
    fn start_audition_render(
        self: &Arc<Self>,
        mut audition: Audition,
        work: WorkState,
        project_id: &str,
    ) -> Result<(), ProtocolError> {
        let extent = render::AuditionExtent::Range(audition.range);
        let output = render::audition_output_path(
            &self.data_root,
            project_id,
            audition.revision,
            extent,
            &work,
        )
        .map_err(command_error)?;
        if output.is_file() {
            if let Some(previous) = audition.job_id.take() {
                self.jobs.cancel(&previous);
            }
            let projection = execution::project_audition_audio(
                &self.data_root,
                project_id,
                &audition.session.arrangement.timebase,
                &work,
                audition.range,
                &output,
            )
            .map_err(command_error)?;
            self.runtime
                .submit_audition(Arc::new(projection), audition.epoch)
                .map_err(runtime_error)?;
            self.install_audition(Some(audition));
            return Ok(());
        }
        let (job_id, _) = self.jobs.start(JobKind::Audition);
        if let Some(previous) = audition.job_id.replace(job_id.clone()) {
            self.jobs.cancel(&previous);
        }
        self.install_audition(Some(audition.clone()));
        self.spawn_audition_render_job(AuditionRenderJob {
            job_id,
            output,
            project_id: project_id.to_owned(),
            session: Arc::clone(&audition.session),
            work,
            extent,
            target: AuditionRenderTarget::Playback,
        })
    }

    /// Plays the rendered file of `job_id`. Returns whether the job still
    /// belonged to the running audition.
    fn finish_rendered_audition(
        &self,
        job_id: &str,
        project_id: &str,
        output: &Path,
    ) -> Result<bool, String> {
        let (session, range, epoch) = {
            let auditions = self.audition.lock().expect("audition lock was poisoned");
            let Some(audition) = auditions
                .as_ref()
                .filter(|audition| audition.job_id.as_deref() == Some(job_id))
            else {
                return Ok(false);
            };
            (
                Arc::clone(&audition.session),
                audition.range,
                audition.epoch,
            )
        };
        let canonical = self.project.read();
        let work = audition_work(&canonical.canonical.work, session.arrangement.timebase.ppq);
        let projection = execution::project_audition_audio(
            &self.data_root,
            project_id,
            &session.arrangement.timebase,
            &work,
            range,
            output,
        )?;
        if !self.audition_matches(job_id, epoch) {
            return Ok(false);
        }
        match self.runtime.submit_audition(Arc::new(projection), epoch) {
            Ok(_) => {}
            Err(riffra_engine::RuntimeError::Superseded { .. }) => return Ok(false),
            Err(error) => return Err(error.to_string()),
        }
        let mut auditions = self.audition.lock().expect("audition lock was poisoned");
        let Some(audition) = auditions.as_mut().filter(|audition| {
            audition.job_id.as_deref() == Some(job_id) && audition.epoch == epoch
        }) else {
            return Ok(false);
        };
        audition.job_id = None;
        let status = audition.status();
        drop(auditions);
        self.events.emit(HostEvent::AuditionStatusChanged(status));
        Ok(true)
    }

    /// Ends the audition whose render job could not prepare it.
    fn fail_rendered_audition(&self, job_id: &str) {
        let mut auditions = self.audition.lock().expect("audition lock was poisoned");
        let owned = auditions
            .as_ref()
            .is_some_and(|audition| audition.job_id.as_deref() == Some(job_id));
        if !owned {
            return;
        }
        auditions.take();
        drop(auditions);
        self.release_audition();
    }

    /// Clears a failed start and returns playback to the audition that sounded
    /// before it.
    fn abort_audition(&self, replaced: bool) {
        let installed = self.take_audition().is_some();
        if replaced || installed {
            self.release_audition();
        }
    }

    /// Ends only the audition identified by `epoch`, leaving a newer one alone.
    fn end_audition_if_epoch(&self, epoch: u64) {
        let audition = {
            let mut auditions = self.audition.lock().expect("audition lock was poisoned");
            if auditions
                .as_ref()
                .is_some_and(|audition| audition.epoch == epoch)
            {
                auditions.take()
            } else {
                None
            }
        };
        let Some(audition) = audition else {
            return;
        };
        if let Some(job_id) = audition.job_id.as_deref() {
            self.jobs.cancel(job_id);
        }
        self.release_audition();
    }

    /// Returns playback to the head revision after the audition state is gone.
    fn release_audition(&self) {
        self.runtime.end_audition();
        self.events
            .emit(HostEvent::AuditionStatusChanged(AuditionStatus::default()));
    }

    /// Removes the audition and cancels the preparation it was waiting for.
    fn take_audition(&self) -> Option<Audition> {
        let audition = self
            .audition
            .lock()
            .expect("audition lock was poisoned")
            .take();
        if let Some(job_id) = audition
            .as_ref()
            .and_then(|audition| audition.job_id.as_deref())
        {
            self.jobs.cancel(job_id);
        }
        audition
    }

    /// Publishes the audition the Host now runs.
    fn install_audition(&self, next: Option<Audition>) {
        let previous = self.audition_status();
        *self.audition.lock().expect("audition lock was poisoned") = next;
        let status = self.audition_status();
        if status != previous {
            self.events.emit(HostEvent::AuditionStatusChanged(status));
        }
    }
}

/// Registers one audition file as being rendered until this value is dropped.
struct AuditionRenderGuard {
    host: Weak<HostState>,
    output: PathBuf,
    job_id: String,
}

impl Drop for AuditionRenderGuard {
    fn drop(&mut self) {
        let Some(host) = self.host.upgrade() else {
            return;
        };
        let Ok(mut renders) = host.audition_renders.lock() else {
            tracing::warn!("audition render lock was poisoned during cleanup");
            return;
        };
        if renders
            .get(&self.output)
            .is_some_and(|id| id == &self.job_id)
        {
            renders.remove(&self.output);
        }
    }
}

enum AuditionRenderClaim {
    Existing(JobStatus),
    Started {
        job_id: String,
        status: JobStatus,
        guard: AuditionRenderGuard,
    },
}

/// Who hears the rendered file.
enum AuditionRenderTarget {
    /// A client that fetches it; the registration ends with the job.
    File(AuditionRenderGuard),
    /// The running audition of this Host.
    Playback,
}

struct AuditionRenderJob {
    job_id: String,
    output: PathBuf,
    project_id: String,
    session: Arc<CreativeSession>,
    work: WorkState,
    extent: render::AuditionExtent,
    target: AuditionRenderTarget,
}

/// Returns the revision number and song content `reference` names.
fn audition_revision(
    reference: &RevisionRef,
    writer: &ProjectWriter<'_>,
) -> Result<(RevisionNumber, Arc<CreativeSession>), ProtocolError> {
    let project = writer.project();
    let meta = crate::dispatcher::revision_meta(project.core.history_index(), reference)
        .map_err(|error| error.protocol_error())?;
    let session = project
        .core
        .revision(&project.storage, meta.number)
        .map_err(|error| command_error(error.to_string()))?;
    Ok((meta.number, session))
}

/// Returns `range` converted from `from_ppq` to `to_ppq`.
fn range_in(range: TickRange, from_ppq: u32, to_ppq: u32) -> Result<TickRange, ProtocolError> {
    let converted = TickRange {
        start_tick: riffra_core::rescale_tick_nearest(range.start_tick, from_ppq, to_ppq),
        end_tick: riffra_core::rescale_tick_nearest(range.end_tick, from_ppq, to_ppq),
    };
    if converted.end_tick <= converted.start_tick {
        return Err(invalid_audition(
            "the audition range must have a positive duration",
        ));
    }
    Ok(converted)
}

/// Returns `work` expressed at `ppq`, the PPQ of the auditioned revision.
fn audition_work(work: &WorkState, ppq: u32) -> WorkState {
    let mut work = work.clone();
    work.rescale_nearest(ppq);
    work
}

/// Whether the auditioned revision plays on the running graph. The VST3 devices
/// of both revisions must match exactly, so no plugin is loaded or reloaded for
/// the audition; differences between built-in instruments are ignored.
fn plays_live(head: &CreativeSession, selected: &CreativeSession) -> bool {
    vst3_devices(head) == vst3_devices(selected)
}

/// Maps every VST3 device of the song by its owner and device ID.
fn vst3_devices(
    session: &CreativeSession,
) -> BTreeMap<(EffectOwner, riffra_core::DeviceId), &Vst3Plugin> {
    let arrangement = &session.arrangement;
    let mut devices = BTreeMap::new();
    for track in &arrangement.tracks {
        let owner = EffectOwner::Track {
            id: track.id.clone(),
        };
        if let Some(instrument) = &track.instrument
            && let Some(plugin) = instrument.as_vst3()
        {
            devices.insert((owner.clone(), instrument.id.clone()), plugin);
        }
        for effect in &track.effects {
            if let Some(plugin) = effect.as_vst3() {
                devices.insert((owner.clone(), effect.id.clone()), plugin);
            }
        }
    }
    for bus in &arrangement.mixer.buses {
        let owner = EffectOwner::Bus { id: bus.id.clone() };
        for effect in &bus.effects {
            if let Some(plugin) = effect.as_vst3() {
                devices.insert((owner.clone(), effect.id.clone()), plugin);
            }
        }
    }
    for effect in &arrangement.mixer.master_effects {
        if let Some(plugin) = effect.as_vst3() {
            devices.insert((EffectOwner::Master, effect.id.clone()), plugin);
        }
    }
    devices
}

/// Names a refused audition request.
fn invalid_audition(message: impl Into<String>) -> ProtocolError {
    ProtocolError::new(ErrorCode::InvalidRequest, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_api::output::{ControlOutput, JobState};
    use riffra_control::{ControlRequest, RequestOrigin};
    use riffra_core::new_instance_id;
    use riffra_core::{EffectDevice, TimelineLoopRange, Track, TrackInstrument};
    use std::fs;
    use std::path::PathBuf;

    fn temp_root(label: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "riffra-audition-{label}-{}-{}",
            std::process::id(),
            new_instance_id()
        ));
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn host(root: &Path) -> Arc<HostState> {
        HostState::for_test(
            root,
            CreativeSession::new(1),
            riffra_engine::AudioSupervisor::offline("test"),
            false,
        )
    }

    fn audition(head: RevisionNumber) -> Audition {
        Audition {
            revision: head,
            range: TickRange {
                start_tick: 0,
                end_tick: 960,
            },
            head,
            session: Arc::new(CreativeSession::new(1)),
            mode: AuditionMode::Live,
            epoch: 1,
            job_id: None,
        }
    }

    fn session_with_built_in(preset: &str) -> CreativeSession {
        let mut session = CreativeSession::new(1);
        let mut track = Track::instrument("track:1".try_into().unwrap(), "Lead".into());
        track.instrument = Some(
            TrackInstrument::built_in(
                "device:1".try_into().unwrap(),
                "Built In".into(),
                preset.into(),
                "{}".into(),
            )
            .unwrap(),
        );
        session.arrangement.tracks.push(track);
        session
    }

    fn session_with_effect(parameter: f32) -> CreativeSession {
        let mut session = CreativeSession::new(1);
        let mut track = Track::audio("track:1".try_into().unwrap(), "Audio".into());
        let mut effect = EffectDevice::new(
            "device:1".try_into().unwrap(),
            "Effect".into(),
            "effect.vst3".into(),
        )
        .unwrap();
        effect.as_vst3_mut().unwrap().parameter_values = vec![parameter];
        track.effects.push(effect);
        session.arrangement.tracks.push(track);
        session
    }

    fn session_with_internal_effect(threshold_db: f64, bypassed: bool) -> CreativeSession {
        let mut session = CreativeSession::new(1);
        let mut track = Track::audio("track:1".try_into().unwrap(), "Audio".into());
        let mut effect = EffectDevice::internal(
            "device:1".try_into().unwrap(),
            "Compressor".into(),
            riffra_core::InternalEffect {
                effect_type: riffra_core::InternalEffectType::Compressor(
                    riffra_core::CompressorMode::Clean,
                ),
                params: BTreeMap::from([(
                    "threshold_db".to_owned(),
                    riffra_core::InternalParamValue::Number(threshold_db),
                )]),
            },
        )
        .unwrap();
        effect.bypassed = bypassed;
        track.effects.push(effect);
        session.arrangement.tracks.push(track);
        session
    }

    #[test]
    fn the_mode_follows_only_the_vst3_devices_of_both_revisions() {
        // Arrange
        let built_in = (
            session_with_built_in("preset-a"),
            session_with_built_in("preset-b"),
        );
        let vst3 = (session_with_effect(0.25), session_with_effect(0.75));
        let internal = (
            session_with_internal_effect(-18.0, false),
            session_with_internal_effect(-6.0, true),
        );
        let added = (
            CreativeSession::new(1),
            session_with_internal_effect(-18.0, false),
        );

        // Act / Assert
        assert!(plays_live(&built_in.0, &built_in.1));
        assert!(!plays_live(&vst3.0, &vst3.1));
        assert!(
            plays_live(&internal.0, &internal.1),
            "native parameters and bypass keep the running graph"
        );
        assert!(
            plays_live(&added.0, &added.1),
            "adding a native effect loads no VST3 device"
        );
    }

    #[test]
    fn an_audition_ends_when_it_is_stopped_another_revision_arrives_recording_starts_a_plugin_is_loaded_or_the_runtime_is_reprojected()
     {
        // Arrange
        let root = temp_root("endings");
        let state = host(&root);
        type Trigger = fn(&Arc<HostState>);
        let triggers: [(&str, Trigger); 6] = [
            ("stop", |state| state.end_audition()),
            ("another revision", |state| {
                let mut canonical = state.canonical().unwrap();
                canonical.history.head.number += 1;
                state.end_audition_for_revision(canonical.history.head.number);
            }),
            ("recording", |state| {
                let project_id = state.canonical().unwrap().project_id;
                let _ = state.dispatch_request(
                    ControlRequest::new(
                        "audition-record",
                        RequestOrigin::Agent,
                        "record.start",
                        serde_json::json!({}),
                    )
                    .with_expected_project_id(project_id),
                );
            }),
            ("a plugin edit", |state| {
                let project_id = state.canonical().unwrap().project_id;
                let _ = state.dispatch_request(
                    ControlRequest::new(
                        "audition-plugin",
                        RequestOrigin::Agent,
                        "effect.add",
                        serde_json::json!({
                            "owner": {"kind": "master"},
                            "pluginPath": "missing.vst3",
                        }),
                    )
                    .with_expected_project_id(project_id),
                );
            }),
            ("a runtime restart", |state| {
                let _ = state.reproject_after_audio_device_change();
            }),
            ("a projection retry", |state| {
                let project_id = state.canonical().unwrap().project_id;
                let _ = state.dispatch_request(
                    ControlRequest::new(
                        "audition-retry",
                        RequestOrigin::Agent,
                        "audio.projection.retry",
                        serde_json::json!({}),
                    )
                    .with_expected_project_id(project_id),
                );
            }),
        ];

        for (label, trigger) in triggers {
            state.install_audition(Some(audition(1)));
            assert_eq!(
                state.audition_status().state,
                AuditionState::Live,
                "{label}"
            );

            // Act
            trigger(&state);

            // Assert
            assert_eq!(
                state.audition_status().state,
                AuditionState::Idle,
                "{label}"
            );
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_work_state_change_keeps_the_audition() {
        // Arrange
        let root = temp_root("work");
        let state = host(&root);
        state.install_audition(Some(audition(1)));
        let mut canonical = state.canonical().unwrap();
        canonical.work.loop_range = TimelineLoopRange {
            enabled: true,
            start_tick: TimelineTick(480),
            end_tick: TimelineTick(720),
        };

        // Act
        state.end_audition_for_revision(canonical.history.head.number);

        // Assert
        assert_eq!(state.audition_status().state, AuditionState::Live);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_closing_project_ends_its_audition_and_drops_its_cache() {
        // Arrange
        let root = temp_root("closing");
        let state = host(&root);
        state.install_audition(Some(audition(1)));
        let cache = root.join("cache").join("audition").join("project-1");
        fs::create_dir_all(&cache).unwrap();
        fs::write(cache.join("1-0-960-cached.wav"), b"audio").unwrap();

        // Act
        state.end_audition_for_project("project-1");

        // Assert
        assert_eq!(state.audition_status().state, AuditionState::Idle);
        assert!(!cache.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn stopping_a_prepared_audition_cancels_its_render_job() {
        // Arrange
        let root = temp_root("preparing");
        let state = host(&root);
        let (job_id, _) = state.jobs.start(JobKind::Audition);
        state.install_audition(Some(Audition {
            mode: AuditionMode::Rendered,
            job_id: Some(job_id.clone()),
            ..audition(1)
        }));
        assert_eq!(
            state.audition_status().state,
            AuditionState::Preparing,
            "a rendered audition reports its preparation"
        );

        // Act
        state.end_audition();

        // Assert
        assert_eq!(state.audition_status(), AuditionStatus::default());
        assert_eq!(
            state.jobs.status(&job_id).unwrap().state,
            JobState::Cancelling
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn starting_the_head_revision_ends_the_audition() {
        // Arrange
        let root = temp_root("head");
        let state = host(&root);
        state.install_audition(Some(audition(1)));
        let project_id = state.canonical().unwrap().project_id;

        // Act
        let response = state.dispatch_request(
            ControlRequest::new(
                "audition-head",
                RequestOrigin::Agent,
                "audition.start",
                serde_json::json!({
                    "revision": "head",
                    "range": {"startTick": 0, "endTick": 960},
                }),
            )
            .with_expected_project_id(project_id),
        );

        // Assert
        assert!(response.ok);
        let status = match ControlOutput::try_from(response.result.unwrap()).unwrap() {
            ControlOutput::AuditionStatus(status) => status,
            output => panic!("audition.start must report its status, got {output:?}"),
        };
        assert_eq!(status, AuditionStatus::default());
        assert_eq!(state.audition_status(), AuditionStatus::default());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn audition_render_leaves_playback_loop_range_and_audition_unchanged() {
        // Arrange
        let root = temp_root("render-file");
        let state = HostState::for_test(
            &root,
            CreativeSession::new(1),
            riffra_engine::AudioSupervisor::offline("test"),
            true,
        );
        state.install_audition(Some(audition(1)));
        let canonical = state.canonical().unwrap();
        let project_id = canonical.project_id.clone();
        let status_before = state.audition_status();
        let runtime_before = state.runtime.status();

        // Act
        let response = state.dispatch_request(
            ControlRequest::new(
                "audition-render",
                RequestOrigin::Agent,
                "audition.render",
                serde_json::json!({"revision": "head"}),
            )
            .with_expected_project_id(project_id),
        );

        // Assert
        assert!(
            response.ok,
            "audition.render must run in Safe Mode: {response:?}"
        );
        let job_id = match ControlOutput::try_from(response.result.unwrap()).unwrap() {
            ControlOutput::Job(Some(BackgroundJobStatus::Audition { id, .. })) => id,
            output => panic!("audition.render must return an audition job, got {output:?}"),
        };
        assert_eq!(state.canonical().unwrap(), canonical);
        assert_eq!(state.audition_status(), status_before);
        assert_eq!(state.runtime.status(), runtime_before);
        assert_eq!(
            state.audition.lock().unwrap().as_ref().unwrap().epoch,
            1,
            "audition.render must not replace the running audition"
        );

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let finished = state.jobs.status(&job_id).is_some_and(|status| {
                matches!(
                    status.state,
                    JobState::Completed | JobState::Failed | JobState::Cancelled
                )
            });
            let released = state.audition_renders.lock().unwrap().is_empty();
            if finished && released {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the audition render job did not finish and release its registration"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_audition_render_in_progress_is_returned_for_the_same_file() {
        // Arrange
        let root = temp_root("render-reuse");
        let state = host(&root);
        let canonical = state.canonical().unwrap();
        let session = canonical.session.clone();
        let work = audition_work(&canonical.work, session.arrangement.timebase.ppq);
        let output = render::audition_output_path(
            &state.data_root,
            &canonical.project_id,
            canonical.history.head.number,
            render::AuditionExtent::EntireArrangement,
            &work,
        )
        .unwrap();
        let (existing, _) = state.jobs.start(JobKind::Audition);
        state
            .audition_renders
            .lock()
            .unwrap()
            .insert(output.clone(), existing.clone());

        // Act
        let response = state.dispatch_request(
            ControlRequest::new(
                "audition-render-again",
                RequestOrigin::Agent,
                "audition.render",
                serde_json::json!({"revision": "head"}),
            )
            .with_expected_project_id(canonical.project_id),
        );

        // Assert
        assert!(response.ok, "{response:?}");
        match ControlOutput::try_from(response.result.unwrap()).unwrap() {
            ControlOutput::Job(Some(BackgroundJobStatus::Audition { id, .. })) => {
                assert_eq!(id, existing);
            }
            output => panic!("audition.render must return an audition job, got {output:?}"),
        }
        assert_eq!(
            state.audition_renders.lock().unwrap().get(&output),
            Some(&existing)
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_head_tick_range_becomes_the_ticks_of_the_auditioned_revision() {
        // Arrange
        let range = TickRange {
            start_tick: 960,
            end_tick: 1_920,
        };

        // Act
        let converted = range_in(range, 960, 480).unwrap();

        // Assert
        assert_eq!(
            converted,
            TickRange {
                start_tick: 480,
                end_tick: 960
            }
        );
    }
}
