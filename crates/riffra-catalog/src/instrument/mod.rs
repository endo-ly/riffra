//! Runtime resolution for built-in and User Instruments.

mod builtin;
mod metadata;
mod user;

pub use builtin::BuiltInInstrumentCatalog;
pub use user::UserInstrumentManifest;
pub use user::{ResolvedUserInstrument, UserInstrumentStore, format_sonalloy_failure};

use riffra_core::InternalInstrumentResource;
use std::path::{Path, PathBuf};

/// Returns the definition file of an internal Instrument assigned to a Track.
///
/// # Errors
///
/// Returns an error when the catalog cannot resolve the built-in preset.
pub fn definition_path(
    resource: &InternalInstrumentResource,
    catalog: &BuiltInInstrumentCatalog,
    data_root: &Path,
) -> Result<PathBuf, String> {
    match resource {
        InternalInstrumentResource::BuiltInPreset { preset_id } => catalog
            .resolve(preset_id)
            .map(|definition| definition.definition_path.clone()),
        InternalInstrumentResource::UserSnapshot { snapshot_id, .. } => Ok(data_root
            .join(user::PROJECT_INSTRUMENTS_DIRECTORY)
            .join(snapshot_id)
            .join(user::DEFINITION_FILE_NAME)),
    }
}
