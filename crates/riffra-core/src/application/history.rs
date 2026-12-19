use crate::domain::CreativeSession;
use crate::domain::revision::{
    CACHED_REVISION_RADIUS, COALESCE_WINDOW_MS, HISTORY_LIMIT, HistoryIndex, RevisionMeta,
    RevisionNumber,
};
use std::collections::BTreeMap;
use std::sync::Arc;

/// The revision line of one Project and the songs of the revisions near it.
///
/// Every operation that changes the line first computes the new index without
/// touching `self`, so the caller can persist it before adopting it.
pub(crate) struct History {
    index: HistoryIndex,
    cache: BTreeMap<RevisionNumber, Arc<CreativeSession>>,
}

impl History {
    /// Opens a history whose head and score base songs are already read.
    pub(crate) fn open(
        index: HistoryIndex,
        head: Arc<CreativeSession>,
        score_base: Option<Arc<CreativeSession>>,
    ) -> Self {
        let mut history = Self {
            index,
            cache: BTreeMap::new(),
        };
        if let (Some(meta), Some(session)) = (&history.index.score_base, score_base) {
            history.cache.insert(meta.number, session);
        }
        history.cache.insert(history.index.head().number, head);
        history
    }

    pub(crate) fn index(&self) -> &HistoryIndex {
        &self.index
    }

    pub(crate) fn can_undo(&self) -> bool {
        self.index.cursor > 0
    }

    pub(crate) fn can_redo(&self) -> bool {
        self.index.cursor + 1 < self.index.entries.len()
    }

    /// Returns the song of a revision whose song is in memory.
    pub(crate) fn cached(&self, number: RevisionNumber) -> Option<&Arc<CreativeSession>> {
        self.cache.get(&number)
    }

    /// Returns the song of the score base revision.
    pub(crate) fn score_base_session(&self) -> Option<&Arc<CreativeSession>> {
        self.index
            .score_base
            .as_ref()
            .and_then(|meta| self.cache.get(&meta.number))
    }

    /// Returns whether `number` is on the line or is the score base.
    pub(crate) fn contains(&self, number: RevisionNumber) -> bool {
        self.index
            .entries
            .iter()
            .any(|entry| entry.number == number)
            || self
                .index
                .score_base
                .as_ref()
                .is_some_and(|meta| meta.number == number)
    }

    /// Returns the index after `meta` becomes the head.
    ///
    /// The Redo side leaves the line, and the old head leaves it too when it
    /// carries the same coalesce key, origin, and a recent time and is not the
    /// score base. `linked` tells whether the new song links a Score file;
    /// the score base only exists while it does. `score_base` makes the new
    /// revision the score base.
    pub(crate) fn pushed(
        &self,
        meta: RevisionMeta,
        linked: bool,
        score_base: bool,
        replace_head: Option<RevisionNumber>,
    ) -> HistoryIndex {
        let mut index = self.index.clone();
        index.entries.truncate(index.cursor + 1);
        let head = index.head();
        let replaces_head = replace_head == Some(head.number)
            && index
                .score_base
                .as_ref()
                .is_none_or(|base| base.number != head.number);
        let coalesces = head.coalesce.is_some()
            && head.coalesce == meta.coalesce
            && head.origin == meta.origin
            && meta.created_at_ms.saturating_sub(head.created_at_ms) <= COALESCE_WINDOW_MS
            && index
                .score_base
                .as_ref()
                .is_none_or(|base| base.number != head.number);
        if coalesces || replaces_head {
            index.entries.pop();
        }
        index.next_number = meta.number + 1;
        if !linked {
            index.score_base = None;
        } else if score_base {
            index.score_base = Some(meta.clone());
        }
        index.entries.push(meta);
        let excess = index.entries.len().saturating_sub(HISTORY_LIMIT);
        index.entries.drain(..excess);
        index.cursor = index.entries.len() - 1;
        if linked && !score_base && index.score_base.is_none() {
            index.score_base = HistoryIndex::derive_score_base(&index.entries, true);
        }
        index
    }

    /// Returns the index after the head moves to the revision at `cursor`.
    pub(crate) fn moved(&self, cursor: usize) -> HistoryIndex {
        HistoryIndex {
            cursor,
            ..self.index.clone()
        }
    }

    /// Returns the index after the head becomes the score base.
    pub(crate) fn with_head_as_score_base(&self) -> HistoryIndex {
        HistoryIndex {
            score_base: Some(self.index.head().clone()),
            ..self.index.clone()
        }
    }

    /// Adopts a persisted index, whose head revision has the song `head`, and
    /// drops the songs that are no longer near the head or the score base.
    pub(crate) fn adopt(&mut self, index: HistoryIndex, head: Arc<CreativeSession>) {
        self.index = index;
        self.cache.insert(self.index.head().number, head);
        let first = self.index.cursor.saturating_sub(CACHED_REVISION_RADIUS);
        let near = self
            .index
            .entries
            .iter()
            .skip(first)
            .take(self.index.cursor - first + CACHED_REVISION_RADIUS + 1)
            .map(|entry| entry.number)
            .collect::<Vec<_>>();
        let score_base = self.index.score_base.as_ref().map(|meta| meta.number);
        self.cache
            .retain(|number, _| near.contains(number) || Some(*number) == score_base);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::revision::Origin;

    fn meta(
        number: RevisionNumber,
        at: u64,
        origin: Origin,
        coalesce: Option<&str>,
    ) -> RevisionMeta {
        RevisionMeta {
            number,
            created_at_ms: at,
            origin,
            action: "test".into(),
            coalesce: coalesce.map(str::to_owned),
            project_name: None,
        }
    }

    fn history_of(entries: Vec<RevisionMeta>, cursor: usize) -> History {
        let next_number = entries.last().unwrap().number + 1;
        let index = HistoryIndex {
            entries,
            cursor,
            score_base: None,
            next_number,
        };
        let head = Arc::new(CreativeSession::new(0));
        History::open(index, head, None)
    }

    fn numbers(index: &HistoryIndex) -> Vec<RevisionNumber> {
        index.entries.iter().map(|entry| entry.number).collect()
    }

    #[test]
    fn pushing_drops_the_redo_side_and_numbers_the_new_head() {
        // Arrange
        let history = history_of(
            (1..=4).map(|n| meta(n, n, Origin::Person, None)).collect(),
            1,
        );

        // Act
        let index = history.pushed(meta(5, 10, Origin::Person, None), false, false, None);

        // Assert
        assert_eq!(numbers(&index), [1, 2, 5]);
        assert_eq!(index.cursor, 2);
        assert_eq!(index.next_number, 6);
    }

    #[test]
    fn pushing_past_the_limit_drops_the_oldest_and_keeps_the_cursor_on_the_head() {
        // Arrange
        let first = HISTORY_LIMIT as u64;
        let history = history_of(
            (1..=first)
                .map(|n| meta(n, n, Origin::Person, None))
                .collect(),
            HISTORY_LIMIT - 1,
        );

        // Act
        let index = history.pushed(
            meta(first + 1, 10_000, Origin::Person, None),
            false,
            false,
            None,
        );

        // Assert
        assert_eq!(index.entries.len(), HISTORY_LIMIT);
        assert_eq!(index.entries[0].number, 2);
        assert_eq!(index.head().number, first + 1);
    }

    #[test]
    fn a_commit_merges_with_the_head_only_when_every_condition_holds() {
        // Arrange
        let head = meta(1, 1_000, Origin::Person, Some("plugin:a"));
        let history = history_of(vec![head.clone()], 0);
        let merged = meta(
            2,
            1_000 + COALESCE_WINDOW_MS,
            Origin::Person,
            Some("plugin:a"),
        );
        let other_key = meta(2, 1_001, Origin::Person, Some("plugin:b"));
        let no_key = meta(2, 1_001, Origin::Person, None);
        let other_origin = meta(2, 1_001, Origin::Agent, Some("plugin:a"));
        let late = meta(
            2,
            1_001 + COALESCE_WINDOW_MS,
            Origin::Person,
            Some("plugin:a"),
        );

        // Act and assert
        assert_eq!(numbers(&history.pushed(merged, false, false, None)), [2]);
        for separate in [other_key, no_key, other_origin, late] {
            assert_eq!(
                numbers(&history.pushed(separate, false, false, None)),
                [1, 2]
            );
        }
    }

    #[test]
    fn an_explicit_replacement_merges_only_into_the_named_head() {
        // Arrange
        let history = history_of(
            vec![
                meta(1, 1, Origin::Person, None),
                meta(2, 2, Origin::Person, None),
            ],
            1,
        );

        // Act
        let replaced = history.pushed(meta(3, 3, Origin::Person, None), false, false, Some(2));
        let stale = history.pushed(meta(3, 3, Origin::Person, None), false, false, Some(1));

        // Assert
        assert_eq!(numbers(&replaced), [1, 3]);
        assert_eq!(replaced.head().number, 3);
        assert_eq!(numbers(&stale), [1, 2, 3]);
    }

    #[test]
    fn a_head_that_is_the_score_base_does_not_merge() {
        // Arrange
        let head = meta(1, 1_000, Origin::Person, Some("plugin:a"));
        let mut history = history_of(vec![head.clone()], 0);
        let index = HistoryIndex {
            score_base: Some(head),
            ..history.index().clone()
        };
        history.adopt(index, Arc::new(CreativeSession::new(0)));

        // Act
        let index = history.pushed(
            meta(2, 1_001, Origin::Person, Some("plugin:a")),
            true,
            false,
            None,
        );

        // Assert
        assert_eq!(numbers(&index), [1, 2]);
    }

    #[test]
    fn the_score_base_survives_leaving_the_line_and_ends_with_the_link() {
        // Arrange
        let base = meta(1, 1, Origin::ScoreFile, None);
        let mut history = history_of(vec![base.clone(), meta(2, 2, Origin::Person, None)], 1);
        let index = HistoryIndex {
            score_base: Some(base.clone()),
            ..history.index().clone()
        };
        history.adopt(index, Arc::new(CreativeSession::new(0)));

        // Act
        let undone = history.moved(0);
        let pushed = history.pushed(meta(3, 3, Origin::Person, None), true, false, None);
        let unlinked = history.pushed(meta(3, 3, Origin::Person, None), false, false, None);

        // Assert
        assert_eq!(undone.score_base, Some(base.clone()));
        assert_eq!(pushed.score_base, Some(base));
        assert_eq!(unlinked.score_base, None);
    }

    #[test]
    fn only_the_revisions_near_the_head_and_the_score_base_keep_their_song() {
        // Arrange
        let total = 3 * CACHED_REVISION_RADIUS as u64;
        let entries = (1..=total)
            .map(|n| meta(n, n, Origin::Person, None))
            .collect::<Vec<_>>();
        let mut history = history_of(entries.clone(), 0);
        let session = Arc::new(CreativeSession::new(0));
        for number in 1..=total {
            history.cache.insert(number, Arc::clone(&session));
        }
        let index = HistoryIndex {
            entries: entries.clone(),
            cursor: 2 * CACHED_REVISION_RADIUS,
            score_base: Some(entries[0].clone()),
            next_number: total + 1,
        };

        // Act
        history.adopt(index, Arc::clone(&session));

        // Assert
        let kept = history.cache.keys().copied().collect::<Vec<_>>();
        let head = 2 * CACHED_REVISION_RADIUS as u64 + 1;
        let mut expected = vec![1];
        expected.extend(head - CACHED_REVISION_RADIUS as u64..=total);
        assert_eq!(kept, expected);
    }
}
