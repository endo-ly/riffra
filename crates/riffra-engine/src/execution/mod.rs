//! Typed execution projections shared by live playback and offline rendering.

mod contract;
mod project;
mod resolve;
pub(crate) mod schema;

pub use contract::*;
pub(crate) use project::project;
pub use project::{project_graph, project_rig};
pub use resolve::{CachedInstrumentAudio, ResolvedResources, project_audition_audio, resolve};

use riffra_api::output::ProjectionDiagnostics;
use riffra_catalog::instrument::BuiltInInstrumentCatalog;
use riffra_core::{CreativeSession, WorkState};
use riffra_host::LibraryDb;

#[derive(Clone, Debug, PartialEq)]
pub struct ProjectedTimeline {
    pub snapshot: TimelineSnapshot,
    pub diagnostics: ProjectionDiagnostics,
}

/// Resolves external resources and projects one canonical session for live playback.
///
/// Plugins in `quarantined_plugin_paths` crashed this Runtime session's audio
/// engine and stay out of the graph until the application restarts.
pub fn project_session(
    db: &LibraryDb,
    catalog: &BuiltInInstrumentCatalog,
    project_id: &str,
    session: &CreativeSession,
    work: &WorkState,
    quarantined_plugin_paths: &[String],
) -> Result<ProjectedTimeline, String> {
    let mut resources = resolve(db, catalog, session)?;
    resources.quarantined_plugin_paths = quarantined_plugin_paths.to_vec();
    project(project_id, session, work, &resources)
}
