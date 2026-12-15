use serde::{Deserialize, Serialize};
use std::fmt;
use thiserror::Error;

/// A production rule violation reported to callers as a structured error.
///
/// The display form is lower-case per repository convention.
#[derive(Clone, Debug, Eq, Error, PartialEq, Serialize, Deserialize)]
pub enum DomainError {
    /// An Asset identifier does not use the canonical UUIDv7 form.
    #[error("invalid asset id: {0}")]
    InvalidAssetId(String),
    /// An entity identifier is empty or contains a control character.
    #[error("invalid {kind} id: {reason}")]
    InvalidId { kind: String, reason: String },
    /// Provenance does not describe a valid source relationship.
    #[error("invalid provenance: {0}")]
    InvalidProvenance(String),
    /// A Timeline Clip violates a production invariant.
    #[error("invalid clip: {0}")]
    InvalidClip(String),
    /// A musical value cannot be represented by the project timebase.
    #[error("invalid musical value: {0}")]
    InvalidMusicalValue(String),
    #[error("invalid harmony: {0}")]
    InvalidHarmony(String),
    /// A named timeline range violates its structural invariants.
    #[error("invalid timeline region: {0}")]
    InvalidTimelineRegion(String),
    /// A production operation references a Track that is not registered.
    #[error("unknown track '{0}'")]
    UnknownTrack(String),
    /// A mixer operation references an unregistered channel.
    #[error("unknown mix bus '{0}'")]
    UnknownMixBus(String),
    /// A channel does not contain the requested device.
    #[error("unknown device '{device_id}'")]
    UnknownDevice {
        owner: crate::EffectOwner,
        device_id: String,
    },
    /// A channel cannot be removed while routing still references it.
    #[error("mix bus '{bus_id}' is referenced by {reference_ids:?}")]
    MixBusInUse {
        bus_id: String,
        reference_ids: Vec<String>,
    },
    /// Routing or channel controls violate a mixer invariant.
    #[error("invalid mixer: {0}")]
    InvalidMixer(String),
    /// Recording capture attempted a disallowed lifecycle transition.
    #[error("recording capture cannot transition from {from} to {to}")]
    InvalidRecordingTransition { from: String, to: String },
}

/// Failure returned by an application operation at the Core boundary.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ApplicationError {
    /// A long-running or preconditioned command was based on an old revision.
    #[error(
        "canonical state changed: expected sequence {expected_sequence}, current sequence {current_sequence}"
    )]
    Conflict {
        expected_sequence: u64,
        current_sequence: u64,
    },
    /// The requested production edit violates a domain rule.
    #[error("invalid command: {0}")]
    InvalidCommand(String),
    /// A bulk input element failed semantic validation.
    #[error("invalid input at {location}: {message}")]
    InvalidInput {
        location: InputLocation,
        message: String,
    },
    /// The canonical state could not be validated before the commit.
    #[error("invalid session: {0}")]
    InvalidSession(String),
    /// A persistence Port rejected the candidate state.
    #[error("storage operation failed: {0}")]
    Storage(String),
    /// A state lock was poisoned and the operation was not attempted.
    #[error("canonical state lock is poisoned")]
    StateLock,
    /// No history entry is available for the requested direction.
    #[error("history is empty")]
    HistoryEmpty,
}

/// A stable location within a bulk application input.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InputLocation {
    /// The input collection containing the invalid element.
    pub collection: String,
    /// The zero-based element index within the collection.
    pub index: usize,
    /// The field that failed validation, when it can be identified.
    pub field: Option<String>,
}

impl fmt::Display for InputLocation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "/{}/{}", self.collection, self.index)?;
        if let Some(field) = &self.field {
            write!(formatter, "/{field}")?;
        }
        Ok(())
    }
}

impl From<DomainError> for ApplicationError {
    fn from(error: DomainError) -> Self {
        Self::InvalidCommand(error.to_string())
    }
}
