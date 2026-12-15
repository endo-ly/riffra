//! The compiled Score document a Project is linked to.

use crate::score;
use crate::score_yaml::export::{ticks, to_quarters};
use riffra_core::CreativeSession;
use serde_json::Value;
use std::sync::{Arc, Mutex, OnceLock};

/// Number of compiled Score bodies kept for reuse, one per revision of a diff.
const CACHED_SCORES: usize = 2;

type LinkedCache = Mutex<Vec<(Arc<str>, Arc<LinkedScore>)>>;

static LINKED_CACHE: OnceLock<LinkedCache> = OnceLock::new();

fn cache() -> &'static LinkedCache {
    LINKED_CACHE.get_or_init(|| Mutex::new(Vec::new()))
}

/// Original Score declarations the Session cannot reconstruct.
pub(crate) struct LinkedScore {
    document: Value,
    plan: score::ScorePlan,
}

/// Why a linked Score document could not be compiled.
pub(crate) type CompileError = score::Error;

impl LinkedScore {
    /// Compiles the Score document the Session is linked to, reusing the
    /// cached compilation when the Score YAML text is unchanged.
    ///
    /// # Errors
    ///
    /// Returns the syntax or validation error of the linked Score YAML.
    pub(crate) fn load(session: &CreativeSession) -> Result<Option<Arc<Self>>, CompileError> {
        let Some(source) = session.score_source.as_ref() else {
            return Ok(None);
        };
        load_yaml(&source.yaml).map(Some)
    }

    /// Returns the Score form occurrence matching one section start.
    pub(crate) fn occurrence(
        &self,
        name: &str,
        start_tick: u64,
        ppq: u32,
    ) -> Option<&score::Occurrence> {
        self.plan.sections.iter().find(|occurrence| {
            occurrence.section == name
                && ticks(
                    &to_quarters(occurrence.start_tick, u32::from(self.plan.ticks_per_beat)),
                    ppq,
                ) == Some(start_tick)
        })
    }

    /// Returns a raw Score field, following no inheritance.
    pub(crate) fn field(&self, path: &[&str]) -> Option<&Value> {
        let mut value = &self.document;
        for key in path {
            value = value.get(key)?;
        }
        Some(value)
    }

    /// Returns the compiled Score plan.
    pub(crate) fn plan(&self) -> &score::ScorePlan {
        &self.plan
    }
}

fn load_yaml(yaml: &str) -> Result<Arc<LinkedScore>, CompileError> {
    if let Ok(mut guard) = cache().lock()
        && let Some(index) = guard.iter().position(|(text, _)| &**text == yaml)
    {
        let cached = guard.remove(index);
        let linked = Arc::clone(&cached.1);
        guard.insert(0, cached);
        return Ok(linked);
    }
    let (document, plan) = score::compile_with_document(yaml)?;
    let linked = Arc::new(LinkedScore { document, plan });
    if let Ok(mut guard) = cache().lock() {
        guard.insert(0, (Arc::from(yaml), Arc::clone(&linked)));
        guard.truncate(CACHED_SCORES);
    }
    Ok(linked)
}
