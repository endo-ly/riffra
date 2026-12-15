//! Params of rig commands. Rigs belong to the Host, not to a Project.

use riffra_core::DeviceId;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Identifies one rig.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RigIdParams {
    pub rig_id: String,
}

/// Creates a rig on one audio input channel.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RigCreateParams {
    pub name: String,
    pub channel_index: u32,
}

/// Changes a rig; absent fields keep their current values.
#[derive(Clone, Debug, Default, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct RigUpdateParams {
    pub rig_id: String,
    pub name: Option<String>,
    pub channel_index: Option<u32>,
    pub gain_db: Option<f64>,
}

/// Adds an effect to a rig.
///
/// Exactly one of `native`, `pluginPath`, or `pluginId` selects the effect.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct RigEffectAddParams {
    pub rig_id: String,
    pub plugin_path: Option<String>,
    pub plugin_id: Option<String>,
    pub native: Option<super::NativeEffectAddSpec>,
}

/// Identifies one effect of a rig.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RigDeviceParams {
    pub rig_id: String,
    pub device_id: DeviceId,
}

/// Opens the native editor of one effect in the playing rig.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct RigEditorOpenParams {
    pub rig_id: String,
    pub device_id: DeviceId,
    #[serde(default)]
    pub window_anchor: Option<crate::api::params::EditorWindowAnchor>,
}

/// Reorders every effect of one rig.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RigEffectReorderParams {
    pub rig_id: String,
    pub device_ids: Vec<DeviceId>,
}

/// Changes one rig effect's bypass state.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RigDeviceBypassParams {
    pub rig_id: String,
    pub device_id: DeviceId,
    pub bypassed: bool,
}

/// Applies physical parameters or a same-family mode switch to one native rig effect.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct RigEffectNativeSetParams {
    pub rig_id: String,
    pub device_id: DeviceId,
    pub effect_type: Option<riffra_core::InternalEffectType>,
    pub params: std::collections::BTreeMap<String, riffra_core::InternalParamValue>,
}
