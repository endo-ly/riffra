//! The compiled Score document a Project is linked to.

use crate::score;
use crate::score_yaml::export::{ticks, to_quarters};
use riffra_core::CreativeSession;
use serde_json::Value;
use std::sync::{Arc, Mutex, OnceLock};

type LinkedCache = Mutex<Option<(String, Arc<LinkedScore>)>>;

static LINKED_CACHE: OnceLock<LinkedCache> = OnceLock::new();

fn cache() -> &'static LinkedCache {
    LINKED_CACHE.get_or_init(|| Mutex::new(None))
}

/// Original Score declarations the Session cannot reconstruct.
pub(crate) struct LinkedScore {
    document: Value,
    plan: score::ScorePlan,
}

impl LinkedScore {
    /// Compiles the Score document the Session is linked to, reusing the
    /// cached compilation when the Score YAML text is unchanged.
    pub(crate) fn load(session: &CreativeSession) -> Option<Arc<Self>> {
        let yaml = &session.score_source.as_ref()?.yaml;
        load_yaml(yaml)
    }

    /// Pre-compiles the linked Score on a background thread so read paths like
    /// Showcase open without blocking on Score compilation.
    pub(crate) fn warm(session: &CreativeSession) {
        if cfg!(test) {
            return;
        }
        let Some(yaml) = session
            .score_source
            .as_ref()
            .map(|source| source.yaml.clone())
        else {
            return;
        };
        if let Ok(guard) = cache().lock()
            && guard.as_ref().is_some_and(|(cached, _)| cached == &yaml)
        {
            return;
        }
        let _ = std::thread::Builder::new()
            .name("linked-score-warm".into())
            .spawn(move || {
                let _ = load_yaml(&yaml);
            });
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

fn load_yaml(yaml: &str) -> Option<Arc<LinkedScore>> {
    if let Ok(guard) = cache().lock()
        && let Some((cached, linked)) = guard.as_ref()
        && cached == yaml
    {
        return Some(Arc::clone(linked));
    }
    let (document, plan) = score::compile_with_document(yaml).ok()?;
    let linked = Arc::new(LinkedScore { document, plan });
    if let Ok(mut guard) = cache().lock() {
        *guard = Some((yaml.to_owned(), Arc::clone(&linked)));
    }
    Some(linked)
}
