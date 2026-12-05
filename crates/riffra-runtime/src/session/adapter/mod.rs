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

use std::path::Path;

use crate::RuntimeDriver;
use crate::api::output::AudioStatus;
use crate::asset;
use crate::plugins;
use riffra_core::{AssetId, AssetKind, AudioTakeVariant, MidiInputRoute};

pub(crate) use crate::session::context::{SessionContext, current_session};
pub use crate::session::error::AdapterError;
pub use crate::session::transport::{prepare_arrangement_candidate, sync_arrangement_runtime};

pub(crate) fn undo(
    context: &mut SessionContext<'_>,
) -> Result<crate::api::output::ArrangementMutationResult, AdapterError> {
    context
        .commit(|mut app| app.undo())
        .map(|(mutation, _)| mutation)
}
pub(crate) fn redo(
    context: &mut SessionContext<'_>,
) -> Result<crate::api::output::ArrangementMutationResult, AdapterError> {
    context
        .commit(|mut app| app.redo())
        .map(|(mutation, _)| mutation)
}
pub(crate) fn restore(
    context: &mut SessionContext<'_>,
    revision: riffra_core::RevisionNumber,
) -> Result<crate::api::output::ArrangementMutationResult, AdapterError> {
    context
        .commit(|mut app| app.restore(revision))
        .map(|(mutation, _)| mutation)
}
