//! Recording capture results.

use super::ClientCanonicalState;
use super::{ArrangementProjectionOutcome, AudioStatus};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Result returned after a recording capture has been stopped.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RecordingStopResult {
    pub canonical: ClientCanonicalState,
    pub audio: AudioStatus,
    pub projection: ArrangementProjectionOutcome,
    pub finalization: RecordingFinalizationOutcome,
}

/// Describes the immediate outcome of stopping a recording capture.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum RecordingFinalizationOutcome {
    NotRequired,
    Processing,
    RecoveryRequired { message: String },
}

pub use riffra_core::{
    DropoutInformation, RecordingAsset, RecordingCapture, RecordingCaptureStatus,
};
