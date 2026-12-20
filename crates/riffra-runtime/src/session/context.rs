use crate::host::HostState;
use crate::host::observations::PluginObservations;
use crate::session::adapter::AdapterError;
use riffra_api::output::{ArrangementMutationResult, ArrangementProjectionOutcome};
use riffra_catalog::instrument::BuiltInInstrumentCatalog;
use riffra_core::{AppCore, CreativeSession};
use riffra_engine::{AudioSupervisor, RuntimeDriver, RuntimeReconciler};
use riffra_host::LibraryDb;
use riffra_host::ProjectFiles;
use riffra_host::open_project::{Committed, ProjectCell, ProjectWriter};
use std::path::Path;
use std::sync::Arc;

/// Dependencies and write ownership for a Session operation.
pub(crate) struct SessionContext<'a, D: RuntimeDriver = AudioSupervisor> {
    pub(crate) project: &'a ProjectCell,
    pub(crate) snapshot: riffra_core::CanonicalState,
    pub(crate) writer: Option<ProjectWriter<'a>>,
    pub(crate) source: riffra_core::CommitSource,
    pub(crate) audio: &'a AudioSupervisor,
    pub(crate) runtime: &'a RuntimeReconciler<D>,
    pub(crate) plugin_observations: Arc<PluginObservations>,
    pub(crate) storage: ProjectFiles,
    pub(crate) data_root: &'a Path,
    pub(crate) library_db: LibraryDb,
    pub(crate) built_in_instruments: &'a BuiltInInstrumentCatalog,
    pub(crate) safe_mode: bool,
    pub(crate) publish: &'a dyn Fn(&ProjectWriter<'_>, Committed<()>) -> ArrangementMutationResult,
}

impl<'a, D: RuntimeDriver> SessionContext<'a, D> {
    pub(crate) fn prepare_core(&self) -> AppCore {
        let canonical = &self.snapshot;
        AppCore::detached(
            canonical.project_id.clone(),
            canonical.session.clone(),
            canonical.work.clone(),
            canonical.sequence,
        )
    }

    pub(crate) fn commit<T>(
        &mut self,
        edit: impl FnOnce(
            riffra_core::application::Application<'_, ProjectFiles>,
        ) -> Result<T, riffra_core::ApplicationError>,
    ) -> Result<(ArrangementMutationResult, T), AdapterError> {
        let mut owned;
        let writer = if let Some(writer) = self.writer.as_mut() {
            writer
        } else {
            owned = self.project.write(self.source.clone());
            self.validate_snapshot(&owned.project().core.canonical_state())?;
            &mut owned
        };
        let committed = writer.commit(edit)?;
        let value = committed.value;
        let mutation = (self.publish)(
            writer,
            Committed {
                snapshot: committed.snapshot,
                value: (),
                previous_session: committed.previous_session,
            },
        );
        Ok((mutation, value))
    }

    /// Re-acquires the canonical write lock and verifies the context snapshot
    /// against the live canonical state after a lock-free stage such as a
    /// device projection wait. Holding the lock from here through `commit`
    /// serializes the native change, its recorded state, and the canonical
    /// commit against concurrent canonical writers.
    pub(crate) fn reacquire_writer(&mut self) -> Result<&mut ProjectWriter<'a>, AdapterError> {
        if self.writer.is_none() {
            let owned = self.project.write(self.source.clone());
            self.validate_snapshot(&owned.project().core.canonical_state())?;
            self.writer = Some(owned);
        }
        self.writer
            .as_mut()
            .ok_or_else(|| AdapterError::command("project writer is unavailable"))
    }

    fn validate_snapshot(&self, current: &riffra_core::CanonicalState) -> Result<(), AdapterError> {
        let expected = &self.snapshot;
        if current.project_id != expected.project_id {
            return Err(AdapterError::ProjectConflict {
                expected_project_id: expected.project_id.clone(),
                current_project_id: current.project_id.clone(),
            });
        }
        if current.sequence != expected.sequence {
            return Err(AdapterError::Conflict {
                expected_sequence: expected.sequence,
                current_sequence: current.sequence,
            });
        }
        Ok(())
    }

    /// Commits an edit, releases the Project writer, and waits for the
    /// committed projection to become active.
    pub(crate) fn commit_and_wait_projection<T>(
        &mut self,
        edit: impl FnOnce(
            riffra_core::application::Application<'_, ProjectFiles>,
        ) -> Result<T, riffra_core::ApplicationError>,
    ) -> Result<(ArrangementMutationResult, T), AdapterError> {
        let (mutation, value) = self.commit(edit)?;
        self.release_writer_and_wait_projection(&mutation)?;
        Ok((mutation, value))
    }

    pub(crate) fn release_writer_and_wait_projection(
        &mut self,
        mutation: &ArrangementMutationResult,
    ) -> Result<(), AdapterError> {
        self.release_writer_and_wait_key(
            mutation.canonical.sequence,
            mutation.canonical.session.arrangement.revision,
        )
    }

    pub(crate) fn release_writer_and_wait_current(&mut self) -> Result<(), AdapterError> {
        let sequence = self.snapshot.sequence;
        let session_revision = self.snapshot.session.arrangement.revision;
        self.release_writer_and_wait_key(sequence, session_revision)
    }

    fn release_writer_and_wait_key(
        &mut self,
        sequence: u64,
        session_revision: u64,
    ) -> Result<(), AdapterError> {
        self.release_writer();
        wait_for_projection_key(self.runtime, sequence, session_revision)
            .map_err(|error| AdapterError::CommandFailed(error.to_string()))
    }

    pub(crate) fn project_proposed_session(
        &self,
        project_id: &str,
        session: &CreativeSession,
        work: &riffra_core::WorkState,
    ) -> Result<riffra_engine::execution::ProjectedTimeline, String> {
        crate::host::projection::project_proposed_session(
            &self.library_db,
            self.built_in_instruments,
            self.audio,
            project_id,
            session,
            work,
        )
    }

    pub(crate) fn project_live_session(
        &self,
        project_id: &str,
        session: &CreativeSession,
        work: &riffra_core::WorkState,
    ) -> Result<riffra_engine::execution::ProjectedTimeline, String> {
        crate::host::projection::project_live_session(
            &self.library_db,
            self.built_in_instruments,
            self.audio,
            self.plugin_observations.as_ref(),
            project_id,
            session,
            work,
        )
    }

    pub(crate) fn reset_plugin_observations(&self) -> Result<(), AdapterError> {
        let generation = self.audio.query().runtime_generation();
        self.plugin_observations
            .reset_timeline(generation)
            .map_err(|error| AdapterError::command(error.to_string()))
    }

    /// Drops the borrowed write lock held for a mutation whose canonical
    /// commit already succeeded, so later stages (runtime waits) do not keep
    /// other canonical readers waiting.
    pub(crate) fn release_writer(&mut self) {
        self.writer = None;
    }
}

pub(crate) fn current_session<D: RuntimeDriver>(
    context: &SessionContext<'_, D>,
) -> Result<CreativeSession, String> {
    Ok(context.snapshot.session.clone())
}

pub(crate) fn wait_for_projection_key<D: RuntimeDriver>(
    runtime: &RuntimeReconciler<D>,
    sequence: u64,
    session_revision: u64,
) -> Result<(), riffra_engine::RuntimeError> {
    match runtime.wait_for_native_projection(riffra_core::ProjectionKey {
        sequence,
        session_revision,
    })? {
        riffra_engine::runtime::ProjectionWait::Ready
        | riffra_engine::runtime::ProjectionWait::Missing => Ok(()),
    }
}

pub(crate) fn project_committed(
    canonical: riffra_core::CanonicalState,
    state: &HostState,
) -> ArrangementMutationResult {
    let runtime = state.runtime.as_ref();
    if state.safe_mode {
        return ArrangementMutationResult {
            canonical: crate::client_state::canonical_state(&canonical),
            projection: ArrangementProjectionOutcome::NotRequired,
            created_entity_ids: Default::default(),
        };
    }

    let key = riffra_core::ProjectionKey {
        sequence: canonical.sequence,
        session_revision: canonical.session.arrangement.revision,
    };
    let projected =
        state.project_live_session(&canonical.project_id, &canonical.session, &canonical.work);
    let projected = match projected {
        Ok(projected) => projected,
        Err(message) => {
            runtime.fail_projection(message.clone());
            return ArrangementMutationResult {
                canonical: crate::client_state::canonical_state(&canonical),
                projection: ArrangementProjectionOutcome::Failed { message },
                created_entity_ids: Default::default(),
            };
        }
    };
    let outcome = runtime.project_canonical(Arc::new(projected), key);
    let projection = match outcome {
        riffra_engine::runtime::CanonicalProjectionOutcome::Adopted => {
            ArrangementProjectionOutcome::NotRequired
        }
        riffra_engine::runtime::CanonicalProjectionOutcome::Queued => {
            ArrangementProjectionOutcome::Queued
        }
        riffra_engine::runtime::CanonicalProjectionOutcome::Failed { status } => {
            let status = *status;
            let message = if status.active_projection_sequence.is_some() {
                "Audio preparation failed. The previous playback state remains available."
            } else {
                "Audio preparation failed. Retry to prepare audio."
            };
            ArrangementProjectionOutcome::Failed {
                message: message.into(),
            }
        }
    };
    ArrangementMutationResult {
        canonical: crate::client_state::canonical_state(&canonical),
        projection,
        created_entity_ids: Default::default(),
    }
}
