//! The Riffra Score language and its YAML interchange format.
//!
//! [`score`] is the compiler: it parses a Score document and expands it
//! into a resolved plan. [`score_yaml`] converts between that plan and the
//! canonical production state, reading and writing Score song folders.

pub mod output;
pub mod params;
pub(crate) fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

pub mod score;
pub mod score_yaml;

#[cfg(test)]
pub(crate) mod test_support {
    use riffra_catalog::instrument::BuiltInInstrumentCatalog;
    use std::fs;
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
}
