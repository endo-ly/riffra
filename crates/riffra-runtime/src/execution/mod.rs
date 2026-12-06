//! Typed execution projections shared by live playback and offline rendering.

mod contract;
mod project;
mod resolve;
mod rig;

pub(crate) use contract::*;
pub(crate) use project::{project, project_graph};
pub(crate) use resolve::{ResolvedResources, project_audition_audio, resolve};
pub(crate) use rig::project_rig;

use crate::api::output::ProjectionDiagnostics;
use crate::instrument::BuiltInInstrumentCatalog;
use riffra_core::{CreativeSession, WorkState};
use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ProjectedTimeline {
    pub(crate) snapshot: TimelineSnapshot,
    pub(crate) diagnostics: ProjectionDiagnostics,
}

/// Resolves external resources and projects one canonical session for live playback.
///
/// Plugins in `quarantined_plugin_paths` crashed this Runtime session's audio
/// engine and stay out of the graph until the application restarts.
pub(crate) fn project_session(
    data_root: &Path,
    catalog: &BuiltInInstrumentCatalog,
    project_id: &str,
    session: &CreativeSession,
    work: &WorkState,
    quarantined_plugin_paths: &[String],
) -> Result<ProjectedTimeline, String> {
    let mut resources = resolve(data_root, catalog, session)?;
    resources.quarantined_plugin_paths = quarantined_plugin_paths.to_vec();
    Ok(project(project_id, session, work, &resources))
}
