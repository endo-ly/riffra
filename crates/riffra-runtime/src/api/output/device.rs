//! Track device, plugin, and dependency results.

use riffra_core::{AssetId, DeviceId};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

pub use riffra_catalog::output::{
    DeviceSidechainCapability, PluginEntry, PluginFormat, PluginPresetInfo, PluginRole,
    PluginScanState, PluginStateContainer, PluginStateContent, PluginStateEncodedValue,
    PluginStateInspection, PluginStateProperty, PluginStatePropertySummary, PluginStateReadResult,
    PluginStateSnapshot, PluginStateTree, PluginStateTreeSummary, PluginStateValue, ScanIssue,
    ScanReport,
};

/// Lightweight metadata and capabilities for one Track Device.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInspection {
    pub id: DeviceId,
    pub name: String,
    pub source: String,
    pub bypassed: bool,
    pub capabilities: DeviceCapabilities,
    pub parameter_count: usize,
    pub state_persisted: bool,
}

/// Host-visible capabilities of one Track Device.
#[derive(Clone, Debug, Default, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DeviceCapabilities {
    pub parameters: bool,
    pub state: bool,
    pub presets: bool,
    pub editor: bool,
    pub sidechain: DeviceSidechainCapability,
}

/// One normalized discrete value and its plugin-provided display text.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DeviceParameterChoice {
    pub value: f32,
    pub display_value: String,
}

/// One runtime-reported device parameter.
///
/// `value` is always the normalized value an editor sends back. Native effects
/// additionally report the physical value and its contract so that callers can
/// work in physical units without reimplementing the parameter curves.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DeviceParameterInfo {
    pub parameter_id: Option<String>,
    pub index: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub name: Option<String>,
    pub value: f32,
    pub default_value: f32,
    pub automatable: bool,
    pub display_value: String,
    pub label: String,
    pub discrete: bool,
    pub step_count: u32,
    pub choices: Vec<DeviceParameterChoice>,
    /// Physical value of a native effect parameter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub native_value: Option<riffra_core::InternalParamValue>,
    /// Physical unit of a native effect parameter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unit: Option<riffra_core::ParameterUnit>,
    /// Lower bound of a native effect parameter in its physical unit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub min: Option<f64>,
    /// Upper bound of a native effect parameter in its physical unit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub max: Option<f64>,
}

/// Result of setting one plugin parameter on a live Host.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DeviceParameterMutationResult {
    pub mutation: super::ArrangementMutationResult,
    /// The parameter that was set, read back after the change.
    pub parameter: Box<DeviceParameterInfo>,
    /// Other parameters whose name, display value, or value changed.
    pub changed_parameters: Vec<DeviceParameterInfo>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MissingDependency {
    /// `file` for a missing audio asset, `plugin` for a missing VST3 binary.
    pub kind: String,
    pub id: String,
    pub name: String,
    /// Resolved content location (for files) or plugin path (for plugins), for
    /// display only. Relink is driven by `asset_id`, not this path.
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub asset_id: Option<AssetId>,
    /// Where the missing dependency is referenced from, so the UI can point the
    /// user at the exact clip, instrument, or effect slot.
    pub used_by: Vec<String>,
}
