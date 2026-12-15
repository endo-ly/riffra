//! Session lifecycle application operations.

mod inspection;

pub use inspection::{
    ClipInspection, EffectInspection, InspectionCounts, InspectionSelection, InstrumentInspection,
    InstrumentSourceKind, MusicalMarkerView, MusicalRangeInspection, ProjectInspection,
    SessionInspection, SessionInspectionQuery, TrackInspection, inspect_canonical_state,
};

use super::*;

impl<'a, S> Application<'a, S>
where
    S: ProjectStorage + ?Sized,
{
    /// Moves the head one revision back.
    pub fn undo(&mut self) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.core.undo(self.storage)
    }

    /// Moves the head one revision forward.
    pub fn redo(&mut self) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.core.redo(self.storage)
    }

    /// Commits the song of a revision on the line, or of the score base, as a
    /// new revision.
    ///
    /// # Errors
    /// Returns an error when the revision is not in the history, cannot be
    /// read, or the new revision cannot be persisted.
    pub fn restore(
        &mut self,
        revision: crate::domain::revision::RevisionNumber,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.core.restore(self.storage, &self.source, revision)
    }

    /// Returns the current Core-owned history capabilities.
    pub fn history_state(&self) -> Result<crate::HistoryState, ApplicationError> {
        Ok(self.core.history_state())
    }

    /// Returns the canonical production snapshot.
    pub fn get_session(&self) -> Result<Arc<CreativeSession>, ApplicationError> {
        Ok(Arc::clone(&self.core.snapshot().session))
    }

    /// Commits a song built from the linked Score file as the score base.
    ///
    /// # Errors
    /// Returns an error when the candidate is invalid, references an
    /// unregistered Asset, or cannot be persisted.
    pub fn commit_score(
        &mut self,
        candidate: CreativeSession,
        action: &str,
    ) -> Result<(), ApplicationError> {
        self.core
            .commit_score(self.storage, candidate, action)
            .map(drop)
    }

    /// Makes the current revision the score base.
    ///
    /// # Errors
    /// Returns an error when the history cannot be persisted.
    pub fn adopt_head_as_score_base(&mut self) -> Result<(), ApplicationError> {
        self.core.adopt_head_as_score_base(self.storage)
    }

    /// Updates session-wide settings.
    pub fn update_session_settings(
        &mut self,
        patch: SessionSettingsPatch,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit(|session, work| {
            if let Some(mixdown) = patch.mixdown {
                let settings = mixdown.applied_to(&session.settings.mixdown);
                settings
                    .validate()
                    .map_err(ApplicationError::InvalidCommand)?;
                session.settings.mixdown = settings;
            }
            if let Some(render) = patch.render {
                let render = render.applied_to(&work.render);
                render
                    .validate()
                    .map_err(ApplicationError::InvalidCommand)?;
                work.render = render;
            }
            if let Some(project_name) = patch.project_name {
                session.project_name = project_name
                    .map(|value| value.trim().chars().take(160).collect::<String>())
                    .filter(|value| !value.is_empty());
            }
            if let Some(master_db) = patch.master_db {
                session.settings.master_db = crate::SessionSettings::normalize_master_db(master_db)
                    .map_err(ApplicationError::InvalidCommand)?;
            }
            if let Some(loop_enabled) = patch.loop_enabled {
                work.loop_range.enabled = loop_enabled;
            }
            if let Some(count_in_beats) = patch.count_in_beats {
                work.count_in_beats = count_in_beats.min(8);
            }
            if let Some(metronome_enabled) = patch.metronome_enabled {
                work.metronome_enabled = metronome_enabled;
            }
            if let Some(metronome_sound) = patch.metronome_sound {
                work.metronome_sound = metronome_sound;
            }
            if let Some(note) = patch.note {
                work.note = note;
            }
            Ok(())
        })
    }
}
