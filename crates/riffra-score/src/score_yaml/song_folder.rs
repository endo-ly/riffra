//! The song folder of a linked Project and the files a Score refers to.
//!
//! A person can change the Project in the Desktop while the Score holds the
//! rest, and an agent cannot write a plugin state or a recording itself. These
//! writes put such a file beside the linked Score document and report the
//! values the Score has to store for it.

use crate::score_yaml::export::{PluginStateWriteError, write_plugin_state_file};
use riffra_api::output::{ScoreAudioWritten, ScoreFileWritten};
use riffra_api::params::{ScoreWriteAudioParams, ScoreWritePluginStateParams};
use riffra_core::CreativeSession;
use riffra_host::LibraryDb;
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

/// Extension of a plugin state file.
const STATE_EXTENSION: &str = "json";

/// Extension of an audio file.
const AUDIO_EXTENSION: &str = "wav";

/// Writes the state of one device's plugin into the linked song folder.
///
/// The file has the form a Score reads for `state`, so the Score can name it
/// after the returned path.
///
/// # Errors
/// Returns an error when the Project is not linked to a Score, the path leaves
/// the song folder or has the wrong extension, the device hosts no plugin with
/// a catalog identifier, or the file cannot be written.
pub fn write_plugin_state(
    session: &CreativeSession,
    db: &LibraryDb,
    params: &ScoreWritePluginStateParams,
) -> Result<ScoreFileWritten, SongFileError> {
    let data_root = db.data_root();
    let file = song_file(session, &params.path, STATE_EXTENSION)?;
    let device = session
        .arrangement
        .device(&params.owner.effect_owner(), &params.device_id)?;
    let plugin = device.plugin().ok_or_else(|| SongFileError::NoPlugin {
        device_id: params.device_id.to_string(),
    })?;
    let entry = riffra_catalog::plugins::validated_entry_at_path(data_root, &plugin.path)
        .map_err(SongFileError::Catalog)?;
    write_plugin_state_file(plugin, &entry, &file.path).map_err(plugin_state_error)?;
    Ok(ScoreFileWritten {
        path: file.score_path,
    })
}

/// Copies one audio clip's material into the linked song folder.
///
/// The result reports where the clip sits in the Score and the real-time
/// values the Score has to store for it.
///
/// # Errors
/// Returns an error when the Project is not linked to a Score, the path leaves
/// the song folder or has the wrong extension, the clip or its material is
/// missing, or the file cannot be written.
pub fn write_audio(
    session: &CreativeSession,
    db: &LibraryDb,
    params: &ScoreWriteAudioParams,
) -> Result<ScoreAudioWritten, SongFileError> {
    let file = song_file(session, &params.path, AUDIO_EXTENSION)?;
    let clip = session
        .arrangement
        .audio_clips
        .iter()
        .find(|clip| clip.id == params.clip_id)
        .ok_or_else(|| SongFileError::Clip {
            clip_id: params.clip_id.to_string(),
        })?;
    let source = riffra_host::resolve_content_location(db, &clip.asset_id)
        .map_err(|error| {
            SongFileError::Read(format!(
                "the clip \"{}\" could not be resolved: {error}",
                clip.name
            ))
        })?
        .ok_or_else(|| {
            SongFileError::Read(format!(
                "the clip \"{}\" references a missing file",
                clip.name
            ))
        })?;
    let bytes = std::fs::read(&source).map_err(|error| {
        SongFileError::Read(format!(
            "the material of clip \"{}\" could not be read: {source}: {error}",
            clip.name
        ))
    })?;
    riffra_host::write_atomic(&file.path, &bytes).map_err(|error| {
        SongFileError::Write(format!(
            "the audio file could not be written: {}: {error}",
            file.path.display()
        ))
    })?;
    let rate = f64::from(clip.source_sample_rate);
    let seconds = |frames: u64| frames as f64 / rate;
    Ok(ScoreAudioWritten {
        path: file.score_path,
        at: crate::score_yaml::locate::position_of_tick(session, clip.start_tick.0)
            .map_err(|error| SongFileError::Read(error.to_string()))?,
        offset_seconds: seconds(clip.source_range.start),
        duration_seconds: seconds(clip.timeline_duration.frames),
        gain_db: clip.gain_db,
        fade_in_seconds: seconds(clip.fade_in.frames),
        fade_out_seconds: seconds(clip.fade_out.frames),
    })
}

/// Why a file could not be written into the song folder of a linked Score.
#[derive(Debug, thiserror::Error)]
pub enum SongFileError {
    /// The Project is not linked to a Score, so it has no song folder.
    #[error("the active Project is not linked to a Score file")]
    Unlinked,
    /// The path does not name a file of the song folder.
    #[error(
        "the Score path \"{path}\" must be relative to the song folder and end in `{extension}`"
    )]
    InvalidPath {
        path: String,
        extension: &'static str,
    },
    /// The channel and device the write names are not part of the Project.
    #[error(transparent)]
    Device(#[from] riffra_core::DomainError),
    /// The device hosts no VST3 plugin.
    #[error("the device \"{device_id}\" hosts no VST3 plugin")]
    NoPlugin { device_id: String },
    /// The catalog has no validated entry for the device's plugin.
    #[error("{0}")]
    Catalog(String),
    /// The catalog cannot name the plugin in a state file.
    #[error(
        "the plugin \"{plugin}\" has no stable identifier in the catalog, so its state cannot be stored"
    )]
    MissingIdentifier { plugin: String },
    /// The audio clip the write names is not part of the Project.
    #[error("audio clip \"{clip_id}\" is not registered")]
    Clip { clip_id: String },
    /// A file of the Project or its material cannot be read.
    #[error("{0}")]
    Read(String),
    /// A file cannot be written into the song folder.
    #[error("{0}")]
    Write(String),
}

impl SongFileError {
    /// Returns whether the write was refused before anything was read or
    /// written.
    pub fn is_refusal(&self) -> bool {
        !matches!(self, Self::Read(_) | Self::Write(_))
    }

    /// Returns the refusal kind reported under `details.kind`.
    pub fn kind(&self) -> Option<&'static str> {
        match self {
            Self::Unlinked => Some("scoreUnlinked"),
            Self::InvalidPath { .. } => Some("invalidScorePath"),
            Self::MissingIdentifier { .. } => Some("pluginIdentifierMissing"),
            _ => None,
        }
    }
}

/// One file of the song folder, by absolute and by Score path.
#[derive(Debug)]
struct SongFile {
    /// Absolute path to write.
    path: PathBuf,
    /// Path to write in the Score, relative to the song folder.
    score_path: String,
}

/// Resolves `path` as a file of the song folder holding `extension`.
fn song_file(
    session: &CreativeSession,
    path: &str,
    extension: &'static str,
) -> Result<SongFile, SongFileError> {
    let folder = song_folder(session)?;
    let mut relative = PathBuf::new();
    for component in Path::new(path).components() {
        match component {
            Component::CurDir => {}
            Component::Normal(name) => relative.push(name),
            _ => return Err(invalid_path(path, extension)),
        }
    }
    if relative.extension() != Some(OsStr::new(extension)) {
        return Err(invalid_path(path, extension));
    }
    let score_path = relative
        .components()
        .filter_map(|component| match component {
            Component::Normal(name) => Some(name.to_string_lossy()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/");
    Ok(SongFile {
        path: folder.join(&relative),
        score_path,
    })
}

/// Returns the folder holding the Score document of a linked Project.
fn song_folder(session: &CreativeSession) -> Result<PathBuf, SongFileError> {
    session
        .score_source
        .as_ref()
        .and_then(|source| source.path.as_deref())
        .and_then(|path| Path::new(path).parent())
        .map(Path::to_path_buf)
        .ok_or(SongFileError::Unlinked)
}

fn invalid_path(path: &str, extension: &'static str) -> SongFileError {
    SongFileError::InvalidPath {
        path: path.to_owned(),
        extension,
    }
}

/// Maps a plugin state file failure to the file the write needed.
fn plugin_state_error(error: PluginStateWriteError) -> SongFileError {
    match error {
        PluginStateWriteError::MissingIdentifier(plugin) => {
            SongFileError::MissingIdentifier { plugin }
        }
        PluginStateWriteError::Encode(error) => {
            SongFileError::Write(format!("plugin state could not be encoded: {error}"))
        }
        PluginStateWriteError::Write { path, error } => SongFileError::Write(format!(
            "plugin state could not be written to {path}: {error}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_core::ScoreSource;
    use std::collections::BTreeMap;

    fn linked_session(path: &str) -> CreativeSession {
        let mut session = CreativeSession::new(1);
        session.score_source = Some(ScoreSource {
            file_name: "score.yaml".into(),
            yaml: "meta: {title: Linked}".into(),
            path: Some(path.into()),
            bindings: BTreeMap::new(),
            production_inputs: BTreeMap::new(),
        });
        session
    }

    #[test]
    fn a_score_path_resolves_inside_the_song_folder() {
        // Arrange
        let session = linked_session("/songs/linked/score.yaml");

        // Act
        let state = song_file(&session, "./states/bass.json", STATE_EXTENSION).unwrap();
        let audio = song_file(&session, "audio/take-03.wav", AUDIO_EXTENSION).unwrap();

        // Assert
        assert_eq!(state.score_path, "states/bass.json");
        assert_eq!(
            state.path,
            Path::new("/songs/linked").join("states/bass.json")
        );
        assert_eq!(audio.score_path, "audio/take-03.wav");
    }

    #[test]
    fn a_score_path_outside_the_song_folder_is_refused() {
        // Arrange
        let session = linked_session("/songs/linked/score.yaml");

        // Act / Assert
        for (path, extension) in [
            ("../bass.json", STATE_EXTENSION),
            ("states/../../bass.json", STATE_EXTENSION),
            ("/songs/other/bass.json", STATE_EXTENSION),
            ("states/bass.yaml", STATE_EXTENSION),
            ("states/", STATE_EXTENSION),
            ("audio/take-03.json", AUDIO_EXTENSION),
        ] {
            let file = song_file(&session, path, extension);
            assert!(
                matches!(file, Err(SongFileError::InvalidPath { .. })),
                "path {path}"
            );
        }
    }

    #[test]
    fn a_score_file_without_a_linked_song_folder_is_refused() {
        // Arrange
        let session = CreativeSession::new(1);

        // Act
        let file = song_file(&session, "states/bass.json", STATE_EXTENSION);

        // Assert
        assert!(matches!(file, Err(SongFileError::Unlinked)));
    }
}
