//! Shared operating-system host infrastructure for Riffra.
//!
//! This crate owns durable production data and file-format boundaries used by
//! both the Desktop and standalone CLI hosts. It deliberately contains no
//! Tauri, WebView, audio-runtime, or plugin-lifecycle code.

mod asset;
mod atomic_io;
mod audio_file;
mod blob_store;
mod data_root;
mod midi_file;
mod project;
mod project_files;
mod project_store;
mod rig_store;
#[cfg(test)]
mod test_support;

pub use asset::{
    discard_output_registration, discard_staged_audio_import, ensure_assets_schema,
    import_midi_asset, import_midi_bytes, library_schema_is_current, load,
    mark_library_schema_current, register, register_derived, registered_render_asset_count,
    relocate_content_location, remove_render_assets, render_asset_dependents,
    render_asset_location_owners, resolve_audio_path, resolve_content_location,
    resolve_content_locations, stage_audio_import, update_metadata,
};
pub use atomic_io::{now_ms, replace_file, write_atomic};
pub use audio_file::{WavMetadata, parse_wav, read_wav_metadata, read_wav_structure};
pub use data_root::DataRootLease;
pub use midi_file::{encode_smf, parse_smf};
pub use project::{ProjectExport, export as export_project, import as import_project};
pub use project_files::{ProjectFiles, ProjectLoadError};
pub use project_store::{
    ProjectInitialization, ProjectStore, ProjectSummary, WorkspaceState, validate_project_id,
};
pub use rig_store::RigStore;
