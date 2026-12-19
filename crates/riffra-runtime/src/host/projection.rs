//! Live Timeline projection assembly for one Host.

use super::HostState;
use riffra_core::{CreativeSession, WorkState};
use riffra_engine::execution::{ProjectedTimeline, project_session};

impl HostState {
    pub(crate) fn runtime_generation(&self) -> u64 {
        self.audio.query().runtime_generation()
    }

    pub(crate) fn sync_plugin_observations(&self) -> Result<(), String> {
        self.plugin_observations
            .sync_generation(self.runtime_generation())
            .map_err(|error| error.to_string())
    }

    pub(crate) fn project_live_session(
        &self,
        project_id: &str,
        session: &CreativeSession,
        work: &WorkState,
    ) -> Result<ProjectedTimeline, String> {
        let mut projection = project_session(
            &self.library_db,
            self.built_in_instruments.as_ref(),
            project_id,
            session,
            work,
            &self.audio.query().quarantined_plugin_paths(),
        )?;
        self.plugin_observations
            .inject_timeline_tokens(&mut projection, self.runtime_generation())
            .map_err(|error| error.to_string())?;
        Ok(projection)
    }
}
