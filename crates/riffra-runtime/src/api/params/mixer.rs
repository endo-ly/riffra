//! Parameters for canonical Mixer, Bus, Track output, and Send controls.

use riffra_core::{
    DeviceId, MixBusKind, MixBusPatch, SendId, SendPatch, SendPosition, SidechainSendId,
    SidechainSendPatch, TrackId,
};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Creates a Group or Return mixing channel.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MixBusAddParams {
    pub name: String,
    pub kind: MixBusKind,
}

/// Identifies a mixing channel.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MixBusIdParams {
    pub bus_id: String,
}

/// Changes the controls of a mixing channel.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MixBusUpdateParams {
    pub bus_id: String,
    pub patch: MixBusPatch,
}

/// Routes a Track's main output to a Group, or to Master with a null Bus ID.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TrackOutputParams {
    pub track_id: TrackId,
    pub bus_id: Option<String>,
}

/// Creates an enabled parallel Track-to-Return route.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SendAddParams {
    pub track_id: TrackId,
    pub return_bus_id: String,
    pub level_db: f64,
    #[serde(default)]
    pub position: SendPosition,
}

/// Identifies a parallel Send route.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SendIdParams {
    pub send_id: SendId,
}

/// Changes a Send's destination and controls.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SendUpdateParams {
    pub send_id: SendId,
    pub patch: SendPatch,
}

/// Creates an enabled Track-to-device auxiliary route.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SidechainSendAddParams {
    pub source_track_id: TrackId,
    pub target_device_id: DeviceId,
    pub level_db: f64,
    #[serde(default)]
    pub position: SendPosition,
}

/// Identifies a sidechain route.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SidechainSendIdParams {
    pub sidechain_send_id: SidechainSendId,
}

/// Changes a sidechain route's destination and controls.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SidechainSendUpdateParams {
    pub sidechain_send_id: SidechainSendId,
    pub patch: SidechainSendPatch,
}
