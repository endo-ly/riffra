//! Standalone plugin-scanner responses, decoded independently of plugin output.
//!
//! These types are the wire contract between the Host and the isolated
//! `riffra-engine --scan` mode.

use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Deserializer, Serialize};
use std::borrow::Cow;
use std::marker::PhantomData;

/// Marks an optional field whose key is always present on the wire.
pub struct RequiredNullable<T>(PhantomData<T>);

impl<T: JsonSchema> JsonSchema for RequiredNullable<T> {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        format!("RequiredNullable_{}", T::schema_name()).into()
    }

    fn schema_id() -> Cow<'static, str> {
        format!("RequiredNullable<{}>", T::schema_id()).into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        Option::<T>::json_schema(generator)
    }
}

/// Requires a key to be present while allowing its value to be `null`.
pub fn nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::deserialize(deserializer)
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WireDeviceSidechainCapability {
    pub available: bool,
    pub mono: bool,
    pub stereo: bool,
    pub channels: u32,
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "crate::scan_protocol::RequiredNullable<String>")]
    pub reason: Option<String>,
}

/// Standalone scanner responses, decoded independently of plugin output.
#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PluginScanMessage {
    #[serde(rename = "pluginScanResult")]
    Result {
        path: String,
        plugins: Vec<PluginScanMetadata>,
        load_tested: bool,
        load_test_message: String,
        load_test_duration_ms: f64,
        scan_duration_ms: f64,
    },
    #[serde(rename = "pluginScanError")]
    Error {
        kind: String,
        path: String,
        message: String,
        operation: String,
        details: PluginScanErrorDetails,
    },
    #[serde(rename = "pluginLoadTestResult")]
    LoadTestResult {
        path: String,
        success: bool,
        message: String,
        duration_ms: f64,
    },
    #[serde(rename = "pluginSidechainCapability")]
    SidechainCapability {
        path: String,
        sidechain: WireDeviceSidechainCapability,
    },
    #[serde(rename = "pluginParameters")]
    Parameters {
        path: String,
        parameters: Vec<PluginParameterDescription>,
        parameter_values: Vec<f32>,
        #[serde(deserialize_with = "nullable")]
        #[schemars(with = "crate::scan_protocol::RequiredNullable<String>")]
        state_data: Option<String>,
        conversions: Vec<Vec<PluginParameterDisplayConversion>>,
    },
}

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginParameterChoice {
    pub value: f32,
    pub display_value: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginParameterDescription {
    pub index: u32,
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "crate::scan_protocol::RequiredNullable<String>")]
    pub parameter_id: Option<String>,
    pub name: String,
    pub default_value: f32,
    pub automatable: bool,
    pub discrete: bool,
    pub choices: Vec<PluginParameterChoice>,
}

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginParameterDisplayConversion {
    pub index: u32,
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "crate::scan_protocol::RequiredNullable<f32>")]
    pub value: Option<f32>,
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "crate::scan_protocol::RequiredNullable<String>")]
    pub error: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginScanMetadata {
    pub name: String,
    pub descriptive_name: String,
    pub vendor: String,
    pub version: String,
    pub category: String,
    pub format: String,
    pub path: String,
    pub identifier: String,
    pub unique_id: i64,
    pub deprecated_uid: i64,
    pub num_inputs: u32,
    pub num_outputs: u32,
    pub is_instrument: bool,
    pub has_shared_container: bool,
    pub last_file_modified_ms: i64,
    pub last_info_updated_ms: i64,
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginScanErrorDetails {
    #[serde(deserialize_with = "nullable")]
    #[schemars(with = "crate::scan_protocol::RequiredNullable<String>")]
    pub path: Option<String>,
}
