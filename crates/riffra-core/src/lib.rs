//! Platform-independent production domain and application state for Riffra.
//!
//! This crate contains the canonical production models and the state shared by
//! desktop and headless application hosts. It deliberately contains no Tauri, WebView,
//! process-management, audio-device, or operating-system integration.

mod app;
pub mod application;
pub mod domain;
mod errors;
pub mod ports;
#[cfg(test)]
pub(crate) mod test_support;

pub use app::{AppCore, CanonicalSnapshot, CanonicalState, HistoryState, PreparedSession};
pub use domain::*;
pub use errors::{ApplicationError, DomainError, InputLocation};
pub use ports::{LoadedProject, PortError, ProjectStorage, ProjectionKey};

/// Returns the current Unix timestamp in milliseconds.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

/// Generates a new unique identifier.
pub fn new_instance_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

impl AppCore {
    /// Creates an application facade over the canonical Core state.
    pub fn application<'a, S: ProjectStorage + ?Sized>(
        &'a mut self,
        storage: &'a S,
        source: domain::revision::CommitSource,
    ) -> application::Application<'a, S> {
        application::Application::new(self, storage, source)
    }
}
