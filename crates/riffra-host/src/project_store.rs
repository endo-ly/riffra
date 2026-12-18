use crate::atomic_io::write_atomic;
use crate::library_db::LibraryDb;
use crate::project_files::{ProjectCleanup, SharedProjectRefs};
use crate::{ProjectFiles, ProjectLoadError};
use riffra_core::{CommitSource, CreativeSession, LoadedProject, Origin, WorkState};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use uuid::Uuid;

const PROJECTS_DIRECTORY: &str = "projects";
const WORKSPACE_FILE: &str = "workspace.json";

/// The DataRoot-level active Project reference.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkspaceState {
    /// UUID of the Project opened by the Host.
    pub(crate) active_project_id: String,
}

/// Metadata needed by Project selectors and CLI list output.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSummary {
    /// UUID of the Project container.
    pub project_id: String,
    /// Display name stored in the Project's CreativeSession.
    pub name: String,
    /// Last update timestamp stored in the Project's CreativeSession.
    pub updated_at_ms: u64,
    /// Read failure retained so a broken Project is visible to callers.
    pub error: Option<String>,
}

/// State loaded while opening a DataRoot.
#[derive(Debug)]
pub struct ProjectInitialization {
    /// Identity of the loaded Project container.
    pub project_id: String,
    /// Storage bound to the loaded Project container.
    pub storage: ProjectFiles,
    /// The active Project as stored.
    pub loaded: LoadedProject,
}

#[derive(Debug)]
struct ProjectSupport {
    cleanup: Arc<ProjectCleanup>,
    refs: SharedProjectRefs,
}

/// Owns Project containers and the DataRoot workspace reference.
#[derive(Debug)]
pub struct ProjectStore {
    data_root: PathBuf,
    projects_dir: PathBuf,
    library: LibraryDb,
    support: Mutex<HashMap<String, ProjectSupport>>,
}

impl ProjectStore {
    /// Creates a ProjectStore for the DataRoot of `library`.
    pub fn new(library: LibraryDb) -> Self {
        let data_root = library.data_root().to_path_buf();
        let projects_dir = data_root.join(PROJECTS_DIRECTORY);
        Self {
            data_root,
            projects_dir,
            library,
            support: Mutex::new(HashMap::new()),
        }
    }

    /// Returns the Library database shared by this store's Projects.
    pub fn library(&self) -> &LibraryDb {
        &self.library
    }

    /// Returns the directory of one Project container.
    ///
    /// # Errors
    ///
    /// Returns an error when the Project ID is not in canonical lowercase UUID form.
    pub fn project_directory(&self, project_id: &str) -> io::Result<PathBuf> {
        validate_project_id(project_id).map_err(invalid_data)?;
        Ok(self.projects_dir.join(project_id))
    }

    /// Creates the new layout or opens the last active Project.
    ///
    /// When the active Project cannot be read, its files are left untouched
    /// and a new empty Project becomes active instead.
    ///
    /// # Errors
    ///
    /// Returns an error when the DataRoot layout or `workspace.json` is
    /// invalid, or when the Project cannot be created or loaded.
    pub fn initialize(&self) -> Result<ProjectInitialization, ProjectLoadError> {
        fs::create_dir_all(&self.projects_dir)?;
        let projects = self.project_directories()?;
        ensure_shared_directories(&self.data_root)?;

        if projects.is_empty() {
            return self.initialize_new_project();
        }
        let project_id = self.read_or_repair_active_project(&projects)?;
        let storage = self.project_files(&project_id).map_err(invalid_data)?;
        match storage.load() {
            Ok(loaded) => Ok(ProjectInitialization {
                project_id,
                storage,
                loaded,
            }),
            Err(error) => {
                tracing::warn!(
                    project_id = %project_id,
                    %error,
                    "active Project is unreadable; opening a new Project"
                );
                self.initialize_new_project()
            }
        }
    }

    fn initialize_new_project(&self) -> Result<ProjectInitialization, ProjectLoadError> {
        let project_id = new_project_id();
        let storage = self.project_files(&project_id).map_err(invalid_data)?;
        let session = CreativeSession::new(riffra_core::now_ms());
        storage.create(
            &CommitSource::new(Origin::Person, "project.create"),
            &session,
            &WorkState::for_song(&session),
        )?;
        self.write_workspace(&project_id)?;
        Ok(ProjectInitialization {
            loaded: storage.load()?,
            project_id,
            storage,
        })
    }

    /// Returns all Project summaries in stable display-name order.
    pub fn list(&self) -> io::Result<Vec<ProjectSummary>> {
        let mut summaries = Vec::new();
        for project_id in self.project_directories()? {
            let storage = self.project_files(&project_id).map_err(invalid_data)?;
            summaries.push(match storage.summary() {
                Ok(summary) => summary,
                Err(error) => ProjectSummary {
                    project_id,
                    name: "Unreadable Project".into(),
                    updated_at_ms: 0,
                    error: Some(error.to_string()),
                },
            });
        }
        summaries.sort_by(|left, right| {
            left.name
                .cmp(&right.name)
                .then_with(|| left.project_id.cmp(&right.project_id))
        });
        Ok(summaries)
    }

    /// Creates a new Project container without changing the active reference.
    pub fn create(
        &self,
        name: Option<String>,
        source: &CommitSource,
    ) -> io::Result<ProjectSummary> {
        let mut session = CreativeSession::new(riffra_core::now_ms());
        session.project_name = normalize_project_name(name);
        self.create_from_session(&session, &WorkState::for_song(&session), source)
    }

    /// Stores an imported Session as the first revision of a new Project
    /// container. Every Asset it references must be registered.
    pub fn create_from_session(
        &self,
        session: &CreativeSession,
        work: &WorkState,
        source: &CommitSource,
    ) -> io::Result<ProjectSummary> {
        let project_id = new_project_id();
        let storage = self.project_files(&project_id).map_err(invalid_data)?;
        let result =
            crate::asset::validate_new_references(&self.library, &CreativeSession::new(0), session)
                .map_err(invalid_data)
                .and_then(|()| storage.create(source, session, work))
                .and_then(|()| storage.summary());
        if result.is_err() {
            if let Err(error) = self.stop_project_cleanup(&project_id) {
                tracing::warn!(%error, project_id = %project_id, "project cleanup worker could not stop after a failed creation");
            }
            let directory = self.projects_dir.join(&project_id);
            if directory.exists() {
                fs::remove_dir_all(directory)?;
            }
        }
        result
    }

    /// Removes a Project container, including a Project that cannot be read.
    ///
    /// # Errors
    /// Returns an error for an invalid id, a missing Project, the active Project,
    /// or a failed removal.
    pub fn delete(&self, project_id: &str) -> io::Result<()> {
        self.require_existing_project(project_id)?;
        let workspace = match fs::read(self.data_root.join(WORKSPACE_FILE)) {
            Ok(bytes) => {
                Some(serde_json::from_slice::<WorkspaceState>(&bytes).map_err(invalid_data)?)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        if workspace.is_some_and(|workspace| workspace.active_project_id == project_id) {
            return Err(invalid_data("cannot delete the active project"));
        }
        self.stop_project_cleanup(project_id)?;
        fs::remove_dir_all(self.projects_dir.join(project_id))
    }

    /// Records the Project to open on the next Host startup.
    ///
    /// # Errors
    /// Returns an error when the Project does not exist or the workspace cannot be saved.
    pub fn write_workspace(&self, project_id: &str) -> io::Result<()> {
        self.require_existing_project(project_id)?;
        self.persist_workspace(project_id)
    }

    /// Returns the files of one Project. The returned value is the one to load
    /// the Project with and to keep writing it with, as it remembers what the
    /// revisions it loaded refer to.
    pub fn project_files(&self, project_id: &str) -> io::Result<ProjectFiles> {
        validate_project_id(project_id).map_err(invalid_data)?;
        let mut support = self
            .support
            .lock()
            .map_err(|_| io::Error::other("project support lock was poisoned"))?;
        let entry = support.entry(project_id.to_owned()).or_insert_with(|| {
            let refs: SharedProjectRefs = Arc::default();
            let cleanup = Arc::new(ProjectCleanup::new(
                &self.data_root,
                project_id,
                Arc::clone(&refs),
            ));
            ProjectSupport { cleanup, refs }
        });
        Ok(ProjectFiles::new(
            self.library.clone(),
            project_id,
            Arc::clone(&entry.refs),
            Arc::clone(&entry.cleanup),
        ))
    }

    /// Stops and joins any background cleanup worker of one Project.
    ///
    /// # Errors
    /// Returns an error when the project id is invalid or the cleanup worker
    /// could not be joined.
    pub fn stop_project_cleanup(&self, project_id: &str) -> io::Result<()> {
        validate_project_id(project_id).map_err(invalid_data)?;
        let support = self
            .support
            .lock()
            .map_err(|_| io::Error::other("project support lock was poisoned"))?
            .remove(project_id);
        if let Some(support) = support {
            support.cleanup.stop_and_join()?;
        }
        Ok(())
    }

    /// Stops and joins every background cleanup worker of this store.
    ///
    /// # Errors
    /// Returns the first worker join failure after all workers have stopped.
    pub fn shutdown_cleanup(&self) -> io::Result<()> {
        let supports = {
            let mut support = self
                .support
                .lock()
                .map_err(|_| io::Error::other("project support lock was poisoned"))?;
            std::mem::take(&mut *support)
        };
        let mut failure = None;
        for (_, support) in supports {
            if let Err(error) = support.cleanup.stop_and_join() {
                failure.get_or_insert(error);
            }
        }
        failure.map_or(Ok(()), Err)
    }

    fn project_directories(&self) -> io::Result<Vec<String>> {
        let mut projects = Vec::new();
        for entry in fs::read_dir(&self.projects_dir)? {
            let entry = entry?;
            let file_type = entry.file_type()?;
            if file_type.is_symlink() {
                return Err(invalid_data("Project store contains a symbolic link"));
            }
            if file_type.is_dir() {
                let project_id = entry.file_name().to_string_lossy().into_owned();
                validate_project_id(&project_id).map_err(invalid_data)?;
                projects.push(project_id);
            }
        }
        projects.sort();
        Ok(projects)
    }

    fn require_existing_project(&self, project_id: &str) -> io::Result<()> {
        validate_project_id(project_id).map_err(invalid_data)?;
        if !self.projects_dir.join(project_id).is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("Project does not exist: {project_id}"),
            ));
        }
        Ok(())
    }

    fn read_or_repair_active_project(&self, projects: &[String]) -> io::Result<String> {
        let workspace = self.data_root.join(WORKSPACE_FILE);
        if workspace.is_file() {
            let payload = fs::read(&workspace)?;
            let state: WorkspaceState = serde_json::from_slice(&payload).map_err(invalid_data)?;
            self.require_existing_project(&state.active_project_id)?;
            return Ok(state.active_project_id);
        }
        let first = projects
            .first()
            .cloned()
            .ok_or_else(|| io::Error::other("DataRoot has no Project"))?;
        self.write_workspace(&first)?;
        Ok(first)
    }

    fn persist_workspace(&self, project_id: &str) -> io::Result<()> {
        validate_project_id(project_id).map_err(invalid_data)?;
        let workspace = self.data_root.join(WORKSPACE_FILE);
        let payload = serde_json::to_vec_pretty(&WorkspaceState {
            active_project_id: project_id.to_owned(),
        })
        .map_err(invalid_data)?;
        write_atomic(&workspace, &payload)
    }
}

/// Validates the canonical UUID form used for Project directory names.
pub fn validate_project_id(project_id: &str) -> Result<(), String> {
    let parsed = Uuid::parse_str(project_id).map_err(|_| "Project ID must be a UUID".to_owned())?;
    if parsed.to_string() != project_id {
        return Err("Project ID must use canonical lowercase UUID form".into());
    }
    Ok(())
}

fn new_project_id() -> String {
    Uuid::now_v7().to_string()
}

fn normalize_project_name(name: Option<String>) -> Option<String> {
    name.map(|value| value.trim().chars().take(160).collect::<String>())
        .filter(|value| !value.is_empty())
}

fn ensure_shared_directories(data_root: &Path) -> io::Result<()> {
    for directory in [
        "library",
        "recordings/inbox",
        "recordings/archive",
        "recordings/library",
        "assets/imports",
        "renders",
    ] {
        fs::create_dir_all(data_root.join(directory))?;
    }
    Ok(())
}

fn invalid_data(error: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::track_id;
    use riffra_core::ProjectStorage as _;
    use std::fs;

    fn root(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "riffra-project-store-{name}-{}",
            riffra_core::now_ms()
        ))
    }

    fn source() -> CommitSource {
        CommitSource::new(Origin::Person, "project.create")
    }

    /// Makes a Project unreadable: neither its history nor its revisions parse.
    fn break_project(project_dir: &Path) {
        fs::write(project_dir.join("history.json"), b"not-json").unwrap();
        for entry in fs::read_dir(project_dir.join("revisions")).unwrap() {
            fs::write(entry.unwrap().path(), b"not-json").unwrap();
        }
    }

    #[test]
    fn initializes_lists_and_restores_the_active_project() {
        let root = root("active");
        let store = ProjectStore::new(crate::LibraryDb::open(&root).unwrap());
        let first_id = store.initialize().unwrap().project_id;
        assert!(root.join("renders").is_dir());
        assert!(!root.join("exports").exists());

        let first_storage = store.project_files(&first_id).unwrap();
        let mut first_work = first_storage.load().unwrap().work;
        first_work.note = "first".into();
        first_storage.write_work(&first_work).unwrap();
        let mut second_session = CreativeSession::new(riffra_core::now_ms());
        second_session.project_name = Some("Alpha".into());
        second_session
            .arrangement
            .tracks
            .push(riffra_core::Track::audio(
                track_id("source"),
                "Source".into(),
            ));
        let mut consumer = riffra_core::Track::instrument(track_id("consumer"), "Consumer".into());
        consumer.external_audio_source_track_ids = vec![track_id("source")];
        second_session.arrangement.tracks.push(consumer);
        let mut second_work = WorkState::for_song(&second_session);
        second_work.note = "second".into();
        let second = store
            .create_from_session(&second_session, &second_work, &source())
            .unwrap();

        assert_eq!(
            store
                .list()
                .unwrap()
                .iter()
                .map(|item| item.name.as_str())
                .collect::<Vec<_>>(),
            ["Alpha", "Untitled Project"]
        );

        store.write_workspace(&second.project_id).unwrap();
        drop(store);

        let reopened = ProjectStore::new(crate::LibraryDb::open(&root).unwrap());
        assert_eq!(reopened.initialize().unwrap().project_id, second.project_id);
        let restored = reopened
            .project_files(&second.project_id)
            .unwrap()
            .load()
            .unwrap()
            .head;
        assert_eq!(
            restored.arrangement.tracks[1].external_audio_source_track_ids,
            [track_id("source")]
        );
        // Projects never share storage.
        assert_eq!(
            reopened
                .project_files(&first_id)
                .unwrap()
                .load()
                .unwrap()
                .work
                .note,
            "first"
        );
        assert_eq!(
            reopened
                .project_files(&second.project_id)
                .unwrap()
                .load()
                .unwrap()
                .work
                .note,
            "second"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_a_malformed_workspace_without_changing_existing_projects() {
        let root = root("malformed-workspace");
        let store = ProjectStore::new(crate::LibraryDb::open(&root).unwrap());
        let project_id = store.initialize().unwrap().project_id;
        fs::write(root.join(WORKSPACE_FILE), b"not-json").unwrap();

        let reopened = ProjectStore::new(crate::LibraryDb::open(&root).unwrap());
        let error = reopened.initialize().unwrap_err();

        assert_eq!(error.0.kind(), io::ErrorKind::InvalidData);
        assert!(
            root.join(PROJECTS_DIRECTORY)
                .join(&project_id)
                .join("history.json")
                .is_file()
        );
        assert_eq!(fs::read(root.join(WORKSPACE_FILE)).unwrap(), b"not-json");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_a_workspace_that_points_to_a_missing_project() {
        let root = root("missing-workspace-project");
        let store = ProjectStore::new(crate::LibraryDb::open(&root).unwrap());
        store.initialize().unwrap();
        let payload = serde_json::json!({
            "activeProjectId": "01900000-0000-7000-8000-000000000099"
        });
        fs::write(
            root.join(WORKSPACE_FILE),
            serde_json::to_vec(&payload).unwrap(),
        )
        .unwrap();

        let reopened = ProjectStore::new(crate::LibraryDb::open(&root).unwrap());
        let error = reopened.initialize().unwrap_err();

        assert_eq!(error.0.kind(), io::ErrorKind::NotFound);
        assert_eq!(reopened.list().unwrap().len(), 1);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn keeps_an_unreadable_project_in_the_listing() {
        let root = root("unreadable");
        let store = ProjectStore::new(crate::LibraryDb::open(&root).unwrap());
        store.initialize().unwrap();
        let broken = store.create(Some("Broken".into()), &source()).unwrap();
        break_project(&root.join(PROJECTS_DIRECTORY).join(&broken.project_id));

        let summary = store
            .list()
            .unwrap()
            .into_iter()
            .find(|item| item.project_id == broken.project_id)
            .unwrap();
        assert_eq!(summary.name, "Unreadable Project");
        assert!(summary.error.is_some());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn deletes_any_project_except_the_active_one() {
        // Arrange
        let root = root("delete");
        let store = ProjectStore::new(crate::LibraryDb::open(&root).unwrap());
        let active = store.initialize().unwrap().project_id;
        let broken = store.create(Some("Broken".into()), &source()).unwrap();
        break_project(&root.join(PROJECTS_DIRECTORY).join(&broken.project_id));
        let kept = store.create(Some("Kept".into()), &source()).unwrap();

        // Act
        let active_result = store.delete(&active);
        store.delete(&broken.project_id).unwrap();
        let missing_result = store.delete(&broken.project_id);

        // Assert
        assert!(active_result.is_err());
        assert_eq!(missing_result.unwrap_err().kind(), io::ErrorKind::NotFound);
        let remaining = store
            .list()
            .unwrap()
            .into_iter()
            .map(|summary| summary.project_id)
            .collect::<Vec<_>>();
        assert_eq!(remaining.len(), 2);
        assert!(remaining.contains(&active) && remaining.contains(&kept.project_id));
        let _ = fs::remove_dir_all(root);
    }

    fn directory_snapshot(directory: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut entries = Vec::new();
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                entries.extend(directory_snapshot(&path));
            } else {
                let payload = fs::read(&path).unwrap();
                entries.push((path, payload));
            }
        }
        entries.sort();
        entries
    }

    #[test]
    fn opens_a_new_project_when_the_active_project_is_unreadable() {
        // Arrange
        let root = root("unreadable-active");
        let store = ProjectStore::new(crate::LibraryDb::open(&root).unwrap());
        let unreadable_id = store.initialize().unwrap().project_id;
        let unreadable_dir = root.join(PROJECTS_DIRECTORY).join(&unreadable_id);
        break_project(&unreadable_dir);
        let before = directory_snapshot(&unreadable_dir);

        // Act
        let reopened = ProjectStore::new(crate::LibraryDb::open(&root).unwrap());
        let initialized = reopened.initialize().unwrap();

        // Assert
        let active_id = initialized.project_id;
        assert_ne!(active_id, unreadable_id);
        assert_eq!(initialized.loaded.head.project_name, None);
        let workspace: WorkspaceState =
            serde_json::from_slice(&fs::read(root.join(WORKSPACE_FILE)).unwrap()).unwrap();
        assert_eq!(workspace.active_project_id, active_id);
        assert_eq!(directory_snapshot(&unreadable_dir), before);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_non_uuid_project_ids() {
        assert!(validate_project_id("not-a-project-id").is_err());
    }
}
