//! Parameters of Control Commands.
//!
//! Every params struct rejects unknown keys so that a misspelled field fails
//! with its JSON path instead of being ignored.

mod audition;
mod clips;
mod device;
mod history;
mod instrument;
mod instrument_event;
mod library;
mod mixer;
mod music;
mod project;
mod record;
mod render;
mod rig;
mod runtime;
mod score;
mod session;
mod track;

pub use audition::*;
pub use clips::*;
pub use device::*;
pub use history::*;
pub use instrument::*;
pub use instrument_event::*;
pub use library::*;
pub use mixer::*;
pub use music::*;
pub use project::*;
pub use record::*;
pub use render::*;
pub use rig::*;
pub use runtime::*;
pub use score::*;
pub use session::*;
pub use track::*;

use riffra_core::{ClipId, DeviceId, TrackId};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Params of a command that takes no parameters.
#[derive(Clone, Debug, Default, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EmptyParams {}

/// Identifies one Track.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TrackIdParams {
    pub track_id: TrackId,
}

/// Identifies one timeline Clip.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ClipIdParams {
    pub clip_id: ClipId,
}

/// Identifies one Track Device anywhere in the arrangement.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct DeviceIdParams {
    pub device_id: DeviceId,
}

/// Identifies one plugin device on its canonical channel.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct DeviceParams {
    pub owner: riffra_core::EffectOwner,
    pub device_id: DeviceId,
}

/// Identifies one recording take, background job, or Library asset.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct IdParams {
    pub id: String,
}
