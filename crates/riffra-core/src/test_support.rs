//! Scaffolding for the unit tests of this crate.

use crate::domain::revision::{CommitSource, Origin};

/// Returns the commit source of an edit a test applies.
pub(crate) fn commit_source() -> CommitSource {
    CommitSource::new(Origin::Agent, "test")
}
