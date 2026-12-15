//! Library read model: storage lives in `riffra-host`; this module adapts
//! catalog and instrument assembly to the stored rows.

pub(crate) mod instruments;

use riffra_catalog::output::PluginEntry;
use riffra_host::library::PluginRecord;
use std::path::Path;

pub use riffra_host::library::{
    recording_asset_id, related, relocate_recording, remove_recording_assets, search,
    sync_recordings, update_metadata,
};

/// Refreshes the derived Library read model after a canonical commit.
pub(crate) mod index {
    use riffra_core::{CreativeSession, WorkState};
    use std::path::Path;

    pub fn refresh(
        data_root: &Path,
        project_id: &str,
        session: &CreativeSession,
        work: &WorkState,
    ) {
        riffra_host::library::refresh(data_root, project_id, session, work);
    }
}

#[cfg(test)]
pub(crate) fn open(data_root: &Path) -> Result<rusqlite::Connection, String> {
    riffra_host::library::open_library(data_root)
}

/// Indexes the current plugin scan report.
pub fn sync_plugins(data_root: &Path, plugins: &[PluginEntry]) -> Result<(), String> {
    let records: Vec<PluginRecord> = plugins
        .iter()
        .map(|plugin| PluginRecord {
            id: plugin.id.clone(),
            name: plugin.name.clone(),
            path: plugin.path.clone(),
            vendor: plugin.vendor.clone(),
            version: plugin.version.clone(),
            modified_at_ms: plugin.modified_at_ms,
            stability: plugin.scan_state.as_str().to_owned(),
        })
        .collect();
    riffra_host::library::index_plugins(data_root, &records)
}
