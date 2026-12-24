//! The Riffra Score language and its YAML interchange format.
//!
//! [`score`] is the compiler: it parses a Score document and expands it
//! into a resolved plan. [`score_yaml`] converts between that plan and the
//! canonical production state, reading and writing Score song folders.

pub mod events;
pub mod instrument;
mod playback;
mod production;
pub mod score;
pub mod score_yaml;
pub mod visual;

#[cfg(test)]
pub(crate) mod test_support {
    use crate::instrument::InstrumentDefinitions;
    use riffra_api::output::{PluginEntry, PluginFormat, PluginRole, PluginScanState, ScanReport};
    use riffra_catalog::instrument::BuiltInInstrumentCatalog;
    use serde_json::json;
    use std::fs;
    use std::path::Path;
    use std::sync::OnceLock;

    pub(crate) fn empty_built_in_catalog() -> &'static BuiltInInstrumentCatalog {
        static CATALOG: OnceLock<BuiltInInstrumentCatalog> = OnceLock::new();
        CATALOG.get_or_init(|| {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default();
            let root = std::env::temp_dir().join(format!(
                "riffra-score-empty-builtins-{}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&root).unwrap();
            fs::write(
                root.join("manifest.json"),
                br#"{"sourceRelease":"vtest","presets":[]}"#,
            )
            .unwrap();
            BuiltInInstrumentCatalog::load(root).unwrap()
        })
    }

    /// Loads a catalog whose only preset, `TEST-001`, plays `definition`.
    pub(crate) fn built_in_catalog(root: &Path, definition: &str) -> BuiltInInstrumentCatalog {
        let resources = root.join("built-ins");
        fs::create_dir_all(resources.join("preset")).unwrap();
        fs::write(resources.join("preset").join("definition.json"), definition).unwrap();
        let manifest = json!({
            "sourceRelease": "test",
            "presets": [{
                "id": "TEST-001", "name": "Test", "category": "Test", "tags": ["test"],
                "recommendedRange": {"minMidi": 0, "maxMidi": 127},
                "preview": {"tempoBpm": 120.0, "ticksPerBeat": 480,
                    "timeSignature": {"numerator": 4, "denominator": 4},
                    "lengthTicks": 1920,
                    "notes": [{"tick": 0, "durationTicks": 480, "note": 60, "velocity": 100}]},
                "definitionPath": "preset/definition.json", "resourceBasePath": "preset"
            }]
        });
        fs::write(resources.join("manifest.json"), manifest.to_string()).unwrap();
        BuiltInInstrumentCatalog::load(&resources).unwrap()
    }
    /// Resolves definitions whose text already is the report an inspection returns.
    pub(crate) fn self_describing_definitions<'a>(
        catalog: &'a BuiltInInstrumentCatalog,
        data_root: &'a Path,
    ) -> InstrumentDefinitions<'a> {
        InstrumentDefinitions::with_inspector(
            catalog,
            data_root,
            Box::new(|definition| {
                let text = fs::read_to_string(definition).map_err(|error| error.to_string())?;
                serde_json::from_str(&text).map_err(|error| error.to_string())
            }),
        )
    }

    /// Registers the VST3 plugins the test Scores name.
    pub(crate) fn plugin_catalog(root: &Path) {
        let entries = [
            ("Synth", PluginRole::Instrument),
            ("Bass", PluginRole::Instrument),
            ("Drums", PluginRole::Instrument),
            ("EQ", PluginRole::Effect),
        ]
        .into_iter()
        .map(|(name, role)| {
            let path = root.join(format!("{name}.vst3"));
            fs::create_dir_all(&path).unwrap();
            PluginEntry {
                id: name.into(),
                name: name.into(),
                vendor: None,
                version: None,
                identifier: Some(format!("{name}-class")),
                format: PluginFormat::Vst3,
                role: Some(role),
                path: path.to_string_lossy().into_owned(),
                bundle: true,
                modified_at_ms: None,
                scan_state: PluginScanState::Validated,
                realtime_warm_up_seconds: None,
                plays_own_score: false,
            }
        })
        .collect();
        riffra_catalog::plugins::catalog::save(
            root,
            &ScanReport {
                root: root.to_string_lossy().into_owned(),
                started_at_ms: 0,
                finished_at_ms: 0,
                plugins: entries,
                issues: Vec::new(),
            },
        )
        .unwrap();
    }
}
