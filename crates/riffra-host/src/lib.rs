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
mod file_stamp;
mod latest_worker;
pub mod library;
mod library_db;
mod midi_file;
pub mod open_project;
mod process;
mod project;
mod project_files;
mod project_store;
pub mod recording;
mod rig_store;
pub mod runtime_state;

pub use asset::{
    discard_output_registration, discard_staged_audio_import, import_midi_asset, import_midi_bytes,
    load, register, register_derived, registered_render_asset_count, relocate_content_location,
    remove_render_assets, render_asset_dependents, render_asset_location_owners,
    resolve_content_location, resolve_content_locations, stage_audio_import, update_metadata,
};
pub use atomic_io::{rename_without_replace, replace_file, write_atomic};
pub use audio_file::{WavMetadata, parse_wav, read_wav_metadata, read_wav_structure};
pub use blob_store::sha256_hex;
pub use data_root::DataRootLease;
pub use file_stamp::FileStamp;
pub(crate) use latest_worker::LatestWorker;
pub use library_db::LibraryDb;
pub use midi_file::{encode_smf, parse_smf};
pub use process::spawn_managed_sidecar;
pub use project::{ProjectExport, export as export_project, import as import_project};
pub use project_files::{ProjectFiles, ProjectLoadError};
pub(crate) use project_store::validate_project_id;
pub use project_store::{ProjectInitialization, ProjectStore, ProjectSummary};
pub use rig_store::RigStore;

#[cfg(test)]
mod test_support {
    use riffra_core::{ClipId, DeviceId, TrackId};

    pub(crate) fn track_id(value: &str) -> TrackId {
        TrackId::new(value).unwrap()
    }

    pub(crate) fn clip_id(value: &str) -> ClipId {
        ClipId::new(value).unwrap()
    }

    pub(crate) fn device_id(value: &str) -> DeviceId {
        DeviceId::new(value).unwrap()
    }

    pub(crate) fn open_library_db(data_root: &std::path::Path) -> crate::LibraryDb {
        crate::LibraryDb::open(data_root).unwrap()
    }
}
