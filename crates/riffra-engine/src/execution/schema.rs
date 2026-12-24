//! JSON Schema export for the Rust-owned sidecar and execution contracts.

use schemars::{JsonSchema, Schema, SchemaGenerator};
use std::borrow::Cow;
use std::marker::PhantomData;

/// Marks an optional field whose key is always present on the wire.
pub(crate) struct RequiredNullable<T>(PhantomData<T>);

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

#[derive(JsonSchema, serde::Serialize)]
#[schemars(
    rename = "InstrumentMidiSettings",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub(crate) struct InstrumentMidiSettingsSchema {
    pub(crate) transpose_semitones: i16,
    #[schemars(with = "RequiredNullable<riffra_core::PlayableNotes>")]
    pub(crate) playable_notes: Option<riffra_core::PlayableNotes>,
    pub(crate) keyswitches: Vec<riffra_core::InstrumentKeyswitch>,
}

#[derive(JsonSchema, serde::Serialize)]
#[schemars(
    rename = "ProjectTimebase",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub(crate) struct TimebaseSchema {
    pub(crate) ppq: u32,
    pub(crate) tempo_changes: Vec<riffra_core::TempoChange>,
    pub(crate) time_signature_changes: Vec<riffra_core::TimeSignatureChange>,
}

#[derive(JsonSchema, serde::Serialize)]
#[schemars(rename = "Send", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SendSchema {
    pub(crate) id: riffra_core::SendId,
    pub(crate) track_id: riffra_core::TrackId,
    pub(crate) return_bus_id: String,
    pub(crate) level_db: f64,
    pub(crate) position: riffra_core::SendPosition,
    pub(crate) enabled: bool,
}

#[derive(JsonSchema, serde::Serialize)]
#[schemars(
    rename = "SidechainSend",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub(crate) struct SidechainSendSchema {
    pub(crate) id: riffra_core::SidechainSendId,
    pub(crate) source_track_id: riffra_core::TrackId,
    pub(crate) target_device_id: riffra_core::DeviceId,
    pub(crate) level_db: f64,
    pub(crate) position: riffra_core::SendPosition,
    pub(crate) enabled: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    #[derive(JsonSchema, serde::Serialize)]
    #[schemars(
        rename = "SidecarCommandEnvelope",
        rename_all = "camelCase",
        deny_unknown_fields
    )]
    struct CommandEnvelopeSchema {
        pub(crate) request_id: u64,
        pub(crate) command: crate::audio::wire::SidecarCommand,
    }

    #[derive(Clone, Copy, serde::Serialize)]
    struct ContractRoot {
        name: &'static str,
        group: &'static str,
    }

    macro_rules! contract_roots {
    ($( $group:literal, $name:literal => $ty:ty ),+ $(,)?) => {
        const ROOT_TYPES: &[ContractRoot] = &[
            $(ContractRoot { name: $name, group: $group }),+
        ];

        fn register_roots(generator: &mut SchemaGenerator) {
            $( let _ = generator.subschema_for::<$ty>(); )+
        }
    };
}

    contract_roots! {
        "sidecar", "SidecarCommandEnvelope" => CommandEnvelopeSchema,
        "sidecar", "SidecarCommand" => crate::audio::wire::SidecarCommand,
        "sidecar", "SidecarMessage" => crate::audio::wire::SidecarMessage,
        "sidecar", "RenderMessage" => crate::audio::wire::RenderMessage,
        "sidecar", "OfflineRenderEnvelope" => crate::audio::wire::OfflineRenderEnvelope,
        "sidecar", "ProbeMessage" => crate::audio::wire::ProbeMessage,
        "sidecar", "PluginScanMessage" => riffra_catalog::scan_protocol::PluginScanMessage,
        "execution", "TimelineSnapshot" => crate::execution::TimelineSnapshot,
        "execution", "ExecutionGraph" => crate::execution::ExecutionGraph,
        "execution", "OfflineRenderRequest" => crate::execution::OfflineRenderRequest,
        "execution", "GainReductionTrace" => crate::execution::GainReductionTrace,
        "execution", "GraphPluginState" => crate::execution::GraphPluginState,
        "execution", "RigProjection" => crate::execution::RigProjection,
    }

    fn contracts_schema() -> serde_json::Value {
        let mut generator = SchemaGenerator::default();
        register_roots(&mut generator);

        let definitions = generator.take_definitions(true);
        let mut sorted = serde_json::Map::new();
        let mut names: Vec<_> = definitions.keys().cloned().collect();
        names.sort();
        for name in names {
            sorted.insert(name.clone(), definitions[&name].clone());
        }

        serde_json::json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "title": "RiffraContracts",
            "x-riffra-roots": ROOT_TYPES,
            "$defs": serde_json::Value::Object(sorted),
        })
    }

    fn schema_path() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../contracts/schema/contracts.schema.json")
    }

    #[test]
    fn contract_schema_is_current() {
        let expected = format!(
            "{}\n",
            serde_json::to_string_pretty(&contracts_schema()).unwrap()
        );
        let path = schema_path();
        if std::env::var("RIFFRA_UPDATE_CONTRACT_SCHEMAS").as_deref() == Ok("1") {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, expected).unwrap();
            return;
        }
        let actual = fs::read_to_string(&path).unwrap_or_else(|error| {
            panic!(
                "contract schema {} is missing or unreadable: {error}",
                path.display()
            )
        });
        assert_eq!(
            actual,
            expected,
            "contract schema {} is stale",
            path.display()
        );
    }
}
