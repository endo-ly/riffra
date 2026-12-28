//! Score YAML interchange.
//!
//! [`import`] reads a Score document into canonical production state;
//! [`export`] writes canonical production state as a Score song folder.

pub mod export;
pub mod import;
pub mod inputs;

pub mod locate;
mod parameters;
mod plugin_source;
pub mod song_folder;
