use crate::session::adapter::AdapterError;
use riffra_api::output::{ArrangementMutationResult, ArrangementProjectionOutcome};
use riffra_catalog::instrument::BuiltInInstrumentCatalog;
use riffra_core::{AppCore, CreativeSession};
use riffra_engine::execution::project_session;
use riffra_engine::{AudioSupervisor, RuntimeDriver, RuntimeReconciler};
use riffra_host::ProjectFiles;
use riffra_host::open_project::{Committed, ProjectCell, ProjectWriter};
use std::path::Path;
use std::sync::Arc;

/// A storage that keeps nothing, for building a candidate that the Project's own
/// core commits afterwards.
pub(crate) struct ScratchStorage;

impl riffra_core::ports::ProjectStorage for ScratchStorage {
    fn write_revision(
        &self,
        _meta: &riffra_core::RevisionMeta,
        _session: &riffra_core::CreativeSession,
    ) -> Result<(), riffra_core::ports::PortError> {
        Ok(())
    }

    fn read_revision(
        &self,
        number: riffra_core::RevisionNumber,
    ) -> Result<riffra_core::CreativeSession, riffra_core::ports::PortError> {
        Err(riffra_core::ports::PortError::Storage(format!(
            "revision {number} is not stored"
        )))
    }

    fn write_history(
        &self,
        _index: &riffra_core::HistoryIndex,
    ) -> Result<(), riffra_core::ports::PortError> {
        Ok(())
    }

    fn write_work(
        &self,
        _work: &riffra_core::WorkState,
    ) -> Result<(), riffra_core::ports::PortError> {
        Ok(())
    }

    fn check_new_references(
        &self,
        _previous: &riffra_core::CreativeSession,
        _candidate: &riffra_core::CreativeSession,
    ) -> Result<(), riffra_core::ports::PortError> {
        Ok(())
    }
}

/// Dependencies and write ownership for a Session operation.
pub(crate) struct SessionContext<'a, D: RuntimeDriver = AudioSupervisor> {
    pub(crate) project: &'a ProjectCell,
    pub(crate) snapshot: riffra_core::CanonicalState,
    pub(crate) writer: Option<ProjectWriter<'a>>,
    pub(crate) source: riffra_core::CommitSource,
    pub(crate) audio: &'a AudioSupervisor,
    pub(crate) runtime: &'a RuntimeReconciler<D>,
    pub(crate) storage: ProjectFiles,
    pub(crate) data_root: &'a Path,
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

pub(crate) fn project_committed<D: RuntimeDriver>(
    canonical: riffra_core::CanonicalState,
    runtime: &RuntimeReconciler<D>,
    data_root: &Path,
    built_in_instruments: &BuiltInInstrumentCatalog,
    quarantined_plugin_paths: &[String],
    safe_mode: bool,
) -> ArrangementMutationResult {
    if safe_mode {
        return ArrangementMutationResult {
            canonical,
            projection: ArrangementProjectionOutcome::NotRequired,
            created_entity_ids: Default::default(),
        };
    }

    let key = riffra_core::ProjectionKey {
        sequence: canonical.sequence,
        session_revision: canonical.session.arrangement.revision,
    };
    let projected = match project_session(
        data_root,
        built_in_instruments,
        &canonical.project_id,
        &canonical.session,
        &canonical.work,
        quarantined_plugin_paths,
    ) {
        Ok(projected) => projected,
        Err(message) => {
            runtime.fail_projection(message.clone());
            return ArrangementMutationResult {
                canonical,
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
        canonical,
        projection,
        created_entity_ids: Default::default(),
    }
}
