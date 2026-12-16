//! Plugin and instrument result types owned by the catalogs.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Auxiliary input support of one Track Device.
#[derive(Clone, Debug, Default, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DeviceSidechainCapability {
    pub available: bool,
    pub mono: bool,
    pub stereo: bool,
    pub channels: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<String>,
}

/// One program exposed by a plugin host.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PluginPresetInfo {
    pub index: u32,
    pub name: String,
}

/// Opaque plugin state transported between the Host and the CLI.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PluginStateSnapshot {
    pub schema_version: u32,
    /// Stable VST3 class identifier reported by the scanner.
    pub plugin_identifier: String,
    /// Path of the plugin when the snapshot was taken. Informational only;
    /// validation uses [`Self::plugin_identifier`].
    pub plugin_path: String,
    pub parameter_values: Vec<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub state_data: Option<String>,
}

/// A value stored in a JUCE `ValueTree` property.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(untagged)]
pub enum PluginStateValue {
    Bool(bool),
    Integer(i32),
    Double(f64),
    Text(String),
    Encoded(PluginStateEncodedValue),
}

/// A `ValueTree` value without a plain JSON form.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PluginStateEncodedValue {
    Void,
    Int64 {
        value: i64,
    },
    Binary {
        #[serde(with = "standard_base64")]
        #[ts(type = "string")]
        #[schemars(with = "String")]
        base64: Vec<u8>,
    },
    /// A JUCE `var` of a type that is carried over without interpretation.
    Opaque {
        marker: u8,
        #[serde(with = "standard_base64")]
        #[ts(type = "string")]
        #[schemars(with = "String")]
        base64: Vec<u8>,
    },
}

mod standard_base64 {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _};

    pub(super) fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<u8>, D::Error> {
        STANDARD
            .decode(String::deserialize(deserializer)?)
            .map_err(D::Error::custom)
    }
}

/// One named `ValueTree` property. Property order is part of the encoded state.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PluginStateProperty {
    pub name: String,
    pub value: PluginStateValue,
}

/// A JUCE `ValueTree` decoded from plugin state.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PluginStateTree {
    #[serde(rename = "type")]
    pub tree_type: String,
    pub properties: Vec<PluginStateProperty>,
    pub children: Vec<PluginStateTree>,
}

/// How a plugin's component state is packaged.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum PluginStateContainer {
    /// The plugin content is stored directly in the VST3 component.
    Component,
    /// The plugin content is stored in a VST2-compatible fxb bank chunk.
    Fxb,
}

/// A size-bounded description of one state value.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PluginStateContent {
    Value {
        value: PluginStateValue,
    },
    Xml {
        root: String,
        #[ts(type = "number")]
        bytes: usize,
    },
    ValueTree {
        tree: PluginStateTreeSummary,
    },
    Data {
        #[ts(type = "number")]
        bytes: usize,
    },
}

/// A property within a [`PluginStateTreeSummary`].
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
pub struct PluginStatePropertySummary {
    pub name: String,
    pub content: PluginStateContent,
}

/// A `ValueTree` whose large values are reduced to their kind and size.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
pub struct PluginStateTreeSummary {
    #[serde(rename = "type")]
    pub tree_type: String,
    pub properties: Vec<PluginStatePropertySummary>,
    pub children: Vec<PluginStateTreeSummary>,
}

/// The decoded structure of a plugin's state.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
pub struct PluginStateInspection {
    pub container: PluginStateContainer,
    pub content: PluginStateContent,
}

/// One value read from a plugin's state.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PluginStateReadResult {
    Value { value: PluginStateValue },
    Xml { text: String },
    Tree { tree: PluginStateTree },
}

/// Plugin container format. The runtime currently hosts VST3 only; the enum
/// keeps the TS literal narrow and leaves room for future formats.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize, TS)]
#[serde(rename_all = "UPPERCASE")]
pub enum PluginFormat {
    Vst3,
}

/// Outcome of a plugin scan/validate pass, used as the Library stability label.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize, TS)]
#[serde(rename_all = "lowercase")]
pub enum PluginScanState {
    Discovered,
    Validated,
    Failed,
    Quarantined,
}

/// The role a VST3 plug-in can serve in Riffra's signal graph.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize, TS)]
#[serde(rename_all = "lowercase")]
pub enum PluginRole {
    /// Generates audio from MIDI events on an instrument track.
    Instrument,
    /// Processes audio in a track's effect chain.
    Effect,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PluginEntry {
    pub id: String,
    pub name: String,
    pub vendor: Option<String>,
    pub version: Option<String>,
    /// Identifier reported by the plugin scanner after validation.
    pub identifier: Option<String>,
    pub format: PluginFormat,
    /// The plug-in role reported by the VST3 scanner, when available.
    pub role: Option<PluginRole>,
    pub path: String,
    pub bundle: bool,
    pub modified_at_ms: Option<u64>,
    pub scan_state: PluginScanState,
    /// Wall-clock seconds of warm-up when the plugin synthesizes in wall-clock time, so a render
    /// whose signal path loads it runs at 1.0x; `None` when it renders as fast as possible.
    pub realtime_warm_up_seconds: Option<f64>,
    /// Whether the plugin sings from a score held in its own state, so its Track sends it no MIDI
    /// clip notes; the plugin would otherwise play them as an audition sound during playback.
    #[serde(default)]
    pub plays_own_score: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScanIssue {
    pub path: String,
    pub message: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScanReport {
    pub root: String,
    pub started_at_ms: u64,
    pub finished_at_ms: u64,
    pub plugins: Vec<PluginEntry>,
    pub issues: Vec<ScanIssue>,
}

impl PluginScanState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Discovered => "discovered",
            Self::Validated => "validated",
            Self::Failed => "failed",
            Self::Quarantined => "quarantined",
        }
    }
}

/// The practical MIDI range recommended for one instrument.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, serde::Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstrumentRecommendedRange {
    pub min_midi: u8,
    pub max_midi: u8,
}

/// The deterministic MIDI pattern used for an instrument preview.
#[derive(
    Clone, Debug, Deserialize, PartialEq, serde::Serialize, ts_rs::TS, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstrumentPreviewDefinition {
    pub tempo_bpm: f64,
    pub ticks_per_beat: u16,
    pub time_signature: InstrumentPreviewTimeSignature,
    pub length_ticks: u64,
    pub notes: Vec<InstrumentPreviewNote>,
}

/// The meter used by an instrument preview.
#[derive(
    Clone, Debug, Deserialize, Eq, PartialEq, serde::Serialize, ts_rs::TS, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstrumentPreviewTimeSignature {
    pub numerator: u8,
    pub denominator: u8,
}

/// One MIDI note in an instrument preview.
#[derive(
    Clone, Debug, Deserialize, Eq, PartialEq, serde::Serialize, ts_rs::TS, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstrumentPreviewNote {
    pub tick: u64,
    pub duration_ticks: u64,
    pub note: u8,
    pub velocity: u8,
}

/// Location of an exported user instrument package.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct InstrumentExport {
    pub instrument_id: String,
    pub path: String,
}

/// One edit of a plugin's decoded state.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PluginStatePatchOperation {
    /// Replaces a property value, keeping its JUCE type, or the whole XML document it holds.
    Set {
        path: String,
        value: PluginStateValue,
    },
    /// Replaces a child tree or a property holding an encoded tree.
    SetTree { path: String, tree: PluginStateTree },
    /// Sets elements and attributes of the XML held at `path`.
    SetXml {
        path: String,
        values: Vec<PluginStateXmlValue>,
    },
}

/// One XML element or attribute assignment.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PluginStateXmlValue {
    /// Path below the root element; a missing last element is appended to its parent.
    pub xml_path: String,
    pub value: String,
}
