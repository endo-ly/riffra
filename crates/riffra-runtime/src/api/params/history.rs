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
