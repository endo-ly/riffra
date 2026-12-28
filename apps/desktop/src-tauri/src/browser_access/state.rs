//! Browser access states shown on the Desktop screen.

use serde::Serialize;
use ts_rs::TS;

/// The current browser access mode and the values the user sees.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "mode", rename_all = "camelCase")]
pub enum BrowserAccessMode {
    Off,
    Starting,
    On { url: String, login: String },
    Stopping,
    Failed { reason: String },
}

impl BrowserAccessMode {
    pub(super) fn name(&self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Starting => "starting",
            Self::On { .. } => "on",
            Self::Stopping => "stopping",
            Self::Failed { .. } => "failed",
        }
    }
}

/// A browser access mode together with the revision of its latest change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BrowserAccessState {
    pub revision: u64,
    pub port: u16,
    pub access: BrowserAccessMode,
}
