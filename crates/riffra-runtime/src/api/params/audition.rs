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
    /// Range in the head revision's ticks.
    pub range: TickRange,
}
