//! Recording session, pass, take, and source domain models.

use crate::DomainError;
use crate::domain::asset::AssetId;
use crate::domain::ids::{ClipId, RecordingSessionId, TakeId, TrackId};
use crate::domain::timeline::TimelineTick;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Whether a recorded audio take is using its original or processed variant.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AudioTakeVariant {
    Raw,
    Processed,
}

/// A persisted recording attempt group. Its takes remain available even when
/// only one take is currently placed on the timeline.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RecordingSessionRecord {
    pub id: RecordingSessionId,
    #[ts(type = "number")]
    pub start_tick: TimelineTick,
    pub track_slots: Vec<RecordingSessionTrackSlot>,
    pub pass_ids: Vec<String>,
}

/// The active take and stable Timeline Clip owned by one recorded Track.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RecordingSessionTrackSlot {
    pub track_id: TrackId,
    pub active_take_id: TakeId,
    pub timeline_clip_id: ClipId,
}

/// One pass through the recording range.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RecordingPassRecord {
    pub id: String,
    pub session_id: RecordingSessionId,
    pub ordinal: u32,
    #[ts(type = "number")]
    pub start_tick: TimelineTick,
    pub duration_ticks: u64,
    pub partial_start: bool,
    pub partial_end: bool,
    pub track_take_ids: Vec<TakeId>,
}

/// A recorded Track product belonging to one recording pass.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TakeAudioSource {
    pub asset_id: AssetId,
    #[ts(type = "number")]
    pub source_start_sample: u64,
    #[ts(type = "number")]
    pub source_end_sample: u64,
    #[ts(type = "number")]
    pub tail_end_sample: u64,
    pub sample_rate: u32,
}

/// A recorded Track product belonging to one recording pass.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RecordingTakeRecord {
    pub id: TakeId,
    pub session_id: RecordingSessionId,
    pub pass_id: String,
    pub track_id: TrackId,
    #[ts(type = "number")]
    pub start_tick: TimelineTick,
    #[ts(type = "number")]
    pub duration_ticks: u64,
    pub source_start_sample: u64,
    pub source_end_sample: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub raw_audio: Option<TakeAudioSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub processed_audio: Option<TakeAudioSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub midi_asset_id: Option<AssetId>,
}

impl RecordingTakeRecord {
    pub fn audio_source(&self, variant: AudioTakeVariant) -> Option<&TakeAudioSource> {
        match variant {
            AudioTakeVariant::Raw => self.raw_audio.as_ref(),
            AudioTakeVariant::Processed => self.processed_audio.as_ref(),
        }
    }

    pub fn preferred_audio_source(&self, variant: AudioTakeVariant) -> Option<&TakeAudioSource> {
        self.audio_source(variant).or(match variant {
            AudioTakeVariant::Raw => self.processed_audio.as_ref(),
            AudioTakeVariant::Processed => self.raw_audio.as_ref(),
        })
    }
}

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
