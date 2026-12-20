//! The shared cell of one opened Project: a single writer publishes
//! immutable snapshots that readers observe without holding the writer lock.

use crate::{ProjectFiles, ProjectInitialization};
use riffra_core::application::Application;
use riffra_core::{AppCore, ApplicationError, CanonicalState, CommitSource, CreativeSession};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

/// An opened Project: its canonical core and on-disk storage.
pub struct OpenProject {
    /// On-disk storage of the Project.
    pub storage: ProjectFiles,
    /// The canonical application core.
    pub core: AppCore,
    /// Whether the newest history could not be read and an older revision was opened.
    pub recovered: bool,
}

impl OpenProject {
    /// Opens the Project a data root initialized, starting at sequence 0.
    pub fn initialized(initialized: ProjectInitialization) -> Self {
        Self {
            storage: initialized.storage,
            recovered: initialized.loaded.recovered,
            core: AppCore::open(initialized.project_id, initialized.loaded, 0),
        }
    }
}

/// An immutable published view of an [`OpenProject`].
pub struct ProjectSnapshot {
    /// The canonical state at publication.
    pub canonical: CanonicalState,
    /// The line of revisions the canonical state is at.
    pub history: riffra_core::HistoryIndex,
    /// Whether the newest history could not be read and an older revision was opened.
    pub recovered: bool,
    /// The linked Score, when the Project has one.
    pub score_link: Option<ScoreLinkView>,
}

/// What the Score file watcher needs to know about a linked Project.
pub struct ScoreLinkView {
    /// Folder of the linked Score song.
    pub path: String,
    /// Score YAML of the score base revision, if the Project has one.
    pub base_yaml: Option<Arc<str>>,
    /// Whether the canonical history holds changes the Score file does not have.
    pub unreflected: bool,
}

impl ProjectSnapshot {
    fn of(project: &OpenProject) -> Self {
        let canonical = project.core.canonical_state();
        let history = project.core.history_index().clone();
        let score_link = canonical
            .session
            .score_source
            .as_ref()
            .and_then(|source| source.path.clone())
            .map(|path| ScoreLinkView {
                path,
                base_yaml: project.core.score_base_yaml(),
                unreflected: canonical.history.unreflected,
            });
        Self {
            canonical,
            history,
            recovered: project.recovered,
            score_link,
        }
    }
}

/// The shared state of one opened Project.
///
/// One writer mutates the Project at a time; each successful commit publishes
/// a new [`ProjectSnapshot`] that readers observe lock-free of the writer.
pub struct ProjectCell {
    writer: Mutex<OpenProject>,
    published: RwLock<Arc<ProjectSnapshot>>,
}

impl ProjectCell {
    /// Creates the cell of an opened Project, publishing its first snapshot.
    pub fn new(project: OpenProject) -> Self {
        let published = Arc::new(ProjectSnapshot::of(&project));
        Self {
            writer: Mutex::new(project),
            published: RwLock::new(published),
        }
    }

    /// Returns the latest published snapshot.
    ///
    /// # Panics
    /// Panics when the published lock was poisoned.
    pub fn read(&self) -> Arc<ProjectSnapshot> {
        Arc::clone(
            &self
                .published
                .read()
                .expect("published project lock was poisoned"),
        )
    }

    /// Returns the exclusive writer, or `None` when another writer is held.
    ///
    /// # Panics
    /// Panics when the writer lock was poisoned.
    pub fn try_write(&self, source: CommitSource) -> Option<ProjectWriter<'_>> {
        match self.writer.try_lock() {
            Ok(project) => Some(ProjectWriter {
                project,
                cell: self,
                source,
            }),
            Err(std::sync::TryLockError::WouldBlock) => None,
            Err(std::sync::TryLockError::Poisoned(_)) => panic!("project writer lock was poisoned"),
        }
    }

    /// Returns the exclusive writer, waiting for any current writer to finish.
    ///
    /// # Panics
    /// Panics when the writer lock was poisoned.
    pub fn write(&self, source: CommitSource) -> ProjectWriter<'_> {
        ProjectWriter {
            project: self
                .writer
                .lock()
                .expect("project writer lock was poisoned"),
            cell: self,
            source,
        }
    }
}

/// The exclusive writer of a [`ProjectCell`].
///
/// A successful commit publishes exactly one new snapshot; a failed commit
/// publishes nothing and keeps the previously published state.
pub struct ProjectWriter<'a> {
    project: MutexGuard<'a, OpenProject>,
    cell: &'a ProjectCell,
    source: CommitSource,
}

impl ProjectWriter<'_> {
    /// Returns the Project being written.
    pub fn project(&self) -> &OpenProject {
        &self.project
    }

    /// Returns the commit source of this writer.
    pub fn source(&self) -> &CommitSource {
        &self.source
    }

    /// Applies one edit with this writer's commit source and publishes it.
    ///
    /// # Errors
    /// Returns the edit's error without publishing anything.
    pub fn commit<T>(
        &mut self,
        edit: impl FnOnce(Application<'_, ProjectFiles>) -> Result<T, ApplicationError>,
    ) -> Result<Committed<T>, ApplicationError> {
        self.commit_as(self.source.clone(), edit)
    }

    /// Commits an edit that has its own source rather than the writer's.
    ///
    /// # Errors
    /// Returns the edit's error without publishing anything.
    pub fn commit_as<T>(
        &mut self,
        source: CommitSource,
        edit: impl FnOnce(Application<'_, ProjectFiles>) -> Result<T, ApplicationError>,
    ) -> Result<Committed<T>, ApplicationError> {
        let previous_session = Arc::clone(&self.project.core.snapshot().session);
        let OpenProject { core, storage, .. } = &mut *self.project;
        let value = edit(core.application(storage, source))?;
        Ok(Committed {
            snapshot: self.publish(),
            value,
            previous_session,
        })
    }

    /// Replaces the opened Project (for example after activation) and publishes it.
    pub fn replace(&mut self, next: OpenProject) {
        *self.project = next;
        self.publish();
    }

    fn publish(&self) -> Arc<ProjectSnapshot> {
        let snapshot = Arc::new(ProjectSnapshot::of(&self.project));
        *self
            .cell
            .published
            .write()
            .expect("published project lock was poisoned") = Arc::clone(&snapshot);
        snapshot
    }
}

/// The value of a committed edit and the snapshot its commit published.
#[must_use]
pub struct Committed<T> {
    /// The snapshot published by the commit.
    pub snapshot: Arc<ProjectSnapshot>,
    /// The value the edit returned.
    pub value: T,
    /// The session published before this commit.
    pub previous_session: Arc<CreativeSession>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_core::new_instance_id;
    use riffra_core::{CreativeSession, TrackKind, WorkState};

    fn commit_source() -> CommitSource {
        CommitSource::new(riffra_core::Origin::Agent, "test")
    }

    fn project(root: &std::path::Path, id: &str, sequence: u64) -> OpenProject {
        let session = CreativeSession::new(1);
        let files = crate::ProjectStore::new(crate::LibraryDb::open(root).unwrap())
            .project_files(id)
            .unwrap();
        files
            .create(&commit_source(), &session, &WorkState::for_song(&session))
            .unwrap();
        OpenProject {
            core: AppCore::open(id.into(), files.load().unwrap(), sequence),
            storage: files,
            recovered: false,
        }
    }

    fn break_revision_storage(root: &std::path::Path, project_id: &str) {
        let revisions = root.join("projects").join(project_id).join("revisions");
        std::fs::remove_dir_all(&revisions).unwrap();
        std::fs::write(revisions, "not a directory").unwrap();
    }

    #[test]
    fn reads_return_the_published_revision_while_a_writer_is_held() {
        let root = std::env::temp_dir().join(format!("riffra-project-cell-{}", new_instance_id()));
        let cell = ProjectCell::new(project(&root, "01900000-0000-7000-8000-000000000001", 0));
        let _writer = cell.write(commit_source());

        let snapshot = cell.read();

        assert_eq!(snapshot.canonical.sequence, 0);
        assert!(snapshot.canonical.session.arrangement.tracks.is_empty());
    }

    #[test]
    fn commits_publish_only_successful_edits_and_keep_their_own_snapshot() {
        let root = std::env::temp_dir().join(format!("riffra-project-cell-{}", new_instance_id()));
        let cell = ProjectCell::new(project(&root, "01900000-0000-7000-8000-000000000001", 0));
        let mut writer = cell.write(commit_source());

        let first = writer
            .commit(|mut app| app.add_track_with_created_ids("First", TrackKind::Audio))
            .unwrap();
        let second = writer
            .commit(|mut app| app.add_track_with_created_ids("Second", TrackKind::Audio))
            .unwrap();
        let failure = writer.commit(|mut app| app.remove_track(&"missing".try_into().unwrap()));

        assert!(failure.is_err());
        assert_eq!(first.snapshot.canonical.sequence, 1);
        assert_eq!(first.snapshot.canonical.session.arrangement.tracks.len(), 1);
        assert_eq!(second.snapshot.canonical.sequence, 2);
        assert_eq!(cell.read().canonical, second.snapshot.canonical);
        assert_eq!(
            first.value.created_entity_ids[&riffra_core::application::CreatedEntityKind::Tracks]
                .len(),
            1
        );
        drop(writer);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn replacement_publishes_one_project_identity_with_its_session() {
        let root = std::env::temp_dir().join(format!("riffra-project-cell-{}", new_instance_id()));
        let cell = ProjectCell::new(project(&root, "01900000-0000-7000-8000-000000000001", 0));
        let mut next = project(&root, "01900000-0000-7000-8000-000000000002", 1);
        next.recovered = true;
        let expected = next.core.canonical_state();

        cell.write(commit_source()).replace(next);

        assert_eq!(cell.read().canonical, expected);
        assert!(cell.read().recovered);
    }
    #[test]
    fn concurrent_edits_keep_their_own_commits_and_preserve_prior_changes() {
        let root = std::env::temp_dir().join(format!("riffra-project-cell-{}", new_instance_id()));
        let cell = Arc::new(ProjectCell::new(project(
            &root,
            "01900000-0000-7000-8000-000000000001",
            0,
        )));
        let release = Arc::new(std::sync::Barrier::new(2));
        let competing = {
            let cell = cell.clone();
            let release = release.clone();
            std::thread::spawn(move || {
                release.wait();
                cell.write(commit_source())
                    .commit(|mut app| {
                        app.update_session_settings(
                            riffra_core::application::SessionSettingsPatch {
                                project_name: Some(Some("operation a".into())),
                                ..Default::default()
                            },
                        )
                    })
                    .unwrap()
            })
        };
        let mut writer = cell.write(commit_source());
        let first = writer
            .commit(|mut app| app.add_track_with_created_ids("operation b", TrackKind::Audio))
            .unwrap();

        release.wait();
        // The command's result and publication remain tied to its own writer,
        // even after another writer is ready to commit.
        assert_eq!(cell.read().canonical, first.snapshot.canonical);
        assert_eq!(first.snapshot.canonical.sequence, 1);
        drop(writer);
        let second = competing.join().unwrap();

        assert_eq!(second.snapshot.canonical.sequence, 2);
        assert_eq!(
            second.snapshot.canonical.session.project_name.as_deref(),
            Some("operation a")
        );
        assert_eq!(
            second.snapshot.canonical.session.arrangement.tracks[0].name,
            "operation b"
        );
        assert_eq!(first.snapshot.canonical.session.project_name, None);
        drop(cell);
        let _ = std::fs::remove_dir_all(root);
    }
    #[test]
    fn storage_failure_preserves_published_state_and_history() {
        let root = std::env::temp_dir().join(format!("riffra-project-cell-{}", new_instance_id()));
        let cell = ProjectCell::new(project(&root, "01900000-0000-7000-8000-000000000001", 0));
        break_revision_storage(&root, "01900000-0000-7000-8000-000000000001");
        let before = cell.read();

        let failed = cell
            .write(commit_source())
            .commit(|mut app| app.add_track_with_created_ids("unsaved", TrackKind::Audio));

        assert!(failed.is_err());
        assert!(Arc::ptr_eq(&before, &cell.read()));
        assert_eq!(
            cell.write(commit_source()).project().core.canonical_state(),
            before.canonical
        );
        drop(cell);
        let _ = std::fs::remove_dir_all(root);
    }
}
