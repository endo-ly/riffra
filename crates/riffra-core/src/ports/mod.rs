//! External capabilities required by Core application operations.

use crate::domain::revision::{HistoryIndex, RevisionMeta, RevisionNumber};
use crate::domain::session::CreativeSession;
use crate::domain::work::WorkState;

use thiserror::Error;

/// A failure returned by a host-provided Port.
#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum PortError {
    /// Durable state could not be written.
    #[error("storage operation failed: {0}")]
    Storage(String),
}

/// Durable storage for the revisions and work state of one Project.
pub trait ProjectStorage: Send + Sync {
    /// Writes one new immutable revision document.
    ///
    /// # Errors
    /// Returns [`PortError::Storage`] when the host cannot persist the revision.
    fn write_revision(
        &self,
        meta: &RevisionMeta,
        session: &CreativeSession,
    ) -> Result<(), PortError>;

    /// Reads one revision document that is on the line or is the score base.
    ///
    /// # Errors
    /// Returns [`PortError::Storage`] when the revision cannot be read.
    fn read_revision(&self, number: RevisionNumber) -> Result<CreativeSession, PortError>;

    /// Atomically replaces the history index; this is the persistence point of
    /// a revision.
    ///
    /// # Errors
    /// Returns [`PortError::Storage`] when the host cannot persist the index.
    fn write_history(&self, index: &HistoryIndex) -> Result<(), PortError>;

    /// Atomically replaces the work state.
    ///
    /// # Errors
    /// Returns [`PortError::Storage`] when the host cannot persist the state.
    fn write_work(&self, work: &WorkState) -> Result<(), PortError>;

    /// Rejects references that `candidate` adds to `previous` and that are not
    /// registered.
    ///
    /// # Errors
    /// Returns [`PortError::Storage`] naming the first unregistered reference.
    fn check_new_references(
        &self,
        previous: &CreativeSession,
        candidate: &CreativeSession,
    ) -> Result<(), PortError>;
}

/// A Project read from durable storage.
#[derive(Clone, Debug)]
pub struct LoadedProject {
    /// The history line and the score base.
    pub index: HistoryIndex,
    /// The song of the head revision.
    pub head: CreativeSession,
    /// The song of the score base revision, when the index names one.
    pub score_base: Option<CreativeSession>,
    /// The work state, at the head's PPQ.
    pub work: WorkState,
    /// Whether the newest history could not be read and an older one was used.
    pub recovered: bool,
}

/// Absolute ordering assigned by Core when canonical state is
/// committed. `session_revision` is retained for diagnostics and display, but
/// it is not an ordering key because restore/import may legitimately move it
/// backwards.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProjectionKey {
    /// Canonical commit sequence assigned by Core.
    pub sequence: u64,
    /// Arrangement revision included for runtime diagnostics.
    pub session_revision: u64,
}
