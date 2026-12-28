//! Files of cached instrument audio in one Project cache folder.
//!
//! An entry is a WAV named after its key and the frames it covers, with metadata of the same name.
//! The metadata is written first and removed last, so a WAV without it is damaged.

use riffra_core::FrameRange;
use riffra_host::{read_wav_metadata, replace_file, write_atomic};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
};

const KEY_LENGTH: usize = 64;
const WAV_SUFFIX: &str = ".wav";
const METADATA_SUFFIX: &str = ".meta.json";

/// Identity of one cache entry.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) struct EntryId {
    directory: PathBuf,
    stem: String,
}

impl EntryId {
    pub(super) fn new(directory: &Path, key: &str, range: FrameRange) -> Self {
        Self {
            directory: directory.to_owned(),
            stem: format!("{key}-{}-{}", range.start, range.end),
        }
    }

    pub(super) fn wav_path(&self) -> PathBuf {
        self.directory.join(format!("{}{WAV_SUFFIX}", self.stem))
    }

    fn metadata_path(&self) -> PathBuf {
        self.directory
            .join(format!("{}{METADATA_SUFFIX}", self.stem))
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct EntryMetadata {
    created_at_ms: u64,
    last_used_at_ms: u64,
}

/// Size and age of one entry, for the size limit.
pub(super) struct EntryUsage {
    pub(super) id: EntryId,
    pub(super) size: u64,
    pub(super) last_used_at_ms: u64,
}

/// A WAV being synthesized. Dropping it unpublished removes the file.
pub(super) struct StagedAudio {
    path: PathBuf,
    published: bool,
}

impl StagedAudio {
    /// Claims a temporary WAV path in the cache folder.
    ///
    /// # Errors
    /// Returns an error when the cache folder cannot be written.
    pub(super) fn create(directory: &Path) -> Result<Self, String> {
        fs::create_dir_all(directory).map_err(|error| {
            format!("track instrument cache folder could not be created: {error}")
        })?;
        let path = directory.join(format!(".tmp-{}.wav", riffra_core::new_instance_id()));
        fs::File::create_new(&path).map_err(|error| {
            format!("track instrument staging file could not be created: {error}")
        })?;
        Ok(Self {
            path,
            published: false,
        })
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    /// Frames the written audio covers when it starts at `start`.
    ///
    /// # Errors
    /// Returns an error when the audio cannot be read or has another sample rate.
    pub(super) fn range_from(&self, start: u64, sample_rate: u32) -> Result<FrameRange, String> {
        Ok(FrameRange {
            start,
            end: start + read_frames(&self.path, sample_rate)?,
        })
    }

    /// Moves the audio to the place of `id`.
    ///
    /// # Errors
    /// Returns an error when the metadata cannot be written or the audio cannot be moved.
    pub(super) fn publish(mut self, id: &EntryId, created_at_ms: u64) -> Result<(), String> {
        write_metadata(
            id,
            &EntryMetadata {
                created_at_ms,
                last_used_at_ms: created_at_ms,
            },
        )?;
        if let Err(error) = replace_file(&self.path, &id.wav_path()) {
            remove_files(id);
            return Err(format!(
                "cached instrument audio could not be published: {error}"
            ));
        }
        self.published = true;
        Ok(())
    }
}

impl Drop for StagedAudio {
    fn drop(&mut self) {
        if !self.published {
            remove_file(&self.path);
        }
    }
}

/// Lists the entries of one key with the frames they cover.
///
/// # Errors
/// Returns an error when the cache folder cannot be read.
pub(super) fn entries_for_key(
    directory: &Path,
    key: &str,
) -> Result<Vec<(EntryId, FrameRange)>, String> {
    Ok(file_names(directory)?
        .into_iter()
        .filter_map(|name| {
            let stem = name.strip_suffix(WAV_SUFFIX)?;
            let (start, end) = stem.strip_prefix(key)?.strip_prefix('-')?.split_once('-')?;
            let range = FrameRange {
                start: start.parse().ok()?,
                end: end.parse().ok()?,
            };
            Some((EntryId::new(directory, key, range), range))
        })
        .collect())
}

/// Checks one entry and marks it as used, returning when its audio was synthesized.
///
/// # Errors
/// Returns an error when the audio or its metadata is missing or damaged.
pub(super) fn open_entry(id: &EntryId, range: FrameRange, sample_rate: u32) -> Result<u64, String> {
    if read_frames(&id.wav_path(), sample_rate)? != range.end - range.start {
        return Err("cached instrument audio does not have the length its name states".into());
    }
    let mut metadata = read_metadata(&id.metadata_path())?;
    metadata.last_used_at_ms = riffra_core::now_ms();
    if let Err(error) = write_metadata(id, &metadata) {
        tracing::warn!(%error, "track instrument cache timestamp could not be written");
    }
    Ok(metadata.created_at_ms)
}

/// Lists every entry in a cache folder, whatever its key format.
///
/// # Errors
/// Returns an error when the cache folder cannot be inspected.
pub(super) fn usages(directory: &Path) -> Result<Vec<EntryUsage>, String> {
    let mut entries = HashMap::<String, EntryUsage>::new();
    for name in file_names(directory)? {
        let Some(stem) = name
            .strip_suffix(METADATA_SUFFIX)
            .or_else(|| name.strip_suffix(WAV_SUFFIX))
            .filter(|stem| starts_with_key(stem))
        else {
            continue;
        };
        let path = directory.join(&name);
        let size = match fs::metadata(&path) {
            Ok(metadata) => metadata.len(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(format!(
                    "track instrument cache entry could not be inspected: {error}"
                ));
            }
        };
        let entry = entries
            .entry(stem.to_owned())
            .or_insert_with(|| EntryUsage {
                id: EntryId {
                    directory: directory.to_owned(),
                    stem: stem.to_owned(),
                },
                size: 0,
                last_used_at_ms: 0,
            });
        entry.size = entry.size.saturating_add(size);
        if name.ends_with(METADATA_SUFFIX) {
            match read_metadata(&path) {
                Ok(metadata) => entry.last_used_at_ms = metadata.last_used_at_ms,
                Err(error) => {
                    tracing::warn!(%error, path = %path.display(), "track instrument cache entry has no usable timestamp");
                }
            }
        }
    }
    Ok(entries.into_values().collect())
}

/// Removes the files of one entry.
pub(super) fn remove_files(id: &EntryId) {
    remove_file(&id.wav_path());
    remove_file(&id.metadata_path());
}

fn remove_file(path: &Path) {
    if let Err(error) = fs::remove_file(path)
        && error.kind() != io::ErrorKind::NotFound
    {
        tracing::warn!(%error, path = %path.display(), "track instrument cache file could not be removed");
    }
}

fn file_names(directory: &Path) -> Result<Vec<String>, String> {
    let read_error =
        |error: io::Error| format!("track instrument cache folder could not be read: {error}");
    match fs::read_dir(directory) {
        Ok(entries) => entries
            .map(|entry| {
                entry
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .map_err(read_error)
            })
            .collect(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(read_error(error)),
    }
}

fn starts_with_key(stem: &str) -> bool {
    stem.split('-').next().is_some_and(|key| {
        key.len() == KEY_LENGTH && key.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

fn read_frames(path: &Path, sample_rate: u32) -> Result<u64, String> {
    let (actual_rate, frames) = read_wav_metadata(path)
        .map_err(|error| format!("cached instrument audio could not be read: {error}"))?;
    if actual_rate != sample_rate {
        return Err(format!(
            "cached instrument audio has sample rate {actual_rate} instead of {sample_rate}"
        ));
    }
    Ok(frames)
}

fn read_metadata(path: &Path) -> Result<EntryMetadata, String> {
    let bytes = fs::read(path)
        .map_err(|error| format!("cached instrument metadata could not be read: {error}"))?;
    serde_json::from_slice(&bytes)
        .map_err(|error| format!("cached instrument metadata is invalid: {error}"))
}

fn write_metadata(id: &EntryId, metadata: &EntryMetadata) -> Result<(), String> {
    let payload = serde_json::to_vec(metadata)
        .map_err(|error| format!("cached instrument metadata could not be encoded: {error}"))?;
    write_atomic(&id.metadata_path(), &payload)
        .map_err(|error| format!("cached instrument metadata could not be written: {error}"))
}
