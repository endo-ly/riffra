use crate::application::history::History;
use crate::domain::revision::{CommitSource, HistoryIndex, Origin, RevisionMeta, RevisionNumber};
use crate::domain::{CreativeSession, WorkState};
use crate::errors::ApplicationError;
use crate::ports::{LoadedProject, ProjectStorage};
use serde::{Deserialize, Serialize};
use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use ts_rs::TS;

/// A consistent canonical session snapshot and its Core projection sequence.
#[derive(Clone, Debug)]
pub struct CanonicalSnapshot {
    /// Canonical production state at the capture boundary, shared with the
    /// revision history and published states that still hold it.
    pub session: Arc<CreativeSession>,
    /// Work state at the capture boundary.
    pub work: Arc<WorkState>,
    /// Sequence assigned by the Core commit boundary.
    pub sequence: u64,
}

/// Canonical production state and the history capabilities at one revision.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CanonicalState {
    /// Identity of the project owning this revision.
    pub project_id: String,
    /// Canonical production state at the revision boundary.
    pub session: CreativeSession,
    /// Work state at the revision boundary.
    pub work: WorkState,
    /// Process-local canonical commit revision.
    pub sequence: u64,
    /// Undo/Redo capabilities and the score base for this revision.
    pub history: HistoryState,
}

/// A Core-produced candidate that can be inspected by an external runtime and
/// later committed without recreating the production edit in an adapter.
pub struct PreparedSession {
    session: CreativeSession,
    work: WorkState,
    expected_sequence: u64,
}

impl PreparedSession {
    /// Builds a validated candidate from a consistent canonical snapshot.
    ///
    /// # Errors
    /// Returns an error when editing or session validation fails.
    pub fn from_snapshot(
        snapshot: &CanonicalSnapshot,
        edit: impl FnOnce(&mut CreativeSession, &mut WorkState) -> Result<(), ApplicationError>,
    ) -> Result<Self, ApplicationError> {
        let mut session = (*snapshot.session).clone();
        let mut work = (*snapshot.work).clone();
        edit(&mut session, &mut work)?;
        let (session, work) = validate_pair(session, work)?;
        Ok(Self::new(session, work, snapshot.sequence))
    }

    pub(crate) fn new(session: CreativeSession, work: WorkState, expected_sequence: u64) -> Self {
        Self {
            session,
            work,
            expected_sequence,
        }
    }

    /// Returns the exact candidate that an external runtime should validate.
    pub fn session(&self) -> &CreativeSession {
        &self.session
    }

    /// Returns the work state that accompanies the candidate.
    pub fn work(&self) -> &WorkState {
        &self.work
    }

    /// Returns the canonical sequence from which this candidate was derived.
    pub fn sequence(&self) -> u64 {
        self.expected_sequence
    }
}

/// Read-only history capabilities exposed to a host UI.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct HistoryState {
    /// Whether an undo operation can be performed.
    pub can_undo: bool,
    /// Whether a redo operation can be performed.
    pub can_redo: bool,
    /// The revision the Project is at.
    pub head: RevisionMeta,
    /// The revision whose Score body matches the linked Score file.
    pub score_base: Option<RevisionMeta>,
    /// Whether the Score-owned part of the head differs from the score base.
    pub unreflected: bool,
}

/// Canonical state and revision history for one project.
pub struct AppCore {
    project_id: String,
    snapshot: Arc<CanonicalSnapshot>,
    history: History,
}

impl AppCore {
    /// Opens the canonical state of one project from its stored history, at
    /// the supplied sequence.
    pub fn open(project_id: String, loaded: LoadedProject, sequence: u64) -> Self {
        let head = Arc::new(loaded.head);
        let score_base = match &loaded.index.score_base {
            Some(meta) if meta.number == loaded.index.head().number => Some(Arc::clone(&head)),
            Some(_) => loaded.score_base.map(Arc::new),
            None => None,
        };
        Self {
            project_id,
            snapshot: Arc::new(CanonicalSnapshot {
                session: Arc::clone(&head),
                work: Arc::new(loaded.work),
                sequence,
            }),
            history: History::open(loaded.index, head, score_base),
        }
    }

    /// Creates a core over `session` whose history holds that song alone.
    ///
    /// Nothing of it is ever stored. It is the place to build a candidate
    /// that the project's own core commits afterwards.
    pub fn detached(
        project_id: String,
        session: CreativeSession,
        work: WorkState,
        sequence: u64,
    ) -> Self {
        let first = RevisionMeta {
            number: 1,
            created_at_ms: session.updated_at_ms,
            origin: Origin::Person,
            action: "detached".into(),
            coalesce: None,
            project_name: session.project_name.clone(),
        };
        let loaded = LoadedProject {
            index: HistoryIndex::starting_at(first),
            head: session,
            score_base: None,
            work,
            recovered: false,
        };
        Self::open(project_id, loaded, sequence)
    }

    /// Returns the identity of this project.
    pub fn project_id(&self) -> &str {
        &self.project_id
    }

    /// Captures the current committed session, work state, and sequence.
    pub fn snapshot(&self) -> Arc<CanonicalSnapshot> {
        Arc::clone(&self.snapshot)
    }

    /// Captures canonical state and history at the same revision.
    pub fn canonical_state(&self) -> CanonicalState {
        CanonicalState {
            project_id: self.project_id.clone(),
            session: (*self.snapshot.session).clone(),
            work: (*self.snapshot.work).clone(),
            sequence: self.snapshot.sequence,
            history: self.history_state(),
        }
    }

    /// Returns the Score YAML the score base revision was built from.
    pub fn score_base_yaml(&self) -> Option<Arc<str>> {
        let source = self.history.score_base_session()?.score_source.as_ref()?;
        Some(Arc::clone(&source.yaml))
    }

    /// Returns the line of revisions and the score base.
    pub fn history_index(&self) -> &HistoryIndex {
        self.history.index()
    }

    pub(crate) fn history_state(&self) -> HistoryState {
        let index = self.history.index();
        let session = &self.snapshot.session;
        HistoryState {
            can_undo: self.history.can_undo(),
            can_redo: self.history.can_redo(),
            head: index.head().clone(),
            score_base: index.score_base.clone(),
            unreflected: is_linked(session)
                && self
                    .history
                    .score_base_session()
                    .is_some_and(|base| base.score_owned_difference(session).is_some()),
        }
    }

    pub(crate) fn commit<S: ProjectStorage + ?Sized>(
        &mut self,
        storage: &S,
        source: &CommitSource,
        edit: impl FnOnce(&mut CreativeSession, &mut WorkState) -> Result<(), ApplicationError>,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        let mut session = (*self.snapshot.session).clone();
        let mut work = (*self.snapshot.work).clone();
        edit(&mut session, &mut work)?;
        self.commit_candidate(storage, source, session, work)
    }

    pub(crate) fn commit_prepared<S: ProjectStorage + ?Sized>(
        &mut self,
        storage: &S,
        source: &CommitSource,
        prepared: PreparedSession,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        if self.snapshot.sequence != prepared.expected_sequence {
            return Err(ApplicationError::Conflict {
                expected_sequence: prepared.expected_sequence,
                current_sequence: self.snapshot.sequence,
            });
        }
        self.commit_candidate(storage, source, prepared.session, prepared.work)
    }

    pub(crate) fn commit_merged<S: ProjectStorage + ?Sized>(
        &mut self,
        storage: &S,
        source: &CommitSource,
        base: &CreativeSession,
        candidate: CreativeSession,
        merge: impl FnOnce(&CreativeSession, &CreativeSession, CreativeSession) -> CreativeSession,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        let candidate = merge(&self.snapshot.session, base, candidate);
        self.commit_candidate(storage, source, candidate, (*self.snapshot.work).clone())
    }

    /// Commits a candidate session and work state.
    ///
    /// A candidate whose song and work state both equal the current ones
    /// changes nothing. A candidate that changes only the work state is saved
    /// and published without a new revision.
    pub(crate) fn commit_candidate<S: ProjectStorage + ?Sized>(
        &mut self,
        storage: &S,
        source: &CommitSource,
        candidate: CreativeSession,
        work: WorkState,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        let (mut candidate, work) = validate_pair(candidate, work)?;
        let song_changed = !self.is_unchanged(&mut candidate);
        let work_changed = work != *self.snapshot.work;
        if !song_changed && !work_changed {
            return Ok(Arc::clone(&self.snapshot.session));
        }
        if !song_changed {
            storage
                .write_work(&work)
                .map_err(application_error_from_port)?;
            let session = Arc::clone(&self.snapshot.session);
            self.exchange(Arc::clone(&session), work);
            return Ok(session);
        }
        storage
            .check_new_references(&self.snapshot.session, &candidate)
            .map_err(application_error_from_port)?;
        self.push_revision(storage, source, candidate, work, false)
    }

    /// Commits a song built from the linked Score file and makes it the score
    /// base. The work state only follows the new PPQ.
    ///
    /// A song equal to the current one adds no revision; the current revision
    /// becomes the score base instead.
    ///
    /// # Errors
    /// Returns an error when the candidate is invalid, references an
    /// unregistered Asset, or cannot be persisted.
    pub fn commit_score<S: ProjectStorage + ?Sized>(
        &mut self,
        storage: &S,
        candidate: CreativeSession,
        action: &str,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        let mut candidate = candidate
            .validate_and_normalize()
            .map_err(ApplicationError::InvalidSession)?;
        let work = self.reconcile_work(&candidate)?;
        storage
            .check_new_references(&self.snapshot.session, &candidate)
            .map_err(application_error_from_port)?;
        if self.is_unchanged(&mut candidate) {
            self.adopt_head_as_score_base(storage)?;
            return Ok(Arc::clone(&self.snapshot.session));
        }
        self.push_revision(
            storage,
            &CommitSource::new(Origin::ScoreFile, action),
            candidate,
            work,
            true,
        )
    }

    /// Makes the current revision the score base.
    ///
    /// # Errors
    /// Returns an error when the history cannot be persisted.
    pub fn adopt_head_as_score_base<S: ProjectStorage + ?Sized>(
        &mut self,
        storage: &S,
    ) -> Result<(), ApplicationError> {
        if !is_linked(&self.snapshot.session) {
            return Err(ApplicationError::InvalidCommand(
                "an unlinked Project has no score base".into(),
            ));
        }
        let is_score_base = self
            .history
            .index()
            .score_base
            .as_ref()
            .is_some_and(|base| base.number == self.history.index().head().number);
        if is_score_base {
            return Ok(());
        }
        let index = self.history.with_head_as_score_base();
        storage
            .write_history(&index)
            .map_err(application_error_from_port)?;
        let session = Arc::clone(&self.snapshot.session);
        self.history.adopt(index, Arc::clone(&session));
        self.exchange(session, (*self.snapshot.work).clone());
        Ok(())
    }

    /// Moves the head one revision back along the line.
    pub(crate) fn undo<S: ProjectStorage + ?Sized>(
        &mut self,
        storage: &S,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        let cursor = self
            .history
            .index()
            .cursor
            .checked_sub(1)
            .ok_or(ApplicationError::HistoryEmpty)?;
        self.move_head(storage, cursor)
    }

    /// Moves the head one revision forward along the line.
    pub(crate) fn redo<S: ProjectStorage + ?Sized>(
        &mut self,
        storage: &S,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        if !self.history.can_redo() {
            return Err(ApplicationError::HistoryEmpty);
        }
        let cursor = self.history.index().cursor + 1;
        self.move_head(storage, cursor)
    }

    /// Commits the song of a revision on the line, or of the score base, as a
    /// new revision. The references are not checked: the song was valid when
    /// it was committed, and a Project may return to it.
    ///
    /// # Errors
    /// Returns an error when the revision is not in the history, cannot be
    /// read, or the new revision cannot be persisted.
    pub fn restore<S: ProjectStorage + ?Sized>(
        &mut self,
        storage: &S,
        source: &CommitSource,
        number: RevisionNumber,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        let restored = self.revision(storage, number)?;
        let mut candidate = (*restored).clone();
        if self.is_unchanged(&mut candidate) {
            return Ok(Arc::clone(&self.snapshot.session));
        }
        let work = self.reconcile_work(&candidate)?;
        self.push_revision(storage, source, candidate, work, false)
    }

    /// Returns the song of a revision on the line or of the score base.
    ///
    /// # Errors
    /// Returns an error when the revision is not in the history or its
    /// document cannot be read or is invalid.
    pub fn revision<S: ProjectStorage + ?Sized>(
        &self,
        storage: &S,
        number: RevisionNumber,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        if !self.history.contains(number) {
            return Err(ApplicationError::InvalidCommand(format!(
                "revision {number} is not in the history"
            )));
        }
        if let Some(session) = self.history.cached(number) {
            return Ok(Arc::clone(session));
        }
        let session = storage
            .read_revision(number)
            .map_err(application_error_from_port)?
            .validate_and_normalize()
            .map_err(ApplicationError::InvalidSession)?;
        Ok(Arc::new(session))
    }

    fn move_head<S: ProjectStorage + ?Sized>(
        &mut self,
        storage: &S,
        cursor: usize,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        let number = self.history.index().entries[cursor].number;
        let session = self.revision(storage, number)?;
        let work = self.reconcile_work(&session)?;
        let index = self.history.moved(cursor);
        if work != *self.snapshot.work {
            storage
                .write_work(&work)
                .map_err(application_error_from_port)?;
        }
        storage
            .write_history(&index)
            .map_err(application_error_from_port)?;
        self.history.adopt(index, Arc::clone(&session));
        self.exchange(Arc::clone(&session), work);
        Ok(session)
    }

    /// Replaces the content of the current head revision without adding a
    /// history entry. Used for state that settles after a native operation
    /// whose revision is already the undo checkpoint.
    pub(crate) fn amend_head<S: ProjectStorage + ?Sized>(
        &mut self,
        storage: &S,
        edit: impl FnOnce(&mut CreativeSession, &mut WorkState) -> Result<(), ApplicationError>,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        let mut session = (*self.snapshot.session).clone();
        let mut work = (*self.snapshot.work).clone();
        edit(&mut session, &mut work)?;
        let (mut candidate, work) = validate_pair(session, work)?;
        if self.is_unchanged(&mut candidate) {
            return Ok(Arc::clone(&self.snapshot.session));
        }
        storage
            .check_new_references(&self.snapshot.session, &candidate)
            .map_err(application_error_from_port)?;
        let meta = self.history.index().head().clone();
        let session = Arc::new(candidate);
        storage
            .write_revision(&meta, &session)
            .map_err(application_error_from_port)?;
        storage
            .write_history(self.history.index())
            .map_err(application_error_from_port)?;
        self.history
            .adopt(self.history.index().clone(), Arc::clone(&session));
        self.exchange(session, work);
        Ok(Arc::clone(&self.snapshot.session))
    }

    /// Stores `candidate`, which differs from the head, as a new revision in
    /// the order the storage format requires: revision, work state, history.
    fn push_revision<S: ProjectStorage + ?Sized>(
        &mut self,
        storage: &S,
        source: &CommitSource,
        mut candidate: CreativeSession,
        work: WorkState,
        score_base: bool,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        candidate.updated_at_ms =
            next_update_timestamp(self.snapshot.session.updated_at_ms, candidate.updated_at_ms);
        let session = Arc::new(candidate);
        let meta = RevisionMeta {
            number: self.history.index().next_number,
            created_at_ms: session.updated_at_ms,
            origin: source.origin,
            action: source.action.clone(),
            coalesce: source.coalesce.clone(),
            project_name: session.project_name.clone(),
        };
        let index = self
            .history
            .pushed(meta.clone(), is_linked(&session), score_base);
        storage
            .write_revision(&meta, &session)
            .map_err(application_error_from_port)?;
        if work != *self.snapshot.work {
            storage
                .write_work(&work)
                .map_err(application_error_from_port)?;
        }
        storage
            .write_history(&index)
            .map_err(application_error_from_port)?;
        self.history.adopt(index, Arc::clone(&session));
        self.exchange(Arc::clone(&session), work);
        Ok(session)
    }

    /// Returns the current work state expressed in the session's PPQ and
    /// normalized against the song.
    fn reconcile_work(&self, session: &CreativeSession) -> Result<WorkState, ApplicationError> {
        let mut work = (*self.snapshot.work).clone();
        work.rescale_nearest(session.arrangement.timebase.ppq);
        work.validate_and_normalize(session)
            .map_err(ApplicationError::InvalidSession)
    }

    /// Whether the candidate holds the same content as the current Session.
    ///
    /// The revision counts edits rather than describing content, so an edit
    /// that changes nothing else is not a change: it is neither saved, nor
    /// dated, nor recorded in the history.
    fn is_unchanged(&self, candidate: &mut CreativeSession) -> bool {
        let revision = candidate.arrangement.revision;
        candidate.arrangement.revision = self.snapshot.session.arrangement.revision;
        let unchanged = *candidate == *self.snapshot.session;
        candidate.arrangement.revision = revision;
        unchanged
    }

    fn exchange(&mut self, session: Arc<CreativeSession>, work: WorkState) {
        self.snapshot = Arc::new(CanonicalSnapshot {
            session,
            work: Arc::new(work),
            sequence: self.snapshot.sequence + 1,
        });
    }
}

fn is_linked(session: &CreativeSession) -> bool {
    session
        .score_source
        .as_ref()
        .is_some_and(|source| source.path.is_some())
}

/// Validates a song and brings its work state to the song's PPQ and rules.
fn validate_pair(
    session: CreativeSession,
    mut work: WorkState,
) -> Result<(CreativeSession, WorkState), ApplicationError> {
    let session = session
        .validate_and_normalize()
        .map_err(ApplicationError::InvalidSession)?;
    work.rescale_nearest(session.arrangement.timebase.ppq);
    let work = work
        .validate_and_normalize(&session)
        .map_err(ApplicationError::InvalidSession)?;
    Ok((session, work))
}

fn next_update_timestamp(previous: u64, candidate: u64) -> u64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(previous);
    now.max(candidate).max(previous.saturating_add(1))
}

fn application_error_from_port(error: crate::ports::PortError) -> ApplicationError {
    match error {
        crate::ports::PortError::Storage(message) => ApplicationError::Storage(message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::asset::mint_asset_id;
    use crate::domain::{
        AudioClip, AudioClipMove, FrameRange, MidiClip, MidiNote, TimelineTick, Track,
        TrackInstrument, TrackKind,
    };
    use crate::test_support::{
        MemoryStorage, app_core, clip_id, commit_source, device_id, track_id,
    };

    #[test]
    fn commit_persists_and_records_history_with_the_same_revision() {
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));

        let initial = core.canonical_state();
        assert_eq!(initial.sequence, 0);
        assert!(!initial.history.can_undo && !initial.history.can_redo);

        core.application(&storage, commit_source())
            .add_track_with_created_ids("Main", TrackKind::Audio)
            .unwrap();

        let saved = storage.revision_writes();
        assert_eq!(saved, 1);

        let canonical = core.canonical_state();
        assert_eq!(canonical.project_id, "project:test");
        assert_eq!(canonical.sequence, 1);
        assert_eq!(canonical.session.arrangement.tracks.len(), 1);
        assert_eq!(canonical.session.session_id, initial.session.session_id);
        assert!(canonical.history.can_undo);
        assert!(!canonical.history.can_redo);

        core.undo(&storage).unwrap();

        let undone = core.canonical_state();
        assert_eq!(undone.sequence, 2);
        assert!(!undone.history.can_undo);
        assert!(undone.history.can_redo);
        assert!(undone.session.arrangement.tracks.is_empty());
    }

    fn linked_session() -> CreativeSession {
        let mut session = CreativeSession::new(1);
        session.project_name = Some("Linked".into());
        session.score_source = Some(crate::ScoreSource {
            file_name: "score.yaml".into(),
            yaml: "meta: {title: Linked}".into(),
            path: Some("/music/score.yaml".into()),
            bindings: Default::default(),
            production_inputs: Default::default(),
        });
        let mut track = Track::instrument(track_id("score:track:1"), "lead".into());
        track.instrument = Some(
            TrackInstrument::built_in(
                device_id("score:device:1"),
                "Lead".into(),
                "TEST-001".into(),
                "{}".into(),
            )
            .unwrap(),
        );
        track.score_instrument = Some("lead".into());
        session.arrangement.tracks.push(track);
        session.arrangement.midi_clips.push(MidiClip {
            id: clip_id("score:clip:1"),
            name: "lead".into(),
            track_id: track_id("score:track:1"),
            asset_id: None,
            start_tick: TimelineTick(0),
            duration_ticks: 1_920,
            notes: vec![MidiNote {
                lyric: None,
                id: "score:clip:1:0".into(),
                note: 60,
                start_tick: TimelineTick(0),
                duration_ticks: 480,
                velocity: 100,
                channel: 1,
            }],
            events: Vec::new(),
            instrument_control_events: Vec::new(),
            muted: false,
            loop_enabled: false,
            recording_take_id: None,
        });
        session
    }

    #[test]
    fn a_linked_project_accepts_a_score_owned_edit_and_becomes_unreflected() {
        // Arrange
        let storage = MemoryStorage::default();
        let mut core = app_core(linked_session());
        core.adopt_head_as_score_base(&storage).unwrap();
        let before = core.canonical_state();
        assert!(!before.history.unreflected);

        // Act
        let committed = core
            .commit(&storage, &commit_source(), |session, _work| {
                session.arrangement.midi_clips[0].notes[0].note = 62;
                Ok(())
            })
            .unwrap();

        // Assert
        assert_eq!(committed.arrangement.midi_clips[0].notes[0].note, 62);
        let after = core.canonical_state();
        assert_eq!(after.history.head.number, before.history.head.number + 1);
        assert_eq!(after.history.head.origin, Origin::Agent);
        assert!(after.history.unreflected);
        assert_eq!(storage.revision_writes(), 1);
    }

    #[test]
    fn a_score_commit_becomes_the_score_base_and_an_unchanged_one_adopts_the_head() {
        // Arrange
        let storage = MemoryStorage::default();
        let mut core = app_core(linked_session());
        let mut candidate = core.canonical_state().session;
        candidate.arrangement.midi_clips[0].notes[0].note = 67;

        // Act
        let rebuilt = core
            .commit_score(&storage, candidate, "score.rebuild")
            .unwrap();
        let after_rebuild = core.canonical_state();
        core.application(&storage, commit_source())
            .update_session_settings(crate::application::SessionSettingsPatch {
                note: Some("changes work only".into()),
                ..Default::default()
            })
            .unwrap();
        let unchanged = core
            .commit_score(&storage, (*rebuilt).clone(), "score.rebuild")
            .unwrap();

        // Assert
        assert_eq!(*unchanged, *rebuilt);
        let head = &after_rebuild.history.head;
        assert_eq!(
            (head.origin, head.action.as_str()),
            (Origin::ScoreFile, "score.rebuild")
        );
        assert_eq!(after_rebuild.history.score_base.as_ref(), Some(head));
        assert!(!after_rebuild.history.unreflected);
        assert_eq!(storage.revision_writes(), 1);
        assert_eq!(
            core.canonical_state().history.score_base.as_ref(),
            Some(head)
        );
    }

    #[test]
    fn an_unchanged_score_commit_moves_the_score_base_to_the_head() {
        // Arrange
        let storage = MemoryStorage::default();
        let mut core = app_core(linked_session());
        let head = core.canonical_state().session;
        assert_eq!(core.canonical_state().history.score_base, None);

        // Act
        core.commit_score(&storage, head, "score.rebuild").unwrap();

        // Assert
        let state = core.canonical_state();
        assert_eq!(state.history.score_base.as_ref(), Some(&state.history.head));
        assert_eq!(state.sequence, 1);
        assert_eq!(storage.revision_writes(), 0);
        assert_eq!(
            storage.history().unwrap().score_base,
            state.history.score_base
        );
    }

    #[test]
    fn undoing_a_score_revision_makes_the_project_unreflected_without_the_ownership_check() {
        // Arrange
        let storage = MemoryStorage::default();
        let mut core = app_core(linked_session());
        let mut candidate = core.canonical_state().session;
        candidate.arrangement.midi_clips[0].notes[0].note = 67;
        core.commit_score(&storage, candidate, "score.rebuild")
            .unwrap();
        core.undo(&storage).unwrap();
        core.redo(&storage).unwrap();
        let redone = core.canonical_state();

        // Act
        core.undo(&storage).unwrap();

        // Assert
        let undone = core.canonical_state();
        assert!(undone.history.unreflected);
        assert_eq!(undone.session.arrangement.midi_clips[0].notes[0].note, 60);
        assert!(!redone.history.unreflected);
    }

    #[test]
    fn restoring_a_revision_commits_it_as_a_new_revision_on_the_line() {
        // Arrange
        let storage = MemoryStorage::default();
        let mut core = app_core(linked_session());
        let first = core.canonical_state().history.head.number;
        let mut candidate = core.canonical_state().session;
        candidate.arrangement.midi_clips[0].notes[0].note = 67;
        core.commit_score(&storage, candidate, "score.rebuild")
            .unwrap();

        // Act
        let restored = core.restore(&storage, &commit_source(), first).unwrap();

        // Assert
        let state = core.canonical_state();
        assert_eq!(restored.arrangement.midi_clips[0].notes[0].note, 60);
        assert_eq!(state.history.head.number, 3);
        assert_eq!(state.history.head.action, "test");
        assert_eq!(core.history_index().entries.len(), 3);
        assert!(state.history.unreflected);
        assert!(core.restore(&storage, &commit_source(), 99).is_err());
    }

    #[test]
    fn an_edit_that_changes_nothing_is_not_a_commit() {
        // Arrange
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));
        let before = core.canonical_state();

        // Act
        let result = core.commit(&storage, &commit_source(), |session, work| {
            session.arrangement.revision += 1;
            work.track_mut(&track_id("track:unknown"));
            Ok(())
        });

        // Assert
        let after = core.canonical_state();
        assert_eq!(*result.unwrap(), before.session);
        assert_eq!(after.session, before.session);
        assert_eq!(after.work, before.work);
        assert_eq!(after.sequence, before.sequence);
        assert_eq!(after.history, before.history);
        assert_eq!(storage.revision_writes(), 0);
        assert_eq!(storage.work_writes(), 0);
    }

    #[test]
    fn a_work_only_commit_is_saved_and_published_without_entering_the_history() {
        // Arrange
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));
        let before = core.canonical_state();

        // Act
        core.application(&storage, commit_source())
            .update_loop_range(true, TimelineTick(0), TimelineTick(960))
            .unwrap();

        // Assert
        let after = core.canonical_state();
        assert_eq!(after.session, before.session);
        assert!(after.work.loop_range.enabled);
        assert_eq!(after.sequence, before.sequence + 1);
        assert_eq!(after.history, before.history);
        assert_eq!(storage.revision_writes(), 0);
        assert_eq!(storage.work_writes(), 1);
    }

    #[test]
    fn undo_keeps_the_work_state_and_restores_the_settings_of_a_removed_track() {
        // Arrange
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));
        let track_id = track_id(
            &core
                .application(&storage, commit_source())
                .add_track_with_created_ids("Main", TrackKind::Audio)
                .unwrap()
                .created_entity_ids[&crate::application::CreatedEntityKind::Tracks][0],
        );
        core.application(&storage, commit_source())
            .update_track(
                &track_id,
                crate::TrackPatch {
                    color: Some("#112233".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        core.application(&storage, commit_source())
            .remove_track(&track_id)
            .unwrap();
        core.application(&storage, commit_source())
            .update_loop_range(true, TimelineTick(0), TimelineTick(960))
            .unwrap();

        // Act
        core.undo(&storage).unwrap();

        // Assert
        let restored = core.canonical_state();
        assert_eq!(restored.session.arrangement.tracks.len(), 1);
        assert_eq!(
            restored.work.track(&track_id).color.as_deref(),
            Some("#112233")
        );
        assert!(restored.work.loop_range.enabled);
    }

    #[test]
    fn add_track_normalizes_the_canonical_name() {
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));

        let committed = core
            .application(&storage, commit_source())
            .add_track_with_created_ids(format!("  {}  ", "a".repeat(100)), TrackKind::Audio)
            .unwrap();

        assert_eq!(committed.session.arrangement.tracks[0].name, "a".repeat(80));
    }

    #[test]
    fn adding_an_audio_asset_creates_the_missing_audio_track() {
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));
        let asset_id = mint_asset_id();

        let committed = core
            .application(&storage, commit_source())
            .add_audio_asset_clip_with_created_ids(
                crate::application::AudioAssetClipPlacement {
                    asset_id,
                    name: "Take".into(),
                    start_tick: None,
                    track_id: None,
                    sample_rate: 48_000,
                    source_frames: 48_000,
                },
                |_| true,
            )
            .unwrap();

        assert_eq!(committed.session.arrangement.tracks.len(), 1);
        assert_eq!(
            committed.session.arrangement.tracks[0].kind,
            TrackKind::Audio
        );
        assert_eq!(committed.session.arrangement.audio_clips.len(), 1);
        assert_eq!(
            committed.session.arrangement.audio_clips[0].track_id,
            committed.session.arrangement.tracks[0].id
        );
    }

    #[test]
    fn adding_a_midi_asset_creates_the_track_and_replaces_transient_ids() {
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));
        let asset_id = mint_asset_id();

        let committed = core
            .application(&storage, commit_source())
            .add_midi_asset_clip_with_created_ids(crate::application::MidiAssetClipPlacement {
                asset_id,
                name: "Pattern".into(),
                start_tick: None,
                track_id: None,
                duration_ticks: 960,
                notes: vec![MidiNote {
                    lyric: None,
                    id: "adapter:temporary".into(),
                    note: 60,
                    start_tick: TimelineTick(0),
                    duration_ticks: 480,
                    velocity: 100,
                    channel: 1,
                }],
                events: Vec::new(),
            })
            .unwrap();

        assert_eq!(
            committed.session.arrangement.tracks[0].kind,
            TrackKind::Instrument
        );
        assert_eq!(committed.session.arrangement.midi_clips.len(), 1);
        assert_ne!(
            committed.session.arrangement.midi_clips[0].notes[0].id,
            "adapter:temporary"
        );
    }

    #[test]
    fn creating_an_empty_midi_clip_is_core_owned_and_requires_an_instrument_track() {
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));
        let audio = core
            .application(&storage, commit_source())
            .add_track_with_created_ids("Audio", TrackKind::Audio)
            .unwrap();
        let audio_id = audio.session.arrangement.tracks[0].id.clone();

        let error = core
            .application(&storage, commit_source())
            .create_midi_clip_with_created_ids(&audio_id, TimelineTick(0), 960, None)
            .unwrap_err();
        assert!(error.to_string().contains("requires an Instrument Track"));

        let instrument = core
            .application(&storage, commit_source())
            .add_track_with_created_ids("Keys", TrackKind::Instrument)
            .unwrap();
        let instrument_id = instrument.session.arrangement.tracks[1].id.clone();
        let committed = core
            .application(&storage, commit_source())
            .create_midi_clip_with_created_ids(
                &instrument_id,
                TimelineTick(480),
                960,
                Some("  Lead  ".into()),
            )
            .unwrap();
        let clip = &committed.session.arrangement.midi_clips[0];

        assert!(clip.id.as_str().starts_with("midi-clip:"));
        assert_eq!(clip.name, "Lead");
        assert_eq!(clip.track_id, instrument_id);
        assert_eq!(clip.start_tick, TimelineTick(480));
        assert_eq!(clip.duration_ticks, 960);
        assert!(clip.asset_id.is_none());
        assert!(clip.notes.is_empty());
        assert!(clip.events.is_empty());
    }

    #[test]
    fn batch_midi_note_insert_and_remove_each_have_one_undoable_commit() {
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));
        let track = core
            .application(&storage, commit_source())
            .add_track_with_created_ids("Keys", TrackKind::Instrument)
            .unwrap();
        let track_id = track.session.arrangement.tracks[0].id.clone();
        core.application(&storage, commit_source())
            .create_midi_clip_with_created_ids(&track_id, TimelineTick(0), 1_920, None)
            .unwrap();
        let before_insert_saves = storage.revision_writes();

        let inserted = core
            .application(&storage, commit_source())
            .insert_midi_notes_with_created_ids(
                &clip_id("midi-clip:missing"),
                vec![crate::application::MidiNoteInput {
                    lyric: None,
                    pitch: 60,
                    start_tick: TimelineTick(0),
                    duration_ticks: 480,
                    velocity: 96,
                    channel: 1,
                }],
            )
            .unwrap_err();
        assert!(inserted.to_string().contains("not found"));

        let clip_id = core.snapshot().session.clone().arrangement.midi_clips[0]
            .id
            .clone();
        let inserted = core
            .application(&storage, commit_source())
            .insert_midi_notes_with_created_ids(
                &clip_id,
                vec![
                    crate::application::MidiNoteInput {
                        lyric: None,
                        pitch: 60,
                        start_tick: TimelineTick(0),
                        duration_ticks: 480,
                        velocity: 96,
                        channel: 1,
                    },
                    crate::application::MidiNoteInput {
                        lyric: None,
                        pitch: 64,
                        start_tick: TimelineTick(480),
                        duration_ticks: 480,
                        velocity: 100,
                        channel: 1,
                    },
                ],
            )
            .unwrap();
        assert_eq!(storage.revision_writes(), before_insert_saves + 1);
        assert_eq!(inserted.session.arrangement.midi_clips[0].notes.len(), 2);
        assert_eq!(
            inserted.session.arrangement.midi_clips[0].notes[1].duration_ticks,
            480
        );
        assert_ne!(
            inserted.session.arrangement.midi_clips[0].notes[0].id,
            inserted.session.arrangement.midi_clips[0].notes[1].id
        );

        let existing_note_id = inserted.session.arrangement.midi_clips[0].notes[0]
            .id
            .clone();
        let empty_selection = core
            .application(&storage, commit_source())
            .duplicate_midi_notes_with_created_ids(&clip_id, Vec::new(), 1_920)
            .unwrap_err();
        assert!(empty_selection.to_string().contains("no midi notes"));

        let missing_note = core
            .application(&storage, commit_source())
            .duplicate_midi_notes_with_created_ids(
                &clip_id,
                vec![existing_note_id.clone(), "note:missing".into()],
                1_920,
            )
            .unwrap_err();
        assert!(missing_note.to_string().contains("not found"));

        let duplicate_selection = core
            .application(&storage, commit_source())
            .duplicate_midi_notes_with_created_ids(
                &clip_id,
                vec![existing_note_id.clone(), existing_note_id],
                1_920,
            )
            .unwrap_err();
        assert!(duplicate_selection.to_string().contains("duplicate"));

        let note_ids = inserted.session.arrangement.midi_clips[0]
            .notes
            .iter()
            .map(|note| note.id.clone())
            .collect::<Vec<_>>();
        let undone_insert = core.undo(&storage).unwrap();
        assert!(undone_insert.arrangement.midi_clips[0].notes.is_empty());
        let redone_insert = core.redo(&storage).unwrap();
        assert_eq!(redone_insert.arrangement.midi_clips[0].notes.len(), 2);

        let before_remove_saves = storage.revision_writes();
        let removed = core
            .application(&storage, commit_source())
            .remove_midi_notes(&clip_id, note_ids)
            .unwrap();
        assert!(removed.arrangement.midi_clips[0].notes.is_empty());
        assert_eq!(storage.revision_writes(), before_remove_saves + 1);
        let undone_remove = core.undo(&storage).unwrap();
        assert_eq!(undone_remove.arrangement.midi_clips[0].notes.len(), 2);
        let redone_remove = core.redo(&storage).unwrap();
        assert!(redone_remove.arrangement.midi_clips[0].notes.is_empty());
    }

    #[test]
    fn midi_note_duplicate_and_paste_reject_out_of_range_notes() {
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));
        let track = core
            .application(&storage, commit_source())
            .add_track_with_created_ids("Keys", TrackKind::Instrument)
            .unwrap();
        let track_id = track.session.arrangement.tracks[0].id.clone();
        let created = core
            .application(&storage, commit_source())
            .create_midi_clip_with_created_ids(&track_id, TimelineTick(0), 1_920, None)
            .unwrap();
        let clip_id = created.session.arrangement.midi_clips[0].id.clone();
        let inserted = core
            .application(&storage, commit_source())
            .insert_midi_notes_with_created_ids(
                &clip_id,
                vec![crate::application::MidiNoteInput {
                    lyric: None,
                    pitch: 60,
                    start_tick: TimelineTick(0),
                    duration_ticks: 1_920,
                    velocity: 96,
                    channel: 1,
                }],
            )
            .unwrap();
        let note_id = inserted.session.arrangement.midi_clips[0].notes[0]
            .id
            .clone();

        let duplicated = core
            .application(&storage, commit_source())
            .duplicate_midi_notes_with_created_ids(&clip_id, vec![note_id], 1_920)
            .unwrap_err();
        assert!(duplicated.to_string().contains("start is outside the clip"));
        let unchanged = core.snapshot();
        assert_eq!(
            unchanged.session.arrangement.midi_clips[0].duration_ticks,
            1_920
        );
        assert_eq!(unchanged.session.arrangement.midi_clips[0].notes.len(), 1);

        let pasted = core
            .application(&storage, commit_source())
            .insert_midi_notes_with_created_ids(
                &clip_id,
                vec![crate::application::MidiNoteInput {
                    lyric: None,
                    pitch: 64,
                    start_tick: TimelineTick(1_920),
                    duration_ticks: 480,
                    velocity: 100,
                    channel: 1,
                }],
            )
            .unwrap_err();
        assert!(pasted.to_string().contains("start is outside the clip"));
        let unchanged = core.snapshot();
        assert_eq!(
            unchanged.session.arrangement.midi_clips[0].duration_ticks,
            1_920
        );
        assert_eq!(unchanged.session.arrangement.midi_clips[0].notes.len(), 1);
    }

    #[test]
    fn prepared_plugin_commit_uses_the_runtime_validated_candidate() {
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));
        let with_track = core
            .application(&storage, commit_source())
            .add_track_with_created_ids("Keys", TrackKind::Instrument)
            .unwrap();
        let track_id = with_track.session.arrangement.tracks[0].id.clone();
        let prepared = core
            .application(&storage, commit_source())
            .prepare_track_instrument(
                &track_id,
                TrackInstrument::vst3(
                    device_id("device:instrument"),
                    "Synth".into(),
                    "Synth.vst3".into(),
                )
                .unwrap(),
            )
            .unwrap();
        let validated_arrangement = prepared.session().arrangement.clone();

        let committed = core
            .application(&storage, commit_source())
            .commit_prepared(prepared)
            .unwrap();

        assert_eq!(committed.arrangement, validated_arrangement);
    }

    #[test]
    fn core_executes_a_complete_daw_edit_history_and_save_flow() {
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));
        let with_track = core
            .application(&storage, commit_source())
            .add_track_with_created_ids("Audio", TrackKind::Audio)
            .unwrap();
        let track_id = with_track.session.arrangement.tracks[0].id.clone();
        let asset_id = mint_asset_id();
        let clip = AudioClip::full_source(
            clip_id("clip:1"),
            "Take".into(),
            track_id.clone(),
            asset_id,
            TimelineTick(0),
            48_000,
            48_000,
        );

        core.application(&storage, commit_source())
            .add_audio_clip(clip, |_| true)
            .unwrap();
        core.application(&storage, commit_source())
            .move_audio_clips(vec![AudioClipMove {
                clip_id: clip_id("clip:1"),
                start_tick: TimelineTick(960),
                track_id: track_id.clone(),
            }])
            .unwrap();

        core.application(&storage, commit_source())
            .trim_audio_clip(
                &clip_id("clip:1"),
                TimelineTick(960),
                FrameRange {
                    start: 0,
                    end: 24_000,
                },
                48_000,
            )
            .unwrap();
        core.application(&storage, commit_source())
            .split_audio_clip_with_created_ids(&clip_id("clip:1"), TimelineTick(1_440))
            .unwrap();

        let with_midi_track = core
            .application(&storage, commit_source())
            .add_track_with_created_ids("Keys", TrackKind::Instrument)
            .unwrap();
        let midi_track_id = with_midi_track.session.arrangement.tracks[1].id.clone();
        core.application(&storage, commit_source())
            .add_midi_clip(MidiClip {
                instrument_control_events: Vec::new(),
                id: clip_id("midi:1"),
                name: "Pattern".into(),
                track_id: midi_track_id,
                asset_id: None,
                start_tick: TimelineTick(0),
                duration_ticks: 1_920,
                notes: Vec::new(),
                events: Vec::new(),
                muted: false,
                loop_enabled: false,
                recording_take_id: None,
            })
            .unwrap();

        core.application(&storage, commit_source())
            .add_effect_with_created_ids(
                &crate::EffectOwner::Track {
                    id: track_id.to_owned(),
                },
                "Gain".into(),
                "builtin:gain".into(),
                None,
            )
            .unwrap();

        let undone = core.undo(&storage).unwrap();
        let redone = core.redo(&storage).unwrap();

        // Every edit in the flow is undoable, redoable, and persisted.
        assert!(undone.arrangement.tracks[0].effects.is_empty());
        assert_eq!(redone.arrangement.tracks[0].effects.len(), 1);
        assert_eq!(redone.arrangement.audio_clips.len(), 2);
        assert_eq!(redone.arrangement.midi_clips.len(), 1);
        assert_eq!(storage.revision_writes(), 8);

        let duplicated = core
            .application(&storage, commit_source())
            .duplicate_track_with_created_ids(&track_id)
            .unwrap();
        assert_eq!(duplicated.session.arrangement.tracks.len(), 3);
        assert_eq!(duplicated.session.arrangement.audio_clips.len(), 4);

        let marked = core
            .application(&storage, commit_source())
            .add_marker_with_created_ids(TimelineTick(1_920), "  Chorus  ".into())
            .unwrap();
        assert_eq!(core.canonical_state().work.markers[0].name, "Chorus");
        assert_eq!(
            marked.created_entity_ids[&crate::application::CreatedEntityKind::Markers].len(),
            1
        );

        let settings = core
            .application(&storage, commit_source())
            .update_session_settings(crate::application::SessionSettingsPatch {
                master_db: Some(-6.0),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(settings.settings.master_db, -6.0);
    }

    #[test]
    fn session_settings_are_normalized_at_the_application_boundary() {
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));

        let committed = core
            .application(&storage, commit_source())
            .update_session_settings(crate::application::SessionSettingsPatch {
                project_name: Some(Some("  Project  ".into())),
                count_in_beats: Some(99),
                note: Some("note".into()),
                ..Default::default()
            })
            .unwrap();

        assert_eq!(committed.project_name.as_deref(), Some("Project"));
        let work = core.canonical_state().work;
        assert_eq!(work.count_in_beats, 8);
        assert_eq!(work.note, "note");
    }

    #[test]
    fn session_settings_write_loop_and_render_to_the_work_state_only() {
        // Arrange
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));
        core.application(&storage, commit_source())
            .update_loop_range(true, TimelineTick(0), TimelineTick(960))
            .unwrap();

        // Act
        let committed = core
            .application(&storage, commit_source())
            .update_session_settings(crate::application::SessionSettingsPatch {
                loop_enabled: Some(false),
                mixdown: Some(crate::application::MixdownSettingsPatch {
                    fade_out_seconds: Some(1.5),
                    ..Default::default()
                }),
                render: Some(crate::application::RenderConditionsPatch {
                    tail_seconds: Some(2.0),
                    sample_rate: Some(Some(44_100)),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .unwrap();

        // Assert
        assert_eq!(committed.settings.mixdown.fade_out_seconds, 1.5);
        let work = core.canonical_state().work;
        assert!(!work.loop_range.enabled);
        assert_eq!(work.render.tail_seconds, 2.0);
        assert_eq!(work.render.sample_rate, Some(44_100));
    }

    #[test]
    fn an_unlinked_project_cannot_adopt_a_score_base() {
        // Arrange
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));

        // Act
        let error = core.adopt_head_as_score_base(&storage).unwrap_err();

        // Assert
        assert!(matches!(error, ApplicationError::InvalidCommand(_)));
        assert_eq!(core.canonical_state().history.score_base, None);
    }

    #[test]
    fn score_commit_scales_work_ticks_to_the_nearest_ppq_position() {
        // Arrange
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));
        core.application(&storage, commit_source())
            .add_marker_with_created_ids(TimelineTick(100), "Marker".into())
            .unwrap();
        let mut candidate = core.canonical_state().session;
        candidate.arrangement.timebase.ppq = 7;

        // Act
        core.commit_score(&storage, candidate, "score.rebuild")
            .unwrap();

        // Assert
        let work = core.canonical_state().work;
        assert_eq!(work.ppq, 7);
        assert_eq!(work.markers[0].tick, 1);
    }

    #[test]
    fn application_facade_owns_midi_note_edits() {
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));
        let track = core
            .application(&storage, commit_source())
            .add_track_with_created_ids("Keys", TrackKind::Instrument)
            .unwrap();
        let track_id = track.session.arrangement.tracks[0].id.clone();
        core.application(&storage, commit_source())
            .add_midi_clip(MidiClip {
                instrument_control_events: Vec::new(),
                id: clip_id("midi:1"),
                name: "Pattern".into(),
                track_id,
                asset_id: None,
                start_tick: TimelineTick(0),
                duration_ticks: 1_920,
                notes: Vec::new(),
                events: Vec::new(),
                muted: false,
                loop_enabled: false,
                recording_take_id: None,
            })
            .unwrap();

        let with_note = core
            .application(&storage, commit_source())
            .insert_midi_notes_with_created_ids(
                &clip_id("midi:1"),
                vec![crate::application::MidiNoteInput {
                    start_tick: TimelineTick(0),
                    pitch: 60,
                    duration_ticks: 480,
                    velocity: 100,
                    channel: 1,
                    lyric: None,
                }],
            )
            .unwrap();
        let note_id = with_note.session.arrangement.midi_clips[0].notes[0]
            .id
            .clone();
        let updated = core
            .application(&storage, commit_source())
            .update_midi_notes(
                &clip_id("midi:1"),
                vec![crate::application::MidiNoteUpdate {
                    note_id: note_id.clone(),
                    patch: crate::application::MidiNotePatch {
                        note: Some(61),
                        ..Default::default()
                    },
                }],
            )
            .unwrap();
        assert_eq!(updated.arrangement.midi_clips[0].notes[0].note, 61);

        let duplicated = core
            .application(&storage, commit_source())
            .duplicate_midi_notes_with_created_ids(&clip_id("midi:1"), vec![note_id.clone()], 480)
            .unwrap();
        assert_eq!(duplicated.session.arrangement.midi_clips[0].notes.len(), 2);
        let removed = core
            .application(&storage, commit_source())
            .remove_midi_note(&clip_id("midi:1"), &note_id)
            .unwrap();
        assert_eq!(removed.arrangement.midi_clips[0].notes.len(), 1);
    }

    #[test]
    fn application_facade_owns_plugin_state_edits() {
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));

        let track = core
            .application(&storage, commit_source())
            .add_track_with_created_ids("Synth", TrackKind::Instrument)
            .unwrap();
        let track_id = track.session.arrangement.tracks[0].id.clone();
        let instrument = TrackInstrument::vst3(
            device_id("device:synth"),
            "Synth".into(),
            "Synth.vst3".into(),
        )
        .unwrap();
        core.application(&storage, commit_source())
            .set_track_instrument(&track_id, Some(instrument))
            .unwrap();
        let with_state = core
            .application(&storage, commit_source())
            .persist_plugin_state(
                &crate::EffectOwner::Track {
                    id: (track_id).to_owned(),
                },
                &device_id("device:synth"),
                vec![0.25],
                Some("state".into()),
                true,
            )
            .unwrap();
        let instrument = with_state.arrangement.tracks[0]
            .instrument
            .as_ref()
            .unwrap();
        let vst3 = instrument.as_vst3().unwrap();
        assert_eq!(vst3.parameter_values, [0.25]);
        assert_eq!(vst3.state_data.as_deref(), Some("state"));
        assert!(instrument.bypassed);
        let disabled = core
            .application(&storage, commit_source())
            .disable_missing_plugin(&device_id("device:synth"))
            .unwrap();
        assert!(
            disabled.arrangement.tracks[0]
                .instrument
                .as_ref()
                .unwrap()
                .as_vst3()
                .unwrap()
                .disabled_placeholder
        );

        let replacement = TrackInstrument::vst3(
            device_id("device:synth"),
            "Other".into(),
            "Other.vst3".into(),
        )
        .unwrap();
        let replaced = core
            .application(&storage, commit_source())
            .replace_track_instrument(&device_id("device:synth"), replacement)
            .unwrap();
        assert_eq!(
            replaced.arrangement.tracks[0]
                .instrument
                .as_ref()
                .unwrap()
                .as_vst3()
                .unwrap()
                .path,
            "Other.vst3"
        );

        let built_in_track = core
            .application(&storage, commit_source())
            .add_track_with_created_ids("Built-in", TrackKind::Instrument)
            .unwrap();
        let built_in_track_id = built_in_track.session.arrangement.tracks[1].id.clone();
        core.application(&storage, commit_source())
            .set_track_instrument(
                &built_in_track_id,
                Some(
                    TrackInstrument::built_in(
                        device_id("device:built-in"),
                        "Clean Sub Bass".into(),
                        "01-clean-sub-bass".into(),
                        r#"{"schemaVersion":1}"#.into(),
                    )
                    .unwrap(),
                ),
            )
            .unwrap();
        assert!(
            core.application(&storage, commit_source())
                .disable_missing_plugin(&device_id("device:built-in"))
                .is_err()
        );
        assert!(
            core.application(&storage, commit_source())
                .replace_track_instrument(
                    &device_id("device:built-in"),
                    TrackInstrument::vst3(
                        device_id("device:built-in"),
                        "Other".into(),
                        "Other.vst3".into(),
                    )
                    .unwrap(),
                )
                .is_err()
        );
    }

    #[test]
    fn undo_and_redo_are_core_owned_and_persisted() {
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));
        core.application(&storage, commit_source())
            .add_track_with_created_ids("Main", TrackKind::Audio)
            .unwrap();

        let undone = core.undo(&storage).unwrap();
        assert!(undone.arrangement.tracks.is_empty());
        assert!(core.history_state().can_redo);

        let redone = core.redo(&storage).unwrap();
        assert_eq!(redone.arrangement.tracks[0].name, "Main");
        assert_eq!(storage.revision_writes(), 1);
        assert_eq!(storage.history().unwrap().cursor, 1);
    }

    #[test]
    fn stale_merge_uses_latest_canonical_state() {
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));
        let base = (*core.snapshot().session).clone();
        core.application(&storage, commit_source())
            .add_track_with_created_ids("Current", TrackKind::Audio)
            .unwrap();
        let mut stale = base.clone();
        stale.project_name = Some("stale result".into());
        let merged = core
            .commit_merged(
                &storage,
                &commit_source(),
                &base,
                stale,
                |current, _, candidate| {
                    let mut result = current.clone();
                    result.project_name = candidate.project_name;
                    result
                },
            )
            .unwrap();

        assert_eq!(merged.arrangement.tracks[0].name, "Current");
        assert_eq!(merged.project_name.as_deref(), Some("stale result"));
    }

    #[test]
    fn stale_prepared_commit_returns_typed_conflict_without_mutating_state() {
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));
        let track = core
            .application(&storage, commit_source())
            .add_track_with_created_ids("Keys", TrackKind::Instrument)
            .unwrap();
        let track_id = track.session.arrangement.tracks[0].id.clone();
        let prepared = core
            .application(&storage, commit_source())
            .prepare_track_instrument(
                &track_id,
                TrackInstrument::vst3(
                    device_id("device:instrument"),
                    "Synth".into(),
                    "Synth.vst3".into(),
                )
                .unwrap(),
            )
            .unwrap();
        core.application(&storage, commit_source())
            .update_session_settings(crate::application::SessionSettingsPatch {
                project_name: Some(Some("Newer".into())),
                ..Default::default()
            })
            .unwrap();
        let current = core.canonical_state();
        let saved = storage.revision_writes();

        let error = core
            .application(&storage, commit_source())
            .commit_prepared(prepared)
            .unwrap_err();

        assert_eq!(
            error,
            ApplicationError::Conflict {
                expected_sequence: 1,
                current_sequence: 2,
            }
        );
        assert_eq!(core.canonical_state(), current);
        assert_eq!(storage.revision_writes(), saved);
    }

    #[test]
    fn persistence_failure_leaves_canonical_state_and_history_unchanged() {
        let storage = MemoryStorage::default();
        storage.set_failing(true);
        let mut core = app_core(CreativeSession::new(1));
        let before = core.canonical_state();

        let error = core
            .application(&storage, commit_source())
            .add_track_with_created_ids("Main", TrackKind::Audio)
            .unwrap_err();

        assert_eq!(error, ApplicationError::Storage("disk full".into()));
        assert_eq!(core.canonical_state(), before);
    }

    #[test]
    fn transform_midi_notes_touches_only_the_selected_notes() {
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));
        let track = core
            .application(&storage, commit_source())
            .add_track_with_created_ids("Keys", TrackKind::Instrument)
            .unwrap();
        let track_id = track.session.arrangement.tracks[0].id.clone();
        core.application(&storage, commit_source())
            .add_midi_clip(MidiClip {
                instrument_control_events: Vec::new(),
                id: clip_id("midi:1"),
                name: "Pattern".into(),
                track_id,
                asset_id: None,
                start_tick: TimelineTick(0),
                duration_ticks: 1_920,
                notes: Vec::new(),
                events: Vec::new(),
                muted: false,
                loop_enabled: false,
                recording_take_id: None,
            })
            .unwrap();
        core.application(&storage, commit_source())
            .insert_midi_notes_with_created_ids(
                &clip_id("midi:1"),
                vec![crate::application::MidiNoteInput {
                    start_tick: TimelineTick(0),
                    pitch: 60,
                    duration_ticks: 480,
                    velocity: 100,
                    channel: 1,
                    lyric: None,
                }],
            )
            .unwrap();
        let with_second = core
            .application(&storage, commit_source())
            .insert_midi_notes_with_created_ids(
                &clip_id("midi:1"),
                vec![crate::application::MidiNoteInput {
                    start_tick: TimelineTick(480),
                    pitch: 64,
                    duration_ticks: 240,
                    velocity: 40,
                    channel: 1,
                    lyric: None,
                }],
            )
            .unwrap();
        let ids: Vec<String> = with_second.session.arrangement.midi_clips[0]
            .notes
            .iter()
            .map(|note| note.id.clone())
            .collect();

        let transformed = core
            .application(&storage, commit_source())
            .transform_midi_notes(&clip_id("midi:1"), vec![ids[0].clone()], 2, -10)
            .unwrap();

        let notes = &transformed.arrangement.midi_clips[0].notes;
        assert_eq!(
            (notes[0].note, notes[0].velocity),
            (62, 90),
            "the selected note is transposed and offset"
        );
        assert_eq!(
            (notes[1].note, notes[1].velocity),
            (64, 40),
            "the unselected note keeps its pitch and velocity"
        );
    }

    #[test]
    fn transform_midi_notes_without_ids_transforms_every_note() {
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));
        let track = core
            .application(&storage, commit_source())
            .add_track_with_created_ids("Keys", TrackKind::Instrument)
            .unwrap();
        let track_id = track.session.arrangement.tracks[0].id.clone();
        core.application(&storage, commit_source())
            .add_midi_clip(MidiClip {
                instrument_control_events: Vec::new(),
                id: clip_id("midi:1"),
                name: "Pattern".into(),
                track_id,
                asset_id: None,
                start_tick: TimelineTick(0),
                duration_ticks: 1_920,
                notes: Vec::new(),
                events: Vec::new(),
                muted: false,
                loop_enabled: false,
                recording_take_id: None,
            })
            .unwrap();
        core.application(&storage, commit_source())
            .insert_midi_notes_with_created_ids(
                &clip_id("midi:1"),
                vec![crate::application::MidiNoteInput {
                    start_tick: TimelineTick(0),
                    pitch: 60,
                    duration_ticks: 480,
                    velocity: 100,
                    channel: 1,
                    lyric: None,
                }],
            )
            .unwrap();
        core.application(&storage, commit_source())
            .insert_midi_notes_with_created_ids(
                &clip_id("midi:1"),
                vec![crate::application::MidiNoteInput {
                    start_tick: TimelineTick(480),
                    pitch: 64,
                    duration_ticks: 240,
                    velocity: 40,
                    channel: 1,
                    lyric: None,
                }],
            )
            .unwrap();

        let transformed = core
            .application(&storage, commit_source())
            .transform_midi_notes(&clip_id("midi:1"), Vec::new(), -3, 5)
            .unwrap();

        let notes = &transformed.arrangement.midi_clips[0].notes;
        assert_eq!((notes[0].note, notes[0].velocity), (57, 105));
        assert_eq!((notes[1].note, notes[1].velocity), (61, 45));
    }

    #[test]
    fn transform_midi_notes_clamps_pitch_and_velocity() {
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));
        let track = core
            .application(&storage, commit_source())
            .add_track_with_created_ids("Keys", TrackKind::Instrument)
            .unwrap();
        let track_id = track.session.arrangement.tracks[0].id.clone();
        core.application(&storage, commit_source())
            .add_midi_clip(MidiClip {
                instrument_control_events: Vec::new(),
                id: clip_id("midi:1"),
                name: "Pattern".into(),
                track_id,
                asset_id: None,
                start_tick: TimelineTick(0),
                duration_ticks: 1_920,
                notes: Vec::new(),
                events: Vec::new(),
                muted: false,
                loop_enabled: false,
                recording_take_id: None,
            })
            .unwrap();
        core.application(&storage, commit_source())
            .insert_midi_notes_with_created_ids(
                &clip_id("midi:1"),
                vec![crate::application::MidiNoteInput {
                    start_tick: TimelineTick(0),
                    pitch: 120,
                    duration_ticks: 480,
                    velocity: 20,
                    channel: 1,
                    lyric: None,
                }],
            )
            .unwrap();

        let transformed = core
            .application(&storage, commit_source())
            .transform_midi_notes(&clip_id("midi:1"), Vec::new(), 30, -200)
            .unwrap();

        let notes = &transformed.arrangement.midi_clips[0].notes;
        assert_eq!(notes[0].note, 127);
        assert_eq!(notes[0].velocity, 1);
    }

    #[test]
    fn transform_midi_notes_rejects_unknown_note_ids() {
        let storage = MemoryStorage::default();
        let mut core = app_core(CreativeSession::new(1));
        let track = core
            .application(&storage, commit_source())
            .add_track_with_created_ids("Keys", TrackKind::Instrument)
            .unwrap();
        let track_id = track.session.arrangement.tracks[0].id.clone();
        core.application(&storage, commit_source())
            .add_midi_clip(MidiClip {
                instrument_control_events: Vec::new(),
                id: clip_id("midi:1"),
                name: "Pattern".into(),
                track_id,
                asset_id: None,
                start_tick: TimelineTick(0),
                duration_ticks: 1_920,
                notes: Vec::new(),
                events: Vec::new(),
                muted: false,
                loop_enabled: false,
                recording_take_id: None,
            })
            .unwrap();
        core.application(&storage, commit_source())
            .insert_midi_notes_with_created_ids(
                &clip_id("midi:1"),
                vec![crate::application::MidiNoteInput {
                    start_tick: TimelineTick(0),
                    pitch: 60,
                    duration_ticks: 480,
                    velocity: 100,
                    channel: 1,
                    lyric: None,
                }],
            )
            .unwrap();

        let error = core
            .application(&storage, commit_source())
            .transform_midi_notes(&clip_id("midi:1"), vec!["midi-note:missing".into()], 1, 0)
            .unwrap_err();

        assert_eq!(
            error,
            ApplicationError::InvalidCommand(
                "invalid clip: midi note 'midi-note:missing' is not registered".into()
            )
        );
    }
}
