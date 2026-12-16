//! Shared adapters for Core Session operations and Host runtime services.
//!
//! The operations use two consistency policies:
//!
//! - Arrangement operations that change plugin topology prepare the proposed
//!   runtime graph before persisting the canonical Session. A failed candidate
//!   is rejected, and a persistence failure restores the previous graph. Other
//!   Arrangement operations commit first and submit a nonblocking projection.
//!
//! Core owns editing rules, canonical state, history, and conflict decisions.
//! This layer resolves files and plugins, invokes native services, delegates
//! production changes to Core, and compensates host resources when an external
//! operation fails.

mod devices;
mod recording;

pub use devices::*;
pub use recording::*;

use riffra_control::{ErrorCode, ProtocolError};
use riffra_core::ApplicationError;
use riffra_engine::NativeAudioError;

use std::path::Path;

use riffra_api::output::AudioStatus;
use riffra_catalog::plugins;
use riffra_core::{AssetId, AssetKind, AudioTakeVariant, MidiInputRoute};
use riffra_engine::RuntimeDriver;

pub(crate) use crate::session::context::{SessionContext, current_session};
pub use crate::session::transport::{prepare_arrangement_candidate, sync_arrangement_runtime};

pub(crate) fn undo(
    context: &mut SessionContext<'_>,
) -> Result<riffra_api::output::ArrangementMutationResult, AdapterError> {
    context
        .commit(|mut app| app.undo())
        .map(|(mutation, _)| mutation)
}
pub(crate) fn redo(
    context: &mut SessionContext<'_>,
) -> Result<riffra_api::output::ArrangementMutationResult, AdapterError> {
    context
        .commit(|mut app| app.redo())
        .map(|(mutation, _)| mutation)
}
pub(crate) fn restore(
    context: &mut SessionContext<'_>,
    revision: riffra_core::RevisionNumber,
) -> Result<riffra_api::output::ArrangementMutationResult, AdapterError> {
    context
        .commit(|mut app| app.restore(revision))
        .map(|(mutation, _)| mutation)
}

#[derive(Debug, thiserror::Error)]
pub enum AdapterError {
    #[error(
        "canonical state changed: expected sequence {expected_sequence}, current sequence {current_sequence}"
    )]
    Conflict {
        expected_sequence: u64,
        current_sequence: u64,
    },
    #[error("active project changed: expected {expected_project_id}, current {current_project_id}")]
    ProjectConflict {
        expected_project_id: String,
        current_project_id: String,
    },
    #[error("{0}")]
    RuntimeUnavailable(String),
    #[error("{0}")]
    Native(NativeAudioError),
    #[error("{0}")]
    CommandFailed(String),
}

impl AdapterError {
    /// Converts this feature-operation failure to the shared Control error.
    pub fn protocol_error(&self) -> ProtocolError {
        match self {
            Self::Conflict {
                expected_sequence,
                current_sequence,
            } => ProtocolError::conflict(*expected_sequence, *current_sequence),
            Self::ProjectConflict {
                expected_project_id,
                current_project_id,
            } => ProtocolError::project_conflict(expected_project_id, current_project_id),
            Self::RuntimeUnavailable(message) => {
                ProtocolError::new(ErrorCode::RuntimeUnavailable, message)
            }
            Self::Native(error) => crate::protocol::native_audio_error(error),
            Self::CommandFailed(message) => ProtocolError::new(ErrorCode::CommandFailed, message),
        }
    }

    pub fn command(message: impl Into<String>) -> Self {
        Self::CommandFailed(message.into())
    }

    pub fn runtime(message: impl Into<String>) -> Self {
        Self::RuntimeUnavailable(message.into())
    }
}

impl From<ApplicationError> for AdapterError {
    fn from(error: ApplicationError) -> Self {
        match error {
            ApplicationError::Conflict {
                expected_sequence,
                current_sequence,
            } => Self::Conflict {
                expected_sequence,
                current_sequence,
            },
            error => Self::CommandFailed(error.to_string()),
        }
    }
}

impl From<String> for AdapterError {
    fn from(error: String) -> Self {
        Self::CommandFailed(error)
    }
}

impl From<&str> for AdapterError {
    fn from(error: &str) -> Self {
        Self::CommandFailed(error.to_owned())
    }
}

impl From<NativeAudioError> for AdapterError {
    fn from(error: NativeAudioError) -> Self {
        Self::Native(error)
    }
}
