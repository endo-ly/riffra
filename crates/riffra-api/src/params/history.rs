//! Params of history commands.

use riffra_core::RevisionNumber;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Identifies one revision to restore from the history.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct HistoryRestoreParams {
    /// Revision on the line, or the score base, to commit again as a new
    /// revision.
    pub revision: RevisionNumber,
}

/// Identifies the two revisions `history.diff` compares.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct HistoryDiffParams {
    /// Revision to compare from.
    pub from: RevisionRef,
    /// Revision to compare to; it sets the PPQ of the diff.
    pub to: RevisionRef,
}

/// A revision named by number or by role.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(untagged)]
pub enum RevisionRef {
    /// Revision number on the line, or of the score base.
    Number(RevisionNumber),
    /// Revision named by its role in the history.
    Named(NamedRevision),
}

/// A revision named by its role rather than its number.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum NamedRevision {
    /// The revision the Project is at.
    Head,
    /// The revision whose Score body matches the linked Score file.
    ScoreBase,
    /// The revision before `to` on the line; only for `from`.
    Previous,
}
