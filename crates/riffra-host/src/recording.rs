//! Durable recording captures: manifests, media files, and take assets.

use crate::asset;
use riffra_core::{AssetId, DomainError, RecordingSessionId, TrackId};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::Write,
    path::{Component, Path, PathBuf},
};
use ts_rs::TS;

/// UI read model assembled from the capture manifest and canonical Assets.
///
/// This type is never used as the persistent recording domain. The path fields
/// are resolved/display-oriented data for Recovery; completed captures use
/// their Asset IDs as the authoritative identity.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RecordingAsset {
    pub id: String,
    pub name: String,
    pub path: String,
    pub state: String,
    pub error: Option<String>,
    pub started_at: Option<String>,
    pub updated_at: Option<String>,
    pub raw_file: Option<String>,
    pub processed_file: Option<String>,
    pub raw_path: Option<String>,
    pub processed_path: Option<String>,
    pub raw_asset_id: Option<AssetId>,
    pub processed_asset_id: Option<AssetId>,
    pub midi_asset_id: Option<AssetId>,
    pub capture: Option<RecordingCapture>,
    pub midi_file: Option<String>,
    pub sample_rate: Option<u32>,
    pub samples_written: u64,
    pub dropped_midi_events: u64,
    pub dropped_blocks: u64,
    pub missing_samples: u64,
    pub dropout_start_sample: Option<u64>,
    pub dropout_end_sample: Option<u64>,
    pub raw_attempted_samples: u64,
    pub processed_attempted_samples: u64,
    pub raw_dropped_blocks: u64,
    pub processed_dropped_blocks: u64,
    pub raw_missing_samples: u64,
    pub processed_missing_samples: u64,
    pub raw_dropout_start_sample: Option<u64>,
    pub raw_dropout_end_sample: Option<u64>,
    pub processed_dropout_start_sample: Option<u64>,
    pub processed_dropout_end_sample: Option<u64>,
    pub recovery_status: String,
    /// Why a track retained its raw take without a processed variant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub processed_unavailable_reason: Option<String>,
}

/// The status of a [`RecordingCapture`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
pub enum RecordingCaptureStatus {
    Recording,
    Completing,
    Completed,
    Recoverable,
    Failed,
}

/// Dropout/drop diagnostics captured during recording.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DropoutInformation {
    #[serde(default)]
    pub samples_written: u64,
    #[serde(default)]
    pub dropped_midi_events: u64,
    #[serde(default)]
    pub dropped_blocks: u64,
    #[serde(default)]
    pub missing_samples: u64,
    #[serde(default)]
    pub dropout_start_sample: Option<u64>,
    #[serde(default)]
    pub dropout_end_sample: Option<u64>,
    #[serde(default)]
    pub raw_attempted_samples: u64,
    #[serde(default)]
    pub processed_attempted_samples: u64,
    #[serde(default)]
    pub raw_dropped_blocks: u64,
    #[serde(default)]
    pub processed_dropped_blocks: u64,
    #[serde(default)]
    pub raw_missing_samples: u64,
    #[serde(default)]
    pub processed_missing_samples: u64,
    #[serde(default)]
    pub raw_dropout_start_sample: Option<u64>,
    #[serde(default)]
    pub raw_dropout_end_sample: Option<u64>,
    #[serde(default)]
    pub processed_dropout_start_sample: Option<u64>,
    #[serde(default)]
    pub processed_dropout_end_sample: Option<u64>,
}

/// One recording event and the assets it produced.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RecordingCapture {
    pub capture_id: String,
    pub session_id: String,
    pub status: RecordingCaptureStatus,
    pub started_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub completed_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sample_rate: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub input_device: Option<String>,
    pub audio_driver: Option<String>,
    pub input_channel: Option<u32>,
    pub input_channel_name: Option<String>,
    pub buffer_size: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub master_db: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub count_in_beats: Option<u8>,
    #[serde(default)]
    #[ts(type = "number")]
    pub timeline_start_tick: u64,
    #[serde(default)]
    pub armed_track_ids: Vec<TrackId>,
    #[serde(default)]
    pub loop_recording: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub recording_session_id: Option<RecordingSessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub raw_audio_asset_id: Option<AssetId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub processed_audio_asset_id: Option<AssetId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub midi_asset_id: Option<AssetId>,
    #[serde(default)]
    pub dropout_information: DropoutInformation,
}

impl RecordingCaptureStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Recording => "recording",
            Self::Completing => "completing",
            Self::Completed => "completed",
            Self::Recoverable => "recoverable",
            Self::Failed => "failed",
        }
    }
}

/// Normalizes a capture sample rate to the nearest whole hertz.
///
/// Returns `None` for non-finite, non-positive, or out-of-range rates.
pub fn normalize_sample_rate(rate: f64) -> Option<u32> {
    if !rate.is_finite() || rate <= 0.0 || rate > f64::from(u32::MAX) {
        return None;
    }
    let rounded = rate.round();
    if !(1.0..=f64::from(u32::MAX)).contains(&rounded) {
        return None;
    }
    Some(rounded as u32)
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct RecordingManifest {
    state: Option<String>,
    started_at: Option<String>,
    updated_at: Option<String>,
    raw_file: Option<String>,
    processed_file: Option<String>,
    sample_rate: Option<f64>,
    samples_written: Option<u64>,
    dropped_midi_events: Option<u64>,
    dropped_blocks: Option<u64>,
    missing_samples: Option<u64>,
    dropout_start_sample: Option<u64>,
    dropout_end_sample: Option<u64>,
    raw_attempted_samples: Option<u64>,
    processed_attempted_samples: Option<u64>,
    raw_dropped_blocks: Option<u64>,
    processed_dropped_blocks: Option<u64>,
    raw_missing_samples: Option<u64>,
    processed_missing_samples: Option<u64>,
    raw_dropout_start_sample: Option<u64>,
    raw_dropout_end_sample: Option<u64>,
    processed_dropout_start_sample: Option<u64>,
    processed_dropout_end_sample: Option<u64>,
    recovery_status: Option<String>,
    finalization_error: Option<String>,
    #[serde(default)]
    tracks: Option<Vec<RecordingTrackManifest>>,
    #[serde(default)]
    capture: Option<RecordingCapture>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct RecordingTrackManifest {
    raw_file: Option<String>,
    processed_file: Option<String>,
    midi_file: Option<String>,
    processed_unavailable_reason: Option<String>,
}

/// Returns the canonical product references held by a `RecordingCapture`.
///
/// A manifest without a nested capture carries no product references and is
/// treated as an invalid current-format document; its fields are not promoted
/// into the normal Asset flow.
fn canonical_asset_ids(
    manifest: &RecordingManifest,
) -> (Option<AssetId>, Option<AssetId>, Option<AssetId>) {
    if let Some(capture) = manifest.capture.as_ref() {
        return (
            capture.raw_audio_asset_id.clone(),
            capture.processed_audio_asset_id.clone(),
            capture.midi_asset_id.clone(),
        );
    }
    (None, None, None)
}

fn current_state(manifest: &RecordingManifest) -> String {
    manifest
        .capture
        .as_ref()
        .map(|capture| capture.status.as_str().to_owned())
        .unwrap_or_else(|| "invalid".into())
}

fn current_sample_rate(manifest: &RecordingManifest) -> Option<u32> {
    manifest
        .capture
        .as_ref()
        .and_then(|capture| capture.sample_rate)
}

fn current_dropout_information(manifest: &RecordingManifest) -> DropoutInformation {
    let Some(capture) = manifest.capture.as_ref() else {
        return DropoutInformation::default();
    };
    capture.dropout_information.clone()
}

fn canonical_asset_location(data_root: &Path, id: &AssetId, label: &str) -> Result<String, String> {
    asset::load(data_root, id)?
        .map(|asset| asset.content_location)
        .ok_or_else(|| format!("Completed recording references an unknown {label} Asset {id}."))
}

fn validate_completed_capture_assets(
    data_root: &Path,
    raw_asset_id: Option<&AssetId>,
    processed_asset_id: Option<&AssetId>,
    midi_asset_id: Option<&AssetId>,
    processed_unavailable: bool,
) -> Result<(), String> {
    if raw_asset_id.is_none() && processed_asset_id.is_none() {
        let midi_asset_id = midi_asset_id.ok_or_else(|| {
            "Completed recording has no canonical Audio or MIDI Asset ID.".to_string()
        })?;
        let _ = canonical_asset_location(data_root, midi_asset_id, "MIDI")?;
        return Ok(());
    }
    let raw_asset_id = raw_asset_id
        .ok_or_else(|| "Completed recording has no canonical raw audio Asset ID.".to_string())?;
    let _ = canonical_asset_location(data_root, raw_asset_id, "raw audio")?;
    if let Some(processed_asset_id) = processed_asset_id {
        let _ = canonical_asset_location(data_root, processed_asset_id, "processed audio")?;
    } else if !processed_unavailable {
        return Err("Completed recording has no canonical processed audio Asset ID.".into());
    }
    if let Some(midi_asset_id) = midi_asset_id {
        let _ = canonical_asset_location(data_root, midi_asset_id, "MIDI")?;
    }
    Ok(())
}

fn processed_unavailable_reason(manifest: &RecordingManifest) -> Option<String> {
    let reasons = manifest
        .tracks
        .as_ref()?
        .iter()
        .filter_map(|track| track.processed_unavailable_reason.as_deref())
        .filter(|reason| !reason.trim().is_empty())
        .collect::<Vec<_>>()
        .join("; ");
    (!reasons.is_empty()).then_some(reasons)
}

/// A process interruption can leave the native writer's partial WAVs and a
/// manifest whose state is still `recording`. Treat that take as recoverable
/// when it is indexed, and derive the number of complete frames from the WAV
/// bytes instead of exposing a misleading zero-sample recording.
fn recover_interrupted_manifest(directory: &Path, manifest: &mut RecordingManifest) -> bool {
    if manifest.state.as_deref() != Some("recording") {
        return false;
    }
    let Some(raw_file) = manifest.raw_file.as_deref() else {
        return false;
    };
    let raw_path = directory.join(raw_file);
    let Ok(bytes) = fs::read(&raw_path) else {
        return false;
    };
    let Some(samples) = partial_wav_samples(&bytes) else {
        return false;
    };
    let mut capture = manifest.capture.take().unwrap_or_else(|| {
        RecordingCapture::start(
            format!("capture:{}", directory.to_string_lossy()),
            "unknown",
            riffra_core::now_ms(),
        )
    });
    if capture.status == RecordingCaptureStatus::Recording {
        let _ = capture.transition(RecordingCaptureStatus::Recoverable, riffra_core::now_ms());
    }
    if capture.sample_rate.is_none() {
        capture.sample_rate = manifest.sample_rate.and_then(normalize_sample_rate);
    }
    capture.dropout_information.samples_written = samples;
    manifest.capture = Some(capture);
    manifest.state = Some("recoverable".into());
    manifest.samples_written = Some(samples);
    manifest.recovery_status = Some("partial".into());
    true
}

fn persist_manifest<T: Serialize>(path: &Path, manifest: &T) -> std::io::Result<()> {
    let temporary = path.with_file_name(format!(".manifest-recovery-{}.tmp", std::process::id()));
    let payload = serde_json::to_vec_pretty(manifest)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    {
        let mut file = File::create(&temporary)?;
        file.write_all(&payload)?;
        file.sync_all()?;
    }
    if let Err(error) = fs::rename(&temporary, path) {
        if path.exists() {
            fs::remove_file(path)?;
            fs::rename(&temporary, path)?;
        } else {
            return Err(error);
        }
    }
    Ok(())
}

fn update_manifest_document(
    path: &Path,
    update: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let payload = fs::read(path)?;
    let mut manifest = serde_json::from_slice::<serde_json::Value>(&payload)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    let object = manifest.as_object_mut().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Recording manifest must be an object.",
        )
    })?;
    update(object)?;
    persist_manifest(path, &manifest)
}

fn partial_wav_samples(bytes: &[u8]) -> Option<u64> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut cursor = 12_usize;
    let mut channels = None;
    let mut bits_per_sample = None;
    while cursor.checked_add(8)? <= bytes.len() {
        let id = &bytes[cursor..cursor + 4];
        let size = u32::from_le_bytes(bytes[cursor + 4..cursor + 8].try_into().ok()?) as usize;
        let start = cursor.checked_add(8)?;
        if id == b"fmt " && size >= 16 && start.checked_add(16)? <= bytes.len() {
            channels = Some(u16::from_le_bytes(
                bytes[start + 2..start + 4].try_into().ok()?,
            ));
            bits_per_sample = Some(u16::from_le_bytes(
                bytes[start + 14..start + 16].try_into().ok()?,
            ));
        } else if id == b"data" {
            let frame_bytes =
                usize::from(channels?).saturating_mul(usize::from(bits_per_sample? / 8));
            if frame_bytes == 0 || start > bytes.len() {
                return None;
            }
            let available = size.min(bytes.len().saturating_sub(start));
            return Some((available / frame_bytes) as u64);
        }
        let end = start.checked_add(size)?;
        if end > bytes.len() {
            return None;
        }
        cursor = end + (size % 2);
    }
    None
}

fn resolve_take_file(directory: &Path, file: Option<&str>, label: &str) -> Result<String, String> {
    let file = file.ok_or_else(|| format!("{label} file is not declared in manifest.json."))?;
    let mut components = Path::new(file).components();
    let safe_name =
        matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none();
    if !safe_name || file.trim().is_empty() {
        return Err(format!(
            "{label} file must be a safe file name inside the take directory."
        ));
    }
    let path = directory.join(file);
    if !path.is_file() {
        return Err(format!("{label} file is missing from the take directory."));
    }
    Ok(path.to_string_lossy().into_owned())
}

fn resolve_arrange_file(
    directory: &Path,
    file: &str,
    label: &str,
    require_existing: bool,
) -> Result<String, String> {
    let path = Path::new(file);
    if file.trim().is_empty()
        || !path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
    {
        return Err(format!(
            "{label} file must be a safe relative path inside the take directory."
        ));
    }
    let path = directory.join(path);
    if require_existing && !path.is_file() {
        return Err(format!("{label} file is missing from the take directory."));
    }
    Ok(path.to_string_lossy().into_owned())
}

pub fn media_paths(take_id: &str) -> Result<(Option<String>, Option<String>), String> {
    let (raw, processed, midi) = audio_paths(take_id)?;
    Ok((processed.or(raw), midi))
}

/// Resolves each recording product independently so the Asset layer can keep
/// Raw, Processed, and MIDI identities in the take manifest.
pub type RecordingAudioPaths = (Option<String>, Option<String>, Option<String>);

pub fn audio_paths(take_id: &str) -> Result<RecordingAudioPaths, String> {
    let directory = Path::new(take_id.strip_prefix("recording:").unwrap_or(take_id));
    let manifest = read_manifest(&directory.join("manifest.json"))?;
    let (raw, processed) = manifest_audio_paths(directory, &manifest, false)?;
    let midi = directory
        .join("midi.json")
        .is_file()
        .then(|| directory.join("midi.json").to_string_lossy().into_owned());
    Ok((raw, processed, midi))
}

/// Resolves every declared recording output and fails before callers perform
/// any Asset registration when a declared file is missing or unsafe.
pub fn preflight_audio_paths(directory: &Path) -> Result<RecordingAudioPaths, String> {
    let manifest = read_manifest(&directory.join("manifest.json"))?;
    let (raw, processed) = manifest_audio_paths(directory, &manifest, true)?;
    let midi = directory
        .join("midi.json")
        .is_file()
        .then(|| directory.join("midi.json").to_string_lossy().into_owned());
    Ok((raw, processed, midi))
}

fn validate_manifest(
    directory: &Path,
    manifest: &RecordingManifest,
) -> Result<(String, String), String> {
    let state = current_state(manifest);
    if !matches!(
        state.as_str(),
        "recording" | "completed" | "recoverable" | "failed"
    ) {
        return Err(format!("Recording state '{state}' is not supported."));
    }
    if state == "failed" && manifest.capture.is_some() {
        return Ok((String::new(), String::new()));
    }
    if state == "completed" {
        let midi_only = manifest.capture.as_ref().is_some_and(|capture| {
            capture.raw_audio_asset_id.is_none()
                && capture.processed_audio_asset_id.is_none()
                && capture.midi_asset_id.is_some()
        });
        if current_dropout_information(manifest).samples_written == 0 && !midi_only {
            return Err("Completed recording contains no audio samples.".into());
        }
        if current_sample_rate(manifest).is_none() {
            return Err("Completed recording has no valid sample rate.".into());
        }
        // A completed RecordingCapture is validated against canonical Asset
        // records by `list`. Its files may be missing and must remain visible
        // as a missing dependency, so do not require content paths here.
        if manifest
            .capture
            .as_ref()
            .is_some_and(|capture| capture.status == RecordingCaptureStatus::Completed)
        {
            return Ok((String::new(), String::new()));
        }
    }
    let (raw_path, processed_path) = manifest_audio_paths(directory, manifest, true)?;
    match (raw_path, processed_path) {
        (Some(raw_path), Some(processed_path)) => Ok((raw_path, processed_path)),
        _ => Err("Recording manifest does not declare usable audio files.".into()),
    }
}

fn manifest_audio_paths(
    directory: &Path,
    manifest: &RecordingManifest,
    require_existing: bool,
) -> Result<(Option<String>, Option<String>), String> {
    if manifest.raw_file.is_some() || manifest.processed_file.is_some() {
        let raw = manifest
            .raw_file
            .as_deref()
            .map(|file| resolve_take_file(directory, Some(file), "Raw"))
            .transpose()?;
        let processed = manifest
            .processed_file
            .as_deref()
            .map(|file| resolve_take_file(directory, Some(file), "Processed"))
            .transpose()?;
        return Ok((raw, processed));
    }

    let Some(tracks) = manifest.tracks.as_ref() else {
        return Ok((None, None));
    };
    let mut raw = None;
    let mut processed = None;
    for track in tracks {
        if raw.is_none()
            && let Some(file) = track.raw_file.as_deref()
        {
            raw = Some(resolve_arrange_file(
                directory,
                file,
                "Raw",
                require_existing,
            )?);
        }
        if processed.is_none()
            && let Some(file) = track.processed_file.as_deref()
        {
            processed = Some(resolve_arrange_file(
                directory,
                file,
                "Processed",
                require_existing,
            )?);
        }
    }
    Ok((raw, processed))
}

pub fn list(data_root: &Path, query: Option<&str>) -> Result<Vec<RecordingAsset>, String> {
    let inbox = data_root.join("recordings").join("inbox");
    if !inbox.exists() {
        return Ok(Vec::new());
    }
    let query = query.unwrap_or_default().trim().to_lowercase();
    let entries = fs::read_dir(&inbox)
        .map_err(|error| format!("Recording Inbox could not be read: {error}"))?;
    let mut assets = Vec::new();
    for entry in entries {
        let entry =
            entry.map_err(|error| format!("Recording Inbox entry could not be read: {error}"))?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let manifest_path = path.join("manifest.json");
        let (mut manifest, manifest_error) = match read_manifest(&manifest_path) {
            Ok(manifest) => (manifest, None),
            Err(error) => (RecordingManifest::default(), Some(error)),
        };
        if manifest_error.is_none() && recover_interrupted_manifest(&path, &mut manifest) {
            let _ = persist_manifest(&manifest_path, &manifest);
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Untitled Take")
            .to_owned();
        let (raw_asset_id, processed_asset_id, midi_asset_id) = canonical_asset_ids(&manifest);
        let declared_state = if manifest_error.is_some() {
            "invalid".into()
        } else {
            current_state(&manifest)
        };
        let validation = manifest_error
            .is_none()
            .then(|| validate_manifest(&path, &manifest))
            .transpose();
        let (validated_paths, mut validation_error) = match validation {
            Ok(Some(paths)) => (Some(paths), None),
            Ok(None) => (None, None),
            Err(error) => (None, Some(error)),
        };
        let canonical_capture = declared_state == "completed"
            && manifest
                .capture
                .as_ref()
                .is_some_and(|capture| capture.status == RecordingCaptureStatus::Completed);
        let processed_unavailable_reason = processed_unavailable_reason(&manifest);
        if canonical_capture
            && let Err(error) = validate_completed_capture_assets(
                data_root,
                raw_asset_id.as_ref(),
                processed_asset_id.as_ref(),
                midi_asset_id.as_ref(),
                processed_unavailable_reason.is_some(),
            )
        {
            validation_error = Some(error);
        }
        let invalid_error = manifest_error.or(validation_error);
        let error = invalid_error
            .clone()
            .or_else(|| manifest.finalization_error.clone());
        let state = if invalid_error.is_some() {
            "invalid".into()
        } else {
            declared_state
        };
        let search_text = format!("{} {} {}", name, state, path.to_string_lossy(),).to_lowercase();
        if !query.is_empty() && !search_text.contains(&query) {
            continue;
        }
        let (raw_path, processed_path) = if canonical_capture && invalid_error.is_none() {
            (
                raw_asset_id
                    .as_ref()
                    .and_then(|id| canonical_asset_location(data_root, id, "raw audio").ok()),
                processed_asset_id
                    .as_ref()
                    .and_then(|id| canonical_asset_location(data_root, id, "processed audio").ok()),
            )
        } else {
            validated_paths
                .map(|(raw, processed)| {
                    (
                        (!raw.is_empty()).then_some(raw),
                        (!processed.is_empty()).then_some(processed),
                    )
                })
                .unwrap_or((None, None))
        };
        let midi_file = path
            .join("midi.json")
            .is_file()
            .then(|| "midi.json".to_string());
        let dropout = current_dropout_information(&manifest);
        let sample_rate = current_sample_rate(&manifest);
        let recovery_status = if let Some(capture) = manifest.capture.as_ref() {
            match capture.status {
                RecordingCaptureStatus::Completed
                    if dropout.dropped_blocks == 0 && dropout.dropped_midi_events == 0 =>
                {
                    "clean".into()
                }
                RecordingCaptureStatus::Failed => "failed".into(),
                RecordingCaptureStatus::Recording | RecordingCaptureStatus::Completing => {
                    "recording".into()
                }
                RecordingCaptureStatus::Completed | RecordingCaptureStatus::Recoverable => {
                    "partial".into()
                }
            }
        } else {
            manifest.recovery_status.clone().unwrap_or_else(|| {
                if dropout.dropped_blocks == 0 && dropout.dropped_midi_events == 0 {
                    "clean".into()
                } else {
                    "partial".into()
                }
            })
        };
        assets.push(RecordingAsset {
            id: format!("recording:{}", path.to_string_lossy()),
            name,
            path: path.to_string_lossy().into_owned(),
            state,
            error,
            started_at: manifest.started_at,
            updated_at: manifest.updated_at,
            raw_file: manifest.raw_file,
            processed_file: manifest.processed_file,
            raw_path,
            processed_path,
            raw_asset_id,
            processed_asset_id,
            midi_asset_id,
            capture: manifest.capture,
            midi_file,
            sample_rate,
            samples_written: dropout.samples_written,
            dropped_midi_events: dropout.dropped_midi_events,
            dropped_blocks: dropout.dropped_blocks,
            missing_samples: dropout.missing_samples,
            dropout_start_sample: dropout.dropout_start_sample,
            dropout_end_sample: dropout.dropout_end_sample,
            raw_attempted_samples: dropout.raw_attempted_samples,
            processed_attempted_samples: dropout.processed_attempted_samples,
            raw_dropped_blocks: dropout.raw_dropped_blocks,
            processed_dropped_blocks: dropout.processed_dropped_blocks,
            raw_missing_samples: dropout.raw_missing_samples,
            processed_missing_samples: dropout.processed_missing_samples,
            raw_dropout_start_sample: dropout.raw_dropout_start_sample,
            raw_dropout_end_sample: dropout.raw_dropout_end_sample,
            processed_dropout_start_sample: dropout.processed_dropout_start_sample,
            processed_dropout_end_sample: dropout.processed_dropout_end_sample,
            recovery_status,
            processed_unavailable_reason,
        });
    }
    assets.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
    Ok(assets)
}

pub fn referenced_asset_ids(data_root: &Path) -> Result<Vec<(String, AssetId)>, String> {
    let root = data_root.join("recordings");
    match fs::symlink_metadata(&root) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err("recording references cannot be checked through a symbolic link".into());
        }
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Err("recording store is not a directory".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("recording store could not be inspected: {error}")),
    }
    let mut references = Vec::new();
    let mut directories = vec![root];
    while let Some(directory) = directories.pop() {
        let entries = fs::read_dir(&directory).map_err(|error| {
            format!(
                "recording references could not be inspected at {}: {error}",
                directory.display()
            )
        })?;
        for entry in entries {
            let entry = entry.map_err(|error| {
                format!(
                    "recording reference entry could not be read at {}: {error}",
                    directory.display()
                )
            })?;
            let file_type = entry.file_type().map_err(|error| {
                format!(
                    "recording reference type could not be read at {}: {error}",
                    entry.path().display()
                )
            })?;
            if file_type.is_symlink() {
                return Err(format!(
                    "recording references cannot be checked through a symbolic link: {}",
                    entry.path().display()
                ));
            }
            if file_type.is_dir() {
                directories.push(entry.path());
                continue;
            }
            if !file_type.is_file() || entry.file_name() != "manifest.json" {
                continue;
            }
            let path = entry.path();
            let manifest = read_manifest(&path).map_err(|error| {
                format!(
                    "recording references could not be checked at {}: {error}",
                    path.display()
                )
            })?;
            let Some(capture) = manifest.capture else {
                continue;
            };
            for (label, asset_id) in [
                ("raw audio", capture.raw_audio_asset_id),
                ("processed audio", capture.processed_audio_asset_id),
                ("MIDI", capture.midi_asset_id),
            ] {
                if let Some(asset_id) = asset_id {
                    references.push((
                        format!(
                            "recording {} {label}",
                            path.parent().unwrap_or(&path).display()
                        ),
                        asset_id,
                    ));
                }
            }
        }
    }
    Ok(references)
}

/// Stores the canonical product ids in the take manifest. The audio files are
/// never rewritten; only the recovery/index metadata is atomically replaced.
pub fn save_asset_ids(
    directory: &Path,
    raw_asset_id: Option<AssetId>,
    processed_asset_id: Option<AssetId>,
    midi_asset_id: Option<AssetId>,
) -> std::io::Result<()> {
    let manifest_path = directory.join("manifest.json");
    update_manifest_document(&manifest_path, |object| {
        let manifest =
            serde_json::from_value::<RecordingManifest>(serde_json::Value::Object(object.clone()))
                .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        let mut capture = manifest.capture.unwrap_or_else(|| {
            RecordingCapture::start(
                format!("capture:{}", directory.to_string_lossy()),
                "unknown",
                riffra_core::now_ms(),
            )
        });
        if capture.status == RecordingCaptureStatus::Recording {
            let _ = capture.transition(RecordingCaptureStatus::Completing, riffra_core::now_ms());
        }
        let target = if manifest.state.as_deref() == Some("recoverable") {
            RecordingCaptureStatus::Recoverable
        } else if manifest.state.as_deref() == Some("failed") {
            RecordingCaptureStatus::Failed
        } else {
            RecordingCaptureStatus::Completed
        };
        if capture.status == RecordingCaptureStatus::Completing {
            let _ = capture.transition(target, riffra_core::now_ms());
        }
        capture.sample_rate = manifest.sample_rate.and_then(normalize_sample_rate);
        capture.raw_audio_asset_id = raw_asset_id;
        capture.processed_audio_asset_id = processed_asset_id;
        capture.midi_asset_id = midi_asset_id;
        capture.dropout_information = DropoutInformation {
            samples_written: manifest.samples_written.unwrap_or_default(),
            dropped_midi_events: manifest.dropped_midi_events.unwrap_or_default(),
            dropped_blocks: manifest.dropped_blocks.unwrap_or_default(),
            missing_samples: manifest.missing_samples.unwrap_or_default(),
            dropout_start_sample: manifest.dropout_start_sample,
            dropout_end_sample: manifest.dropout_end_sample,
            raw_attempted_samples: manifest.raw_attempted_samples.unwrap_or_default(),
            processed_attempted_samples: manifest.processed_attempted_samples.unwrap_or_default(),
            raw_dropped_blocks: manifest.raw_dropped_blocks.unwrap_or_default(),
            processed_dropped_blocks: manifest.processed_dropped_blocks.unwrap_or_default(),
            raw_missing_samples: manifest.raw_missing_samples.unwrap_or_default(),
            processed_missing_samples: manifest.processed_missing_samples.unwrap_or_default(),
            raw_dropout_start_sample: manifest.raw_dropout_start_sample,
            raw_dropout_end_sample: manifest.raw_dropout_end_sample,
            processed_dropout_start_sample: manifest.processed_dropout_start_sample,
            processed_dropout_end_sample: manifest.processed_dropout_end_sample,
        };
        object.insert(
            "capture".into(),
            serde_json::to_value(capture)
                .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?,
        );
        Ok(())
    })
}

/// Persists the capture identity and session snapshot at recording start. The
/// native writer remains responsible for the audio files and transport
/// manifest fields; this nested capture is the canonical recording-event representation.
pub fn save_capture_start(directory: &Path, capture: RecordingCapture) -> std::io::Result<()> {
    let manifest_path = directory.join("manifest.json");
    update_manifest_document(&manifest_path, |object| {
        object.insert(
            "capture".into(),
            serde_json::to_value(capture)
                .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?,
        );
        Ok(())
    })
}

/// Marks a stopped capture as completing before the native offline products
/// are promoted into canonical Assets.
pub fn save_capture_completing(directory: &Path) -> std::io::Result<()> {
    let manifest_path = directory.join("manifest.json");
    update_manifest_document(&manifest_path, |object| {
        let manifest =
            serde_json::from_value::<RecordingManifest>(serde_json::Value::Object(object.clone()))
                .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        let mut capture = manifest.capture.unwrap_or_else(|| {
            RecordingCapture::start(
                format!("capture:{}", directory.to_string_lossy()),
                "unknown",
                riffra_core::now_ms(),
            )
        });
        if capture.status == RecordingCaptureStatus::Recording {
            let _ = capture.transition(RecordingCaptureStatus::Completing, riffra_core::now_ms());
        }
        object.insert(
            "capture".into(),
            serde_json::to_value(capture)
                .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?,
        );
        Ok(())
    })
}

/// Persists the terminal recovery state when Native finalization cannot
/// produce a complete processed take. Raw audio remains recoverable whenever
/// the Native manifest contains a readable WAV with at least one sample.
pub fn save_capture_finalization_failure(directory: &Path, message: &str) -> std::io::Result<()> {
    let manifest_path = directory.join("manifest.json");
    update_manifest_document(&manifest_path, |object| {
        let manifest = serde_json::Value::Object(object.clone());
        let target = if raw_audio_is_usable(directory, &manifest) {
            RecordingCaptureStatus::Recoverable
        } else {
            RecordingCaptureStatus::Failed
        };
        let mut capture = object
            .get("capture")
            .cloned()
            .map(serde_json::from_value::<RecordingCapture>)
            .transpose()
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?
            .unwrap_or_else(|| {
                RecordingCapture::start(
                    format!("capture:{}", directory.to_string_lossy()),
                    "unknown",
                    riffra_core::now_ms(),
                )
            });
        if matches!(
            capture.status,
            RecordingCaptureStatus::Recording | RecordingCaptureStatus::Completing
        ) {
            capture
                .transition(target, riffra_core::now_ms())
                .map_err(std::io::Error::other)?;
        }
        let state = capture.status.as_str();
        let recovery_status = match capture.status {
            RecordingCaptureStatus::Completed => "clean",
            RecordingCaptureStatus::Failed => "failed",
            _ => "partial",
        };
        object.insert("state".into(), serde_json::Value::String(state.into()));
        object.insert(
            "recoveryStatus".into(),
            serde_json::Value::String(recovery_status.into()),
        );
        if !message.trim().is_empty() {
            object.insert(
                "finalizationError".into(),
                serde_json::Value::String(message.to_owned()),
            );
        }
        object.insert(
            "capture".into(),
            serde_json::to_value(capture)
                .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?,
        );
        Ok(())
    })
}

fn raw_audio_is_usable(directory: &Path, manifest: &serde_json::Value) -> bool {
    let candidates = manifest
        .get("tracks")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flat_map(|tracks| tracks.iter())
        .filter_map(|track| track.get("rawFile"))
        .chain(manifest.get("rawFile"));
    candidates
        .filter_map(serde_json::Value::as_str)
        .any(|file| {
            let Ok(path) = resolve_arrange_file(directory, file, "Raw", true) else {
                return false;
            };
            fs::read(path)
                .ok()
                .and_then(|bytes| partial_wav_samples(&bytes))
                .is_some_and(|samples| samples > 0)
        })
}

fn read_manifest(path: &Path) -> Result<RecordingManifest, String> {
    let payload = fs::read(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            "manifest.json is missing.".to_string()
        } else {
            format!("manifest.json could not be read: {error}")
        }
    })?;
    serde_json::from_slice(&payload).map_err(|error| format!("manifest.json is invalid: {error}"))
}

/// Resolve a take identifier to its directory inside the Inbox, refusing
/// anything that is not a direct child of `<data_root>/recordings/inbox`. This
/// keeps every Inbox mutation inside the preservation zone and blocks path
/// traversal (LIB-003).
fn inbox_take_dir(data_root: &Path, take_id: &str) -> Result<PathBuf, String> {
    let path_str = take_id.strip_prefix("recording:").unwrap_or(take_id).trim();
    if path_str.is_empty() {
        return Err("Recording take id is empty.".into());
    }
    let take_dir = PathBuf::from(path_str);
    if !take_dir.is_dir() {
        return Err("Recording take directory was not found.".into());
    }
    let inbox_root = data_root.join("recordings").join("inbox");
    fs::create_dir_all(&inbox_root)
        .map_err(|error| format!("Recording Inbox could not be prepared: {error}"))?;
    let inbox_root = fs::canonicalize(&inbox_root)
        .map_err(|error| format!("Recording Inbox could not be resolved: {error}"))?;
    let take_dir = fs::canonicalize(&take_dir)
        .map_err(|error| format!("Recording take could not be resolved: {error}"))?;
    let relative = take_dir
        .strip_prefix(&inbox_root)
        .map_err(|_| "Recording take is not inside the Inbox.".to_string())?;
    if relative.components().count() != 1
        || !matches!(relative.components().next(), Some(Component::Normal(_)))
    {
        return Err("Recording take must be a direct child of the Inbox.".into());
    }
    Ok(take_dir)
}

fn take_name(take_dir: &Path) -> Result<String, String> {
    take_dir
        .file_name()
        .and_then(|name| name.to_str())
        .map(|name| name.to_owned())
        .ok_or_else(|| "Recording take name could not be read.".to_string())
}

fn display_path(path: &Path) -> String {
    let value = path.to_string_lossy();
    value.strip_prefix("\\\\?\\").unwrap_or(&value).to_owned()
}

fn move_take(take_dir: &Path, destination: &Path) -> Result<(), String> {
    fs::create_dir_all(destination.parent().unwrap_or(destination))
        .map_err(|error| format!("Recording destination could not be prepared: {error}"))?;
    if destination.exists() {
        return Err("A recording already exists at the destination.".into());
    }
    fs::rename(take_dir, destination)
        .map_err(|error| format!("Recording could not be moved: {error}"))
}

pub fn rename(data_root: &Path, take_id: &str, new_name: &str) -> Result<String, String> {
    let take_dir = inbox_take_dir(data_root, take_id)?;
    let name = new_name.trim();
    if name.is_empty() || name == "." || name == ".." || Path::new(name).components().count() != 1 {
        return Err("New take name must be a single folder name without separators.".into());
    }
    let destination = take_dir
        .parent()
        .ok_or_else(|| "Recording Inbox could not be resolved.".to_string())?
        .join(name);
    move_take(&take_dir, &destination)?;
    Ok(format!("recording:{}", display_path(&destination)))
}

pub fn delete(data_root: &Path, take_id: &str) -> Result<(), String> {
    let take_dir = inbox_take_dir(data_root, take_id)?;
    fs::remove_dir_all(&take_dir)
        .map_err(|error| format!("Recording could not be deleted: {error}"))
}

pub fn archive(data_root: &Path, take_id: &str) -> Result<String, String> {
    let take_dir = inbox_take_dir(data_root, take_id)?;
    let destination = data_root
        .join("recordings")
        .join("archive")
        .join(take_name(&take_dir)?);
    move_take(&take_dir, &destination)?;
    Ok(format!("recording:{}", display_path(&destination)))
}

pub fn promote(data_root: &Path, take_id: &str) -> Result<String, String> {
    let take_dir = inbox_take_dir(data_root, take_id)?;
    let destination = data_root
        .join("recordings")
        .join("library")
        .join(take_name(&take_dir)?);
    move_take(&take_dir, &destination)?;
    Ok(format!("recording:{}", display_path(&destination)))
}

fn hash_file(path: &Path) -> Result<u64, String> {
    use std::hash::{Hash, Hasher};
    let mut file =
        fs::File::open(path).map_err(|error| format!("Audio file could not be opened: {error}"))?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    // Tauri invokes this command on the Windows main thread, whose stack is
    // smaller than Rust's test-worker stack. Keep the 1 MiB read buffer on the
    // heap so duplicate detection cannot terminate the app with stack overflow.
    let mut buffer = vec![0u8; 1 << 20];
    use std::io::Read;
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("Audio file could not be read: {error}"))?;
        if read == 0 {
            break;
        }
        buffer[..read].hash(&mut hasher);
    }
    Ok(hasher.finish())
}

/// Group Inbox takes that share identical primary audio content. The primary
/// file is the processed WAV when present, otherwise the raw WAV. Returns only
/// groups with more than one member (LIB-003 Duplicate Detection).
pub fn detect_duplicates(data_root: &Path) -> Result<Vec<Vec<String>>, String> {
    use std::collections::HashMap;
    let inbox = data_root.join("recordings").join("inbox");
    if !inbox.exists() {
        return Ok(Vec::new());
    }
    let entries = fs::read_dir(&inbox)
        .map_err(|error| format!("Recording Inbox could not be read: {error}"))?;
    let mut by_hash: HashMap<u64, Vec<String>> = HashMap::new();
    for entry in entries {
        let entry =
            entry.map_err(|error| format!("Recording Inbox entry could not be read: {error}"))?;
        let take_dir = entry.path();
        if !take_dir.is_dir() {
            continue;
        }
        let manifest = match read_manifest(&take_dir.join("manifest.json")) {
            Ok(manifest) => manifest,
            Err(_) => continue,
        };
        let primary = manifest
            .processed_file
            .as_deref()
            .and_then(|file| resolve_take_file(&take_dir, Some(file), "Processed").ok())
            .or_else(|| {
                manifest
                    .raw_file
                    .as_deref()
                    .and_then(|file| resolve_take_file(&take_dir, Some(file), "Raw").ok())
            });
        let Some(file) = primary else {
            continue;
        };
        match hash_file(Path::new(&file)) {
            Ok(hash) => by_hash
                .entry(hash)
                .or_default()
                .push(format!("recording:{}", take_dir.to_string_lossy())),
            Err(_) => continue,
        }
    }
    Ok(by_hash
        .into_values()
        .filter(|group| group.len() > 1)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asset;
    use riffra_core::{AssetKind, Provenance};
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root() -> PathBuf {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!("riffra-recordings-{now}"))
    }

    fn one_sample_wav() -> Vec<u8> {
        let mut wav = Vec::from(&b"RIFF"[..]);
        wav.extend_from_slice(&40_u32.to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16_u32.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&44_100_u32.to_le_bytes());
        wav.extend_from_slice(&88_200_u32.to_le_bytes());
        wav.extend_from_slice(&2_u16.to_le_bytes());
        wav.extend_from_slice(&16_u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&2_u32.to_le_bytes());
        wav.extend_from_slice(&[0, 0]);
        wav
    }

    #[test]
    fn indexes_completed_and_recoverable_manifests() {
        for processed_available in [true, false] {
            let root = temp_root();
            let take = root.join("recordings/inbox/take-1");
            fs::create_dir_all(&take).unwrap();
            let raw = take.join("raw.wav");
            let processed = take.join("processed.wav");
            fs::write(&raw, b"raw audio").unwrap();
            fs::write(&processed, b"processed audio").unwrap();
            let raw_id = asset::register(
                &root,
                AssetKind::Audio,
                "Raw recording",
                &raw.to_string_lossy(),
                Some(Provenance::recorded_root()),
            )
            .unwrap();
            let processed_id = asset::register(
                &root,
                AssetKind::Audio,
                "Processed recording",
                &processed.to_string_lossy(),
                Some(Provenance::recorded_root()),
            )
            .unwrap();
            let manifest = serde_json::to_vec_pretty(&serde_json::json!({
            "state": "completed",
            "rawFile": "raw.wav",
            "processedFile": processed_available.then_some("processed.wav"),
            "tracks": [{"processedUnavailableReason": (!processed_available).then_some("sidechain input for device fx:target is incomplete")}],
            "sampleRate": 44100.0,
            "samplesWritten": 44100,
            "droppedBlocks": 0,
            "capture": {
                "captureId": "capture:take-1",
                "sessionId": "session-1",
                "status": "completed",
                "startedAtMs": 1_000,
                "completedAtMs": 2_000,
                "sampleRate": 44_100,
                "audioDriver": null,
                "inputChannel": null,
                "inputChannelName": null,
                "bufferSize": null,
                "rawAudioAssetId": raw_id,
                "processedAudioAssetId": processed_available.then_some(processed_id),
                "dropoutInformation": { "samplesWritten": 44_100, "droppedBlocks": 0 }
            }
        }))
        .unwrap();
            fs::write(take.join("manifest.json"), manifest).unwrap();

            let results = list(&root, Some("take-1")).unwrap();
            assert_eq!(results.len(), 1);
            assert_eq!(results[0].state, "completed");
            assert_eq!(results[0].error, None);
            assert_eq!(results[0].samples_written, 44_100);
            assert_eq!(results[0].sample_rate, Some(44_100));
            assert_eq!(results[0].processed_asset_id.is_some(), processed_available);
            assert_eq!(
                results[0].processed_unavailable_reason.is_some(),
                !processed_available
            );
            let _ = fs::remove_dir_all(root);
        }
    }

    #[test]
    fn rejects_completed_capture_without_processed_asset_or_unavailability_reason() {
        let root = temp_root();
        let take = root.join("recordings/inbox/take-missing-processed");
        fs::create_dir_all(&take).unwrap();
        let raw = take.join("raw.wav");
        fs::write(&raw, b"raw audio").unwrap();
        let raw_id = asset::register(
            &root,
            AssetKind::Audio,
            "Raw recording",
            &raw.to_string_lossy(),
            Some(Provenance::recorded_root()),
        )
        .unwrap();
        let manifest = serde_json::to_vec_pretty(&serde_json::json!({
            "state": "completed",
            "sampleRate": 44100.0,
            "samplesWritten": 44100,
            "capture": {
                "captureId": "capture:take-missing-processed",
                "sessionId": "session-1",
                "status": "completed",
                "startedAtMs": 1_000,
                "completedAtMs": 2_000,
                "sampleRate": 44_100,
                "audioDriver": null,
                "inputChannel": null,
                "inputChannelName": null,
                "bufferSize": null,
                "rawAudioAssetId": raw_id,
                "processedAudioAssetId": null,
                "dropoutInformation": { "samplesWritten": 44_100 }
            }
        }))
        .unwrap();
        fs::write(take.join("manifest.json"), manifest).unwrap();

        let results = list(&root, Some("take-missing-processed")).unwrap();

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].state, "invalid");
        assert!(
            results[0]
                .error
                .as_deref()
                .is_some_and(|error| { error.contains("no canonical processed audio Asset ID") })
        );
        assert_eq!(results[0].raw_path, None);
        assert_eq!(results[0].processed_path, None);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_completed_manifest_when_audio_files_are_missing() {
        let root = temp_root();
        let take = root.join("recordings/inbox/take-missing-audio");
        fs::create_dir_all(&take).unwrap();
        let manifest = serde_json::to_vec_pretty(&serde_json::json!({
            "state": "completed",
            "rawFile": "raw.wav",
            "processedFile": "processed.wav",
            "capture": {
                "captureId": "capture:take-missing-audio",
                "sessionId": "session-1",
                "status": "completed",
                "startedAtMs": 1_000,
                "sampleRate": 44_100,
                "audioDriver": null,
                "inputChannel": null,
                "inputChannelName": null,
                "bufferSize": null,
                "rawAudioAssetId": "asset:missing-raw",
                "processedAudioAssetId": "asset:missing-processed",
                "dropoutInformation": { "samplesWritten": 44100 }
            }
        }))
        .unwrap();
        fs::write(take.join("manifest.json"), manifest).unwrap();

        let results = list(&root, Some("take-missing-audio")).unwrap();
        assert_eq!(results[0].state, "invalid");
        assert!(
            results[0]
                .error
                .as_deref()
                .is_some_and(|error| error.contains("unknown"))
        );
        assert_eq!(results[0].raw_path, None);
        assert_eq!(results[0].processed_path, None);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_completed_manifest_without_recorded_samples() {
        let root = temp_root();
        let take = root.join("recordings/inbox/take-empty");
        fs::create_dir_all(&take).unwrap();
        let raw = take.join("raw.wav");
        let processed = take.join("processed.wav");
        fs::write(&raw, b"raw audio").unwrap();
        fs::write(&processed, b"processed audio").unwrap();
        let raw_id = asset::register(
            &root,
            AssetKind::Audio,
            "Raw recording",
            &raw.to_string_lossy(),
            Some(Provenance::recorded_root()),
        )
        .unwrap();
        let processed_id = asset::register(
            &root,
            AssetKind::Audio,
            "Processed recording",
            &processed.to_string_lossy(),
            Some(Provenance::recorded_root()),
        )
        .unwrap();
        let manifest = serde_json::to_vec_pretty(&serde_json::json!({
            "state": "completed",
            "rawFile": "raw.wav",
            "processedFile": "processed.wav",
            "capture": {
                "captureId": "capture:take-empty",
                "sessionId": "session-1",
                "status": "completed",
                "startedAtMs": 1_000,
                "sampleRate": 44_100,
                "audioDriver": null,
                "inputChannel": null,
                "inputChannelName": null,
                "bufferSize": null,
                "rawAudioAssetId": raw_id,
                "processedAudioAssetId": processed_id,
                "dropoutInformation": { "samplesWritten": 0 }
            }
        }))
        .unwrap();
        fs::write(take.join("manifest.json"), manifest).unwrap();

        let results = list(&root, Some("take-empty")).unwrap();
        assert_eq!(results[0].state, "invalid");
        assert!(
            results[0]
                .error
                .as_deref()
                .is_some_and(|error| error.contains("no audio samples"))
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_manifest_file_paths_outside_the_take_directory() {
        let root = temp_root();
        let take = root.join("recordings/inbox/take-unsafe-path");
        fs::create_dir_all(&take).unwrap();
        let manifest = serde_json::to_vec_pretty(&serde_json::json!({
            "state": "recoverable",
            "rawFile": "../raw.wav",
            "processedFile": "processed.wav",
            "capture": {
                "captureId": "capture:take-unsafe-path",
                "sessionId": "session-1",
                "status": "recoverable",
                "startedAtMs": 1_000,
                "audioDriver": null,
                "inputChannel": null,
                "inputChannelName": null,
                "bufferSize": null
            }
        }))
        .unwrap();
        fs::write(take.join("manifest.json"), manifest).unwrap();
        fs::write(take.join("processed.wav"), b"processed audio").unwrap();

        let results = list(&root, Some("take-unsafe-path")).unwrap();
        assert_eq!(results[0].state, "invalid");
        assert!(
            results[0]
                .error
                .as_deref()
                .is_some_and(|error| error.contains("safe file name"))
        );
        assert_eq!(results[0].raw_path, None);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn normalizes_floating_sample_rates_and_rejects_invalid_values() {
        assert_eq!(normalize_sample_rate(44_100.0), Some(44_100));
        assert_eq!(normalize_sample_rate(44_100.4), Some(44_100));
        assert_eq!(normalize_sample_rate(44_100.6), Some(44_101));
        assert_eq!(normalize_sample_rate(0.0), None);
        assert_eq!(normalize_sample_rate(f64::NAN), None);
        assert_eq!(normalize_sample_rate(f64::INFINITY), None);
        assert_eq!(normalize_sample_rate(f64::from(u32::MAX) + 1.0), None);
    }

    #[test]
    fn exposes_invalid_manifest_instead_of_using_an_empty_default() {
        let root = temp_root();
        let take = root.join("recordings/inbox/take-invalid");
        fs::create_dir_all(&take).unwrap();
        fs::write(
            take.join("manifest.json"),
            br#"{"state":"completed","samplesWritten":"not-a-number"}"#,
        )
        .unwrap();

        let results = list(&root, Some("take-invalid")).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].state, "invalid");
        assert!(
            results[0]
                .error
                .as_deref()
                .is_some_and(|message| message.contains("invalid"))
        );
        assert_eq!(results[0].samples_written, 0);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn preserves_partial_recoverable_take_data() {
        let root = temp_root();
        let take = root.join("recordings/inbox/take-partial");
        fs::create_dir_all(&take).unwrap();
        let manifest = serde_json::to_vec_pretty(&serde_json::json!({
            "state": "recoverable",
            "rawFile": "raw.wav",
            "processedFile": "processed.wav",
            "recoveryStatus": "partial",
            "capture": {
                "captureId": "capture:take-partial",
                "sessionId": "session-1",
                "status": "recoverable",
                "startedAtMs": 1_000,
                "sampleRate": 44_100,
                "audioDriver": null,
                "inputChannel": null,
                "inputChannelName": null,
                "bufferSize": null,
                "dropoutInformation": {
                    "samplesWritten": 22050,
                    "droppedBlocks": 3,
                    "missingSamples": 512,
                    "dropoutStartSample": 22050,
                    "dropoutEndSample": 22562
                }
            }
        }))
        .unwrap();
        fs::write(take.join("manifest.json"), manifest).unwrap();
        fs::write(take.join("raw.wav"), b"partial raw").unwrap();
        fs::write(take.join("processed.wav"), b"partial processed").unwrap();

        let results = list(&root, Some("take-partial")).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].state, "recoverable");
        assert_eq!(results[0].error, None);
        assert_eq!(results[0].samples_written, 22_050);
        assert_eq!(results[0].dropped_blocks, 3);
        assert_eq!(results[0].missing_samples, 512);
        assert_eq!(results[0].dropout_start_sample, Some(22_050));
        assert_eq!(results[0].dropout_end_sample, Some(22_562));
        assert_eq!(results[0].recovery_status, "partial");
        assert!(results[0].raw_path.is_some());
        assert!(results[0].processed_path.is_some());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn derives_samples_for_interrupted_partial_wav() {
        let root = temp_root();
        let take = root.join("recordings/inbox/take-interrupted");
        fs::create_dir_all(&take).unwrap();
        fs::write(
            take.join("manifest.json"),
            br#"{"state":"recording","rawFile":"raw.wav.partial","processedFile":"processed.wav.partial","sampleRate":44100.0,"samplesWritten":0,"recoveryStatus":"clean"}"#,
        )
        .unwrap();

        let mut wav = Vec::from(&b"RIFF"[..]);
        wav.extend_from_slice(&40_u32.to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16_u32.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&44_100_u32.to_le_bytes());
        wav.extend_from_slice(&88_200_u32.to_le_bytes());
        wav.extend_from_slice(&2_u16.to_le_bytes());
        wav.extend_from_slice(&16_u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&4_u32.to_le_bytes());
        wav.extend_from_slice(&[0, 0, 0, 0]);
        fs::write(take.join("raw.wav.partial"), &wav).unwrap();
        fs::write(take.join("processed.wav.partial"), &wav).unwrap();

        let results = list(&root, Some("take-interrupted")).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].state, "recoverable");
        assert_eq!(results[0].samples_written, 2);
        assert_eq!(results[0].recovery_status, "partial");
        assert!(results[0].raw_path.is_some());
        assert!(results[0].processed_path.is_some());
        let recovered_manifest = read_manifest(&take.join("manifest.json")).unwrap();
        assert_eq!(recovered_manifest.state.as_deref(), Some("recoverable"));
        assert_eq!(recovered_manifest.samples_written, Some(2));
        assert_eq!(
            recovered_manifest
                .capture
                .as_ref()
                .map(|capture| capture.status),
            Some(RecordingCaptureStatus::Recoverable)
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn completed_capture_uses_canonical_asset_ids_and_keeps_missing_files_visible() {
        let root = temp_root();
        let take = root.join("recordings/inbox/take-canonical");
        fs::create_dir_all(&take).unwrap();
        let raw = take.join("raw.wav");
        let processed = take.join("processed.wav");
        fs::write(&raw, b"raw audio").unwrap();
        fs::write(&processed, b"processed audio").unwrap();
        let raw_id = asset::register(
            &root,
            AssetKind::Audio,
            "Raw recording",
            &raw.to_string_lossy(),
            Some(Provenance::recorded_root()),
        )
        .unwrap();
        let processed_id = asset::register(
            &root,
            AssetKind::Audio,
            "Processed recording",
            &processed.to_string_lossy(),
            Some(Provenance::recorded_root()),
        )
        .unwrap();
        let expected_processed_path = processed.to_string_lossy().into_owned();
        fs::remove_file(&processed).unwrap();

        let mut capture = RecordingCapture::start("capture:canonical", "session-1", 1_000);
        capture
            .transition(RecordingCaptureStatus::Completing, 2_000)
            .unwrap();
        capture
            .transition(RecordingCaptureStatus::Completed, 3_000)
            .unwrap();
        capture.sample_rate = Some(44_100);
        capture.dropout_information.samples_written = 44_100;
        capture.raw_audio_asset_id = Some(raw_id.clone());
        capture.processed_audio_asset_id = Some(processed_id.clone());
        fs::write(
            take.join("manifest.json"),
            serde_json::to_vec_pretty(&serde_json::json!({
                "state": "completed",
                "rawFile": "raw.wav",
                "processedFile": "processed.wav",
                "sampleRate": 44_100,
                "samplesWritten": 44_100,
                "capture": capture,
            }))
            .unwrap(),
        )
        .unwrap();

        let results = list(&root, Some("take-canonical")).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].state, "completed");
        assert_eq!(results[0].error, None);
        assert_eq!(results[0].raw_asset_id, Some(raw_id));
        assert_eq!(results[0].processed_asset_id, Some(processed_id));
        assert_eq!(results[0].processed_path, Some(expected_processed_path));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn indexes_midi_sidecar_when_a_take_contains_one() {
        let root = temp_root();
        let take = root.join("recordings/inbox/take-midi");
        fs::create_dir_all(&take).unwrap();
        fs::write(take.join("manifest.json"), br#"{"state":"completed"}"#).unwrap();
        fs::write(take.join("midi.json"), br#"{"version":1,"events":[]}"#).unwrap();
        let results = list(&root, Some("take-midi")).unwrap();
        assert_eq!(results[0].midi_file.as_deref(), Some("midi.json"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn indexes_completed_midi_only_capture_without_audio_samples() {
        let root = temp_root();
        let take = root.join("recordings/inbox/take-midi-only");
        fs::create_dir_all(&take).unwrap();
        let midi = take.join("midi.json");
        fs::write(&midi, br#"{"version":2,"sampleRate":48000,"events":[]}"#).unwrap();
        let midi_id = asset::register(
            &root,
            AssetKind::Midi,
            "MIDI recording",
            &midi.to_string_lossy(),
            Some(Provenance::recorded_root()),
        )
        .unwrap();
        let mut capture = RecordingCapture::start("capture:midi-only", "session-1", 1_000);
        capture
            .transition(RecordingCaptureStatus::Completing, 2_000)
            .unwrap();
        capture
            .transition(RecordingCaptureStatus::Completed, 3_000)
            .unwrap();
        capture.sample_rate = Some(48_000);
        capture.midi_asset_id = Some(midi_id);
        fs::write(
            take.join("manifest.json"),
            serde_json::to_vec_pretty(&serde_json::json!({
                "state": "completed",
                "sampleRate": 48_000,
                "samplesWritten": 0,
                "capture": capture,
            }))
            .unwrap(),
        )
        .unwrap();

        let results = list(&root, Some("take-midi-only")).unwrap();

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].state, "completed");
        assert_eq!(results[0].error, None);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn capture_updates_preserve_native_arrange_manifest_fields() {
        let root = temp_root();
        let take = root.join("recordings/inbox/take-arrange");
        fs::create_dir_all(&take).unwrap();
        fs::write(
            take.join("manifest.json"),
            serde_json::to_vec_pretty(&serde_json::json!({
                "state": "recording",
                "sampleRate": 48_000,
                "samplesWritten": 512,
                "recordStartAudioSample": 1_000,
                "tracks": [{
                    "trackId": "track:guitar",
                    "trackKey": "0000",
                    "kind": "audio"
                }]
            }))
            .unwrap(),
        )
        .unwrap();
        let capture = RecordingCapture::start("capture:arrange", "session-1", 1_000);

        save_capture_start(&take, capture).unwrap();
        save_asset_ids(&take, None, None, None).unwrap();

        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(take.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["recordStartAudioSample"], 1_000);
        assert_eq!(manifest["tracks"][0]["trackId"], "track:guitar");
        assert!(manifest["capture"].is_object());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn finalization_failure_terminates_completing_capture_as_recoverable_or_failed() {
        let root = temp_root();
        let recoverable = root.join("recordings/inbox/take-recoverable");
        fs::create_dir_all(recoverable.join("tracks/0000")).unwrap();
        let mut capture = RecordingCapture::start("capture:recoverable", "session-1", 1_000);
        capture
            .transition(RecordingCaptureStatus::Completing, 2_000)
            .unwrap();
        fs::write(
            recoverable.join("manifest.json"),
            serde_json::to_vec_pretty(&serde_json::json!({
                "state": "recording",
                "tracks": [{
                    "rawFile": "tracks/0000/raw.wav.partial",
                    "processedFile": "tracks/0000/processed.wav.partial"
                }],
                "capture": capture,
            }))
            .unwrap(),
        )
        .unwrap();
        fs::write(
            recoverable.join("tracks/0000/raw.wav.partial"),
            one_sample_wav(),
        )
        .unwrap();
        fs::write(
            recoverable.join("tracks/0000/processed.wav.partial"),
            b"partial processed",
        )
        .unwrap();

        save_capture_finalization_failure(&recoverable, "offline effect failed").unwrap();

        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(recoverable.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["state"], "recoverable");
        assert_eq!(manifest["capture"]["status"], "recoverable");
        assert_eq!(manifest["finalizationError"], "offline effect failed");
        let listed = list(&root, Some("take-recoverable")).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].state, "recoverable");
        assert_eq!(listed[0].error.as_deref(), Some("offline effect failed"));
        assert!(listed[0].raw_path.is_some());

        let failed = root.join("recordings/inbox/take-failed");
        fs::create_dir_all(&failed).unwrap();
        let mut capture = RecordingCapture::start("capture:failed", "session-1", 1_000);
        capture
            .transition(RecordingCaptureStatus::Completing, 2_000)
            .unwrap();
        fs::write(
            failed.join("manifest.json"),
            serde_json::to_vec_pretty(&serde_json::json!({
                "state": "recording",
                "capture": capture,
            }))
            .unwrap(),
        )
        .unwrap();

        save_capture_finalization_failure(&failed, "raw capture was unavailable").unwrap();

        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(failed.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["state"], "failed");
        assert_eq!(manifest["capture"]["status"], "failed");
        let _ = fs::remove_dir_all(root);
    }

    fn fixture_take(root: &Path, name: &str, processed: &[u8]) -> String {
        let take = root.join("recordings/inbox").join(name);
        fs::create_dir_all(&take).unwrap();
        fs::write(
            take.join("manifest.json"),
            br#"{"state":"completed","rawFile":"raw.wav","processedFile":"processed.wav","sampleRate":44100.0,"samplesWritten":44100}"#,
        )
        .unwrap();
        fs::write(take.join("raw.wav"), b"raw audio").unwrap();
        fs::write(take.join("processed.wav"), processed).unwrap();
        format!("recording:{}", take.to_string_lossy())
    }

    #[test]
    fn renames_an_inbox_take_inside_the_preservation_zone() {
        let root = temp_root();
        let id = fixture_take(&root, "take-1", b"processed audio");
        let renamed = rename(&root, &id, "take-renamed").unwrap();
        assert!(renamed.ends_with("take-renamed"));
        assert!(root.join("recordings/inbox/take-renamed").is_dir());
        assert!(!root.join("recordings/inbox/take-1").exists());
        assert!(rename(&root, &renamed, "../escape").is_err());
        assert!(rename(&root, &renamed, "").is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn deletes_an_inbox_take() {
        let root = temp_root();
        let id = fixture_take(&root, "take-1", b"processed audio");
        delete(&root, &id).unwrap();
        assert!(!root.join("recordings/inbox/take-1").exists());
        assert!(delete(&root, &id).is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn archives_and_promotes_an_inbox_take_out_of_the_inbox() {
        let root = temp_root();
        let id = fixture_take(&root, "take-1", b"processed audio");
        archive(&root, &id).unwrap();
        assert!(root.join("recordings/archive/take-1").is_dir());
        assert!(!root.join("recordings/inbox/take-1").exists());

        let promoted = fixture_take(&root, "take-2", b"processed audio 2");
        promote(&root, &promoted).unwrap();
        assert!(root.join("recordings/library/take-2").is_dir());
        assert!(!root.join("recordings/inbox/take-2").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn refuses_take_ids_outside_the_inbox() {
        let root = temp_root();
        let outside = root.join("recordings/elsewhere");
        fs::create_dir_all(&outside).unwrap();
        let id = format!("recording:{}", outside.to_string_lossy());
        assert!(rename(&root, &id, "nope").is_err());
        assert!(delete(&root, &id).is_err());
        assert!(archive(&root, &id).is_err());
        assert!(promote(&root, &id).is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn detects_duplicate_inbox_takes_by_audio_content() {
        let root = temp_root();
        let _a = fixture_take(&root, "take-a", b"identical processed");
        let _b = fixture_take(&root, "take-b", b"identical processed");
        let _differing = fixture_take(&root, "take-c", b"different processed");
        let duplicates = detect_duplicates(&root).unwrap();
        assert_eq!(duplicates.len(), 1);
        let group = &duplicates[0];
        assert_eq!(group.len(), 2);
        assert!(group.iter().any(|id| id.ends_with("take-a")));
        assert!(group.iter().any(|id| id.ends_with("take-b")));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn duplicate_detection_runs_on_a_small_ui_thread_stack() {
        let root = temp_root();
        let _a = fixture_take(&root, "take-a", b"identical processed");
        let _b = fixture_take(&root, "take-b", b"identical processed");
        let worker_root = root.clone();
        let duplicates = std::thread::Builder::new()
            .stack_size(128 * 1024)
            .spawn(move || detect_duplicates(&worker_root))
            .unwrap()
            .join()
            .unwrap()
            .unwrap();
        assert_eq!(duplicates.len(), 1);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn duplicate_detection_falls_back_to_raw_when_processed_is_missing() {
        let root = temp_root();
        let first = root.join("recordings/inbox/take-raw");
        fs::create_dir_all(&first).unwrap();
        fs::write(
            first.join("manifest.json"),
            br#"{"state":"completed","rawFile":"raw.wav","processedFile":"processed.wav","sampleRate":44100.0,"samplesWritten":44100}"#,
        )
        .unwrap();
        fs::write(first.join("raw.wav"), b"same raw audio").unwrap();

        let second = root.join("recordings/inbox/take-processed");
        fs::create_dir_all(&second).unwrap();
        fs::write(
            second.join("manifest.json"),
            br#"{"state":"completed","rawFile":"raw.wav","processedFile":"processed.wav","sampleRate":44100.0,"samplesWritten":44100}"#,
        )
        .unwrap();
        fs::write(second.join("raw.wav"), b"different raw audio").unwrap();
        fs::write(second.join("processed.wav"), b"same raw audio").unwrap();

        let duplicates = detect_duplicates(&root).unwrap();
        assert_eq!(duplicates.len(), 1);
        assert_eq!(duplicates[0].len(), 2);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn duplicate_detection_never_hashes_manifest_paths_outside_the_take() {
        let root = temp_root();
        let outside = root.join("recordings/outside.wav");
        fs::create_dir_all(outside.parent().unwrap()).unwrap();
        fs::write(&outside, b"outside audio").unwrap();

        let malicious = root.join("recordings/inbox/malicious");
        fs::create_dir_all(&malicious).unwrap();
        fs::write(
            malicious.join("manifest.json"),
            br#"{"state":"completed","rawFile":"raw.wav","processedFile":"../../outside.wav","sampleRate":44100.0,"samplesWritten":44100}"#,
        )
        .unwrap();
        fs::write(malicious.join("raw.wav"), b"safe audio").unwrap();

        let normal = fixture_take(&root, "normal", b"outside audio");
        let duplicates = detect_duplicates(&root).unwrap();
        assert!(
            duplicates.is_empty(),
            "malicious manifest must not join normal take"
        );
        assert!(normal.starts_with("recording:"));
        let _ = fs::remove_dir_all(root);
    }
}

impl RecordingCapture {
    /// Starts a new capture in the `Recording` status.
    pub fn start(
        capture_id: impl Into<String>,
        session_id: impl Into<String>,
        started_at_ms: u64,
    ) -> Self {
        Self {
            capture_id: capture_id.into(),
            session_id: session_id.into(),
            status: RecordingCaptureStatus::Recording,
            started_at_ms,
            completed_at_ms: None,
            sample_rate: None,
            input_device: None,
            audio_driver: None,
            input_channel: None,
            input_channel_name: None,
            buffer_size: None,
            master_db: None,
            count_in_beats: None,
            timeline_start_tick: 0,
            armed_track_ids: Vec::new(),
            loop_recording: false,
            recording_session_id: None,
            source: None,
            raw_audio_asset_id: None,
            processed_audio_asset_id: None,
            midi_asset_id: None,
            dropout_information: DropoutInformation::default(),
        }
    }

    /// Returns true if `from -> to` is an allowed transition.
    pub fn allows(from: RecordingCaptureStatus, to: RecordingCaptureStatus) -> bool {
        matches!(
            (from, to),
            (
                RecordingCaptureStatus::Recording,
                RecordingCaptureStatus::Completing
            ) | (
                RecordingCaptureStatus::Recording,
                RecordingCaptureStatus::Recoverable
            ) | (
                RecordingCaptureStatus::Recording,
                RecordingCaptureStatus::Failed
            ) | (
                RecordingCaptureStatus::Completing,
                RecordingCaptureStatus::Completed
            ) | (
                RecordingCaptureStatus::Completing,
                RecordingCaptureStatus::Recoverable
            ) | (
                RecordingCaptureStatus::Completing,
                RecordingCaptureStatus::Failed
            )
        )
    }

    /// Moves this capture to `to`, enforcing the transition matrix.
    ///
    /// # Errors
    /// Returns [`DomainError::InvalidRecordingTransition`] for a disallowed
    /// transition, including any attempt to leave a terminal state.
    pub fn transition(
        &mut self,
        to: RecordingCaptureStatus,
        now_ms: u64,
    ) -> Result<(), DomainError> {
        if !Self::allows(self.status, to) {
            return Err(DomainError::InvalidRecordingTransition {
                from: self.status.as_str().into(),
                to: to.as_str().into(),
            });
        }
        self.status = to;
        if to == RecordingCaptureStatus::Completed {
            self.completed_at_ms = Some(now_ms);
        }
        Ok(())
    }
}

#[cfg(test)]
mod capture_model_tests {
    use super::*;

    fn fresh() -> RecordingCapture {
        RecordingCapture::start("capture:1", "session-1", 1_000)
    }

    #[test]
    fn a_capture_walks_its_documented_states() {
        for target in [
            RecordingCaptureStatus::Completing,
            RecordingCaptureStatus::Recoverable,
            RecordingCaptureStatus::Failed,
        ] {
            let mut capture = fresh();
            assert!(
                capture.transition(target, 2_000).is_ok(),
                "{:?}->{target:?} should be allowed",
                capture.status
            );
        }
    }

    #[test]
    fn a_terminal_capture_cannot_reenter_a_previous_state() {
        let mut capture = fresh();
        capture
            .transition(RecordingCaptureStatus::Completing, 2_000)
            .unwrap();
        // A self transition and a jump straight to Completed are undocumented.
        assert!(
            capture
                .transition(RecordingCaptureStatus::Recording, 3_000)
                .is_err()
        );
        assert!(
            capture
                .transition(RecordingCaptureStatus::Completing, 3_000)
                .is_err()
        );
        capture
            .transition(RecordingCaptureStatus::Completed, 4_000)
            .unwrap();

        assert_eq!(capture.status, RecordingCaptureStatus::Completed);
        assert_eq!(capture.completed_at_ms, Some(4_000));
        assert!(
            capture
                .transition(RecordingCaptureStatus::Recording, 5_000)
                .is_err()
        );
        assert!(
            capture
                .transition(RecordingCaptureStatus::Completing, 5_000)
                .is_err()
        );
    }
}
