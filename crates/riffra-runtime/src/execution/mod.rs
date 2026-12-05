//! Typed execution projections shared by live playback and offline rendering.

mod contract;
mod project;
mod resolve;
mod rig;

pub(crate) use contract::*;
pub(crate) use project::{project, project_graph};
pub(crate) use resolve::{ResolvedResources, resolve};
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
pub(crate) fn project_session(
    data_root: &Path,
    catalog: &BuiltInInstrumentCatalog,
    project_id: &str,
    session: &CreativeSession,
    work: &WorkState,
) -> Result<ProjectedTimeline, String> {
    let resources = resolve(data_root, catalog, session)?;
    Ok(project(project_id, session, work, &resources))
}
