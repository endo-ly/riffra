//! Revisions of a Project's song and the history that orders them.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Number of one revision, unique within its Project and never reused.
pub type RevisionNumber = u64;

/// Most revisions one history keeps on its line.
pub const HISTORY_LIMIT: usize = 200;

/// Longest gap, in milliseconds, between commits that may merge into one revision.
pub const COALESCE_WINDOW_MS: u64 = 1_500;

/// Number of revisions on each side of the head whose song stays in memory.
pub const CACHED_REVISION_RADIUS: usize = 20;

/// Who made a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum Origin {
    /// Desktop, including plugin editors and recording.
    Person,
    /// MCP and CLI.
    Agent,
    /// Built from the linked Score file.
    ScoreFile,
}

/// The source of one commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitSource {
    pub origin: Origin,
    /// Control command name or internal operation name, such as `track.update`.
    pub action: String,
    /// Commits with the same key may be merged into one revision.
    pub coalesce: Option<String>,
    /// When the current head is this revision, the new revision replaces it
    /// on the history line instead of appending a second undo step.
    pub replace_head: Option<RevisionNumber>,
}

impl CommitSource {
    /// Creates the source of one commit that is not merged with another.
    pub fn new(origin: Origin, action: impl Into<String>) -> Self {
        Self {
            origin,
            action: action.into(),
            coalesce: None,
            replace_head: None,
        }
    }
}

/// Metadata of one revision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RevisionMeta {
    pub number: RevisionNumber,
    pub created_at_ms: u64,
    pub origin: Origin,
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub coalesce: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_name: Option<String>,
}

/// The linear revision history of one Project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct HistoryIndex {
    /// Revisions on the line, oldest first.
    pub entries: Vec<RevisionMeta>,
    /// Index of the head revision in `entries`.
    pub cursor: usize,
    /// Revision whose Score body matches the linked Score file.
    pub score_base: Option<RevisionMeta>,
    pub next_number: RevisionNumber,
}

impl HistoryIndex {
    /// Starts a history whose only revision is `first`.
    pub fn starting_at(first: RevisionMeta) -> Self {
        Self {
            next_number: first.number + 1,
            entries: vec![first],
            cursor: 0,
            score_base: None,
        }
    }

    /// Checks that the line is non-empty, ordered, and addressed by the cursor.
    ///
    /// # Errors
    /// Returns a description of the first violated rule.
    pub fn validate(&self) -> Result<(), String> {
        let Some(last) = self.entries.last() else {
            return Err("history has no revision".into());
        };
        if self.cursor >= self.entries.len() {
            return Err("history cursor is out of range".into());
        }
        if self
            .entries
            .windows(2)
            .any(|pair| pair[0].number >= pair[1].number)
        {
            return Err("history revisions are not in ascending order".into());
        }
        if self.next_number <= last.number {
            return Err("history next number is already used".into());
        }
        Ok(())
    }

    /// Returns the revision the Project is at.
    pub fn head(&self) -> &RevisionMeta {
        &self.entries[self.cursor]
    }

    /// Derives the score base of a line from its entries: none while the head
    /// is not linked to a Score file, otherwise the newest revision built from
    /// that file.
    pub fn derive_score_base(
        entries: &[RevisionMeta],
        head_is_linked: bool,
    ) -> Option<RevisionMeta> {
        if !head_is_linked {
            return None;
        }
        entries
            .iter()
            .rev()
            .find(|entry| entry.origin == Origin::ScoreFile)
            .cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(number: RevisionNumber, origin: Origin) -> RevisionMeta {
        RevisionMeta {
            number,
            created_at_ms: number,
            origin,
            action: "test".into(),
            coalesce: None,
            project_name: None,
        }
    }

    #[test]
    fn derived_score_base_is_the_newest_score_revision_only_while_linked() {
        let entries = [
            meta(1, Origin::ScoreFile),
            meta(2, Origin::Person),
            meta(3, Origin::ScoreFile),
        ];

        assert_eq!(
            HistoryIndex::derive_score_base(&entries, true),
            Some(entries[2].clone())
        );
        assert_eq!(HistoryIndex::derive_score_base(&entries, false), None);
    }
}
