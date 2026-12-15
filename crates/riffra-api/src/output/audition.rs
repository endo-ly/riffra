//! Audition results.

use riffra_core::{RevisionNumber, TickRange};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// How an audition is being played.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum AuditionState {
    /// No revision is auditioned; the head revision is heard.
    #[default]
    Idle,
    /// A rendered audition is being prepared.
    Preparing,
    /// The auditioned revision plays on the running graph.
    Live,
    /// The rendered audio of the auditioned revision plays.
    Rendered,
}

/// The audition a Host runs, or none.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AuditionStatus {
    pub state: AuditionState,
    /// Auditioned revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub revision: Option<RevisionNumber>,
    /// Audible range in the ticks of `revision`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub range: Option<TickRange>,
    /// Background job while a rendered audition is prepared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub job_id: Option<String>,
}
