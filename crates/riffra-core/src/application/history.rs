use crate::domain::session::CreativeSession;
use std::sync::Arc;

const HISTORY_LIMIT: usize = 40;

#[derive(Default)]
pub(crate) struct History {
    undo: Vec<Arc<CreativeSession>>,
    redo: Vec<Arc<CreativeSession>>,
}

impl History {
    pub(crate) fn record(&mut self, previous: Arc<CreativeSession>) {
        self.undo.push(previous);
        if self.undo.len() > HISTORY_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub(crate) fn take_undo(&mut self) -> Option<Arc<CreativeSession>> {
        self.undo.pop()
    }

    pub(crate) fn take_redo(&mut self) -> Option<Arc<CreativeSession>> {
        self.redo.pop()
    }

    pub(crate) fn push_redo(&mut self, session: Arc<CreativeSession>) {
        self.redo.push(session);
        if self.redo.len() > HISTORY_LIMIT {
            self.redo.remove(0);
        }
    }

    pub(crate) fn push_undo(&mut self, session: Arc<CreativeSession>) {
        self.undo.push(session);
        if self.undo.len() > HISTORY_LIMIT {
            self.undo.remove(0);
        }
    }

    pub(crate) fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    pub(crate) fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub(crate) fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub(crate) fn sessions(&self) -> impl Iterator<Item = &CreativeSession> {
        self.undo
            .iter()
            .chain(&self.redo)
            .map(std::convert::AsRef::as_ref)
    }
}
