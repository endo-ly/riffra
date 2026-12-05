//! Who changed a Project and through what operation.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Who made a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum Origin {
    /// Desktop, including plugin editors and recording.
    Person,
    /// MCP and CLI.
    Agent,
    /// Built from the linked Score file.
    ScoreFile,
}

/// The source of one commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitSource {
    pub origin: Origin,
    /// Control command name or internal operation name, such as `track.update`.
    pub action: String,
    /// Commits with the same key may be merged into one revision.
    pub coalesce: Option<String>,
}

impl CommitSource {
    /// Creates the source of one commit that is not merged with another.
    pub fn new(origin: Origin, action: impl Into<String>) -> Self {
        Self {
            origin,
            action: action.into(),
            coalesce: None,
        }
    }
}
