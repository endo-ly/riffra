//! Params of audition commands.

use super::RevisionRef;
use riffra_core::TickRange;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Selects the revision an audition plays and the range it is heard in.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AuditionStartParams {
    /// Revision whose song is heard instead of the head revision.
    pub revision: RevisionRef,
    /// Range in the head revision's ticks or as musical positions.
    pub range: AuditionRange,
}

/// An audible range expressed either in ticks or in arrangement-absolute musical positions.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(untagged)]
pub enum AuditionRange {
    /// Range in the head revision's ticks.
    Ticks(TickRange),
    /// Range in musical positions resolved against the active Project timebase.
    Musical(MusicalAuditionRange),
}

/// A start and end musical position.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MusicalAuditionRange {
    /// Arrangement-absolute start in bar:beat notation.
    pub start: String,
    /// Arrangement-absolute end in bar:beat notation.
    pub end: String,
}

/// Selects the revision written to an audition file.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AuditionRenderParams {
    /// Revision of the song written to the audition file.
    pub revision: RevisionRef,
}
