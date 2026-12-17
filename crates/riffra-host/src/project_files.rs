//! The files of one Project: its revisions, history index, work state, and blobs.
//!
//! ```text
//! projects/<project-id>/
//! ├─ history.json       history index; replacing it persists a revision
//! ├─ work.json          work state
//! ├─ revisions/<n>.json one immutable document per revision
//! └─ blobs/<sha256>.bin VST3 plugin states and Score bodies
//! ```

use crate::LatestWorker;
use crate::atomic_io::{temporary_file_is_stale, write_atomic};
use crate::blob_store::{BlobCache, BlobStore, blob_references};
use crate::library_db::LibraryDb;
use riffra_core::{
    CommitSource, CreativeSession, HISTORY_LIMIT, HistoryIndex, LoadedProject, PortError,
    ProjectStorage, RevisionMeta, RevisionNumber, RevisionRefs, WorkState, deserialize_history,
    deserialize_revision_json, deserialize_work, serialize_history, serialize_work,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

const STORAGE_HEADROOM_BYTES: u64 = 64 * 1024;
const STORAGE_CAPACITY_CACHE_TTL: Duration = Duration::from_secs(5);
const STORAGE_CAPACITY_CACHE_MIN_BYTES: u64 = 1024 * 1024 * 1024;
static PROJECT_SAVE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static STORAGE_CAPACITY_CACHE: OnceLock<Mutex<Option<CapacityMeasurement>>> = OnceLock::new();

/// Error returned when a Project cannot be loaded safely.
#[derive(Debug)]
pub struct ProjectLoadError(pub io::Error);

impl From<io::Error> for ProjectLoadError {
    fn from(error: io::Error) -> Self {
        Self(error)
    }
}

impl std::fmt::Display for ProjectLoadError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "project could not be loaded: {}", self.0)
    }
}

impl std::error::Error for ProjectLoadError {}

pub(crate) type SharedProjectRefs = Arc<Mutex<Option<BTreeMap<RevisionNumber, RevisionRefs>>>>;

#[derive(Clone)]
struct CleanupSnapshot {
    live: BTreeSet<RevisionNumber>,
    live_refs: BTreeMap<RevisionNumber, RevisionRefs>,
    stale_before: Option<RevisionNumber>,
}

pub(crate) struct ProjectCleanup {
    worker: LatestWorker<CleanupSnapshot>,
}

impl std::fmt::Debug for ProjectCleanup {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ProjectCleanup")
            .finish_non_exhaustive()
    }
}

impl ProjectCleanup {
    pub(crate) fn new(data_root: &Path, project_id: &str, refs: SharedProjectRefs) -> Self {
        let data_root = data_root.to_path_buf();
        let project_id = project_id.to_owned();
        let worker = LatestWorker::new("riffra-project-cleanup", Duration::ZERO, move |snapshot| {
            let _save = match PROJECT_SAVE_LOCK.get_or_init(|| Mutex::new(())).lock() {
                Ok(guard) => guard,
                Err(_) => {
                    tracing::warn!(project_id = %project_id, "project save lock was poisoned");
                    return;
                }
            };
            let current_refs = match refs.lock() {
                Ok(guard) => guard.clone(),
                Err(_) => {
                    tracing::warn!(
                        project_id = %project_id,
                        "project references lock was poisoned; skipping cleanup"
                    );
                    return;
                }
            };
            let project_dir = data_root.join("projects").join(&project_id);
            if let Err(error) =
                collect_project_files(&project_dir, &snapshot, current_refs.as_ref())
            {
                tracing::warn!(%error, project_id = %project_id, "project cleanup failed");
            }
        });
        Self { worker }
    }

    fn submit(&self, snapshot: CleanupSnapshot) -> io::Result<()> {
        self.worker.submit(snapshot)
    }

    pub(crate) fn stop_and_join(&self) -> io::Result<()> {
        self.worker.stop_and_join()
    }
}

/// The persistent files of one Project.
#[derive(Clone, Debug)]
pub struct ProjectFiles {
    data_root: PathBuf,
    project_id: String,
    /// What each revision refers to, shared by the clones of one Project. It
    /// mirrors the `revisions` of `history.json` and is read on first use.
    refs: SharedProjectRefs,
    /// The blobs and value hashes this Project already stored.
    blobs: BlobCache,
    cleanup: Arc<ProjectCleanup>,
    library: LibraryDb,
}

impl ProjectFiles {
    pub(crate) fn new(
        library: LibraryDb,
        project_id: &str,
        refs: SharedProjectRefs,
        cleanup: Arc<ProjectCleanup>,
    ) -> Self {
        Self {
            data_root: library.data_root().to_path_buf(),
            project_id: project_id.to_owned(),
            refs,
            blobs: BlobCache::default(),
            cleanup,
            library,
        }
    }

    /// Returns the Project UUID addressed by these files.
    pub fn project_id(&self) -> io::Result<String> {
        crate::validate_project_id(&self.project_id).map_err(invalid_data)?;
        Ok(self.project_id.clone())
    }

    fn project_dir(&self) -> io::Result<PathBuf> {
        Ok(self.data_root.join("projects").join(self.project_id()?))
    }

    fn blobs(&self) -> io::Result<BlobStore> {
        Ok(BlobStore::new(&self.project_dir()?, self.blobs.clone()))
    }

    fn history_path(&self) -> io::Result<PathBuf> {
        Ok(self.project_dir()?.join("history.json"))
    }

    fn work_path(&self) -> io::Result<PathBuf> {
        Ok(self.project_dir()?.join("work.json"))
    }

    fn revisions_dir(&self) -> io::Result<PathBuf> {
        Ok(self.project_dir()?.join("revisions"))
    }

    fn revision_path(&self, number: RevisionNumber) -> io::Result<PathBuf> {
        Ok(self.revisions_dir()?.join(format!("{number}.json")))
    }

    /// Writes a new Project whose only revision is `session`. A linked Score
    /// makes that revision the score base.
    ///
    /// # Errors
    /// Returns an error when the session or the work state is invalid or a
    /// file cannot be written.
    pub fn create(
        &self,
        source: &CommitSource,
        session: &CreativeSession,
        work: &WorkState,
    ) -> io::Result<()> {
        let session = &session
            .clone()
            .validate_and_normalize()
            .map_err(invalid_data)?;
        let mut work = work.clone();
        work.rescale_nearest(session.arrangement.timebase.ppq);
        let work = &work.validate_and_normalize(session).map_err(invalid_data)?;
        let first = RevisionMeta {
            number: 1,
            created_at_ms: session.updated_at_ms,
            origin: source.origin,
            action: source.action.clone(),
            coalesce: None,
            project_name: session.project_name.clone(),
        };
        let mut index = HistoryIndex::starting_at(first.clone());
        if is_linked(session) {
            index.score_base = Some(first.clone());
        }
        *self.refs_guard()? = Some(BTreeMap::new());
        self.write_revision_document(&first, session)?;
        self.write_work_document(work)?;
        self.write_history_document(&index)
    }

    /// Loads an existing Project, falling back to an older revision when the
    /// newest cannot be read.
    pub fn load(&self) -> Result<LoadedProject, ProjectLoadError> {
        let (mut index, mut recovered) = match self.read_history() {
            Ok((index, refs)) => {
                *self.refs_guard()? = Some(refs);
                (index, false)
            }
            Err(_) => {
                let (index, refs) = self.rebuild_history()?;
                *self.refs_guard()? = Some(refs);
                (index, true)
            }
        };
        let (cursor, head) = self.read_newest_readable(&index)?;
        recovered |= cursor != index.cursor;
        index.cursor = cursor;
        let score_base = match index.score_base.as_ref().map(|meta| meta.number) {
            Some(number) if number == index.head().number => None,
            Some(number) => {
                let session = self.read_session(number).ok();
                if session.is_none() {
                    index.score_base = None;
                }
                session
            }
            None => None,
        };
        let mut work = self.read_work(&head);
        let _save = self.save_guard()?;
        let snapshot = CleanupSnapshot {
            live: live_numbers(&index).collect(),
            live_refs: self.live_refs(&index)?,
            stale_before: None,
        };
        if let Err(error) = collect_project_files(&self.project_dir()?, &snapshot, None) {
            tracing::warn!(%error, "unreferenced project files could not be collected");
        }
        let ids = snapshot
            .live_refs
            .values()
            .flat_map(|revision| revision.ids.iter().cloned())
            .collect::<BTreeSet<_>>();
        let before = work.clone();
        work.retain_ids(&ids);
        if work != before {
            self.write_work_document_locked(&work)?;
        }
        Ok(LoadedProject {
            index,
            head,
            score_base,
            work,
            recovered,
        })
    }

    /// Reads the song of the head revision.
    ///
    /// # Errors
    /// Returns an error when the history or the head revision cannot be read.
    pub fn head_session(&self) -> io::Result<CreativeSession> {
        let (index, _) = self.read_history()?;
        self.read_session(index.head().number)
    }

    pub(crate) fn summary(&self) -> io::Result<crate::ProjectSummary> {
        let (index, _) = self.read_history().or_else(|_| self.rebuild_history())?;
        let head = index.head();
        Ok(crate::ProjectSummary {
            project_id: self.project_id()?,
            name: head
                .project_name
                .clone()
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| "Untitled Project".into()),
            updated_at_ms: head.created_at_ms,
            error: None,
        })
    }

    /// Reads one revision document, brings back its blobs, and validates it.
    fn read_session(&self, number: RevisionNumber) -> io::Result<CreativeSession> {
        let payload = fs::read(self.revision_path(number)?)?;
        let (meta, session) = deserialize_revision_json(&payload).map_err(invalid_data)?;
        if meta.number != number {
            return Err(invalid_data(format!(
                "revision file {number} holds revision {}",
                meta.number
            )));
        }
        let session = self.blobs()?.hydrate(session)?;
        session.validate_and_normalize().map_err(invalid_data)
    }

    /// Reads the newest revision at or before the cursor that can be read.
    fn read_newest_readable(&self, index: &HistoryIndex) -> io::Result<(usize, CreativeSession)> {
        let mut failure = None;
        for cursor in (0..=index.cursor).rev() {
            match self.read_session(index.entries[cursor].number) {
                Ok(session) => return Ok((cursor, session)),
                Err(error) => {
                    failure.get_or_insert(error);
                }
            }
        }
        Err(failure.unwrap_or_else(|| invalid_data("history has no revision")))
    }

    /// Reads the work state at the song's PPQ, or the default for the song
    /// when the file cannot be used.
    fn read_work(&self, song: &CreativeSession) -> WorkState {
        let read = || -> Result<WorkState, String> {
            let payload = fs::read(self.work_path().map_err(|error| error.to_string())?)
                .map_err(|error| error.to_string())?;
            let mut work = deserialize_work(&payload).map_err(|error| error.to_string())?;
            work.rescale_nearest(song.arrangement.timebase.ppq);
            work.validate_and_normalize(song)
        };
        read().unwrap_or_else(|error| {
            tracing::warn!(%error, "work state could not be read; using the default");
            WorkState::for_song(song)
        })
    }

    fn read_history(&self) -> io::Result<(HistoryIndex, BTreeMap<RevisionNumber, RevisionRefs>)> {
        let payload = fs::read(self.history_path()?)?;
        let (index, refs) = deserialize_history(&payload).map_err(invalid_data)?;
        index.validate().map_err(invalid_data)?;
        if live_numbers(&index).any(|number| !refs.contains_key(&number)) {
            return Err(invalid_data("history does not record a revision"));
        }
        Ok((index, refs))
    }

    /// Rebuilds the history from the revision documents, which are the only
    /// record of the line once `history.json` cannot be read.
    fn rebuild_history(
        &self,
    ) -> io::Result<(HistoryIndex, BTreeMap<RevisionNumber, RevisionRefs>)> {
        let mut found = BTreeMap::new();
        for entry in fs::read_dir(self.revisions_dir()?)? {
            let path = entry?.path();
            let Some(number) = revision_number(&path) else {
                continue;
            };
            let Ok(payload) = fs::read(&path) else {
                continue;
            };
            let Ok((meta, session_value)) = deserialize_revision_json(&payload) else {
                continue;
            };
            if meta.number == number {
                let blobs = blob_references(&session_value);
                let Ok(session) = self.blobs()?.hydrate_metadata(session_value) else {
                    continue;
                };
                let revision = RevisionRefs {
                    blobs: blobs.into_iter().collect(),
                    ids: session_ids(&session),
                };
                found.insert(number, (meta, revision, is_linked(&session)));
            }
        }
        let skipped = found.len().saturating_sub(HISTORY_LIMIT);
        let mut entries = Vec::new();
        let mut refs = BTreeMap::new();
        let mut head_is_linked = false;
        for (number, (meta, revision, linked)) in found.into_iter().skip(skipped) {
            refs.insert(number, revision);
            entries.push(meta);
            head_is_linked = linked;
        }
        let Some(last) = entries.last() else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Project has no readable history or revision",
            ));
        };
        let index = HistoryIndex {
            cursor: entries.len() - 1,
            score_base: HistoryIndex::derive_score_base(&entries, head_is_linked),
            next_number: last.number + 1,
            entries,
        };
        Ok((index, refs))
    }

    fn live_refs(
        &self,
        index: &HistoryIndex,
    ) -> io::Result<BTreeMap<RevisionNumber, RevisionRefs>> {
        let live = live_numbers(index).collect::<BTreeSet<_>>();
        let guard = self.refs_guard()?;
        let refs = guard
            .as_ref()
            .ok_or_else(|| io::Error::other("history references are unavailable"))?;
        live.into_iter()
            .map(|number| {
                refs.get(&number)
                    .cloned()
                    .map(|revision| (number, revision))
                    .ok_or_else(|| invalid_data("a live revision has no record of its files"))
            })
            .collect()
    }

    fn refs_guard(
        &self,
    ) -> io::Result<std::sync::MutexGuard<'_, Option<BTreeMap<RevisionNumber, RevisionRefs>>>> {
        self.refs
            .lock()
            .map_err(|error| io::Error::other(format!("revision record lock poisoned: {error}")))
    }

    fn save_guard(&self) -> io::Result<std::sync::MutexGuard<'static, ()>> {
        PROJECT_SAVE_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .map_err(|error| io::Error::other(format!("project save lock poisoned: {error}")))
    }

    fn write_revision_document(
        &self,
        meta: &RevisionMeta,
        session: &CreativeSession,
    ) -> io::Result<()> {
        let _guard = self.save_guard()?;
        let (payload, blobs) = self.blobs()?.externalize(meta, session)?;
        fs::create_dir_all(self.revisions_dir()?)?;
        ensure_storage_capacity(&self.project_dir()?, payload.len() as u64)?;
        write_atomic(&self.revision_path(meta.number)?, &payload)?;
        let mut refs = self.refs_guard()?;
        self.ensure_refs_loaded(&mut refs)?.insert(
            meta.number,
            RevisionRefs {
                blobs: blobs.into_iter().collect(),
                ids: session_ids(session),
            },
        );
        Ok(())
    }

    fn ensure_refs_loaded<'a>(
        &self,
        guard: &'a mut Option<BTreeMap<RevisionNumber, RevisionRefs>>,
    ) -> io::Result<&'a mut BTreeMap<RevisionNumber, RevisionRefs>> {
        if guard.is_none() {
            let refs = match self.read_history() {
                Ok((_, refs)) => refs,
                Err(error) if self.history_path()?.is_file() => return Err(error),
                Err(_) => BTreeMap::new(),
            };
            *guard = Some(refs);
        }
        guard
            .as_mut()
            .ok_or_else(|| io::Error::other("history references are unavailable"))
    }

    fn write_work_document(&self, work: &WorkState) -> io::Result<()> {
        let _guard = self.save_guard()?;
        self.write_work_document_locked(work)
    }

    fn write_work_document_locked(&self, work: &WorkState) -> io::Result<()> {
        let mut refs_guard = self.refs_guard()?;
        let refs = self.ensure_refs_loaded(&mut refs_guard)?;
        let ids = refs
            .values()
            .flat_map(|revision| revision.ids.iter().cloned())
            .collect::<BTreeSet<_>>();
        let mut work = work.clone();
        work.retain_ids(&ids);
        let payload = serialize_work(&work).map_err(invalid_data)?;
        fs::create_dir_all(self.project_dir()?)?;
        ensure_storage_capacity(&self.project_dir()?, payload.len() as u64)?;
        write_atomic(&self.work_path()?, &payload)
    }

    fn write_history_document(&self, index: &HistoryIndex) -> io::Result<()> {
        let _guard = self.save_guard()?;
        let snapshot = {
            let mut refs_guard = self.refs_guard()?;
            let refs = self.ensure_refs_loaded(&mut refs_guard)?;
            let live = live_numbers(index).collect::<BTreeSet<_>>();
            let kept = refs.len();
            refs.retain(|number, _| live.contains(number));
            let dropped = refs.len() != kept;
            let payload = serialize_history(index, refs).map_err(invalid_data)?;
            fs::create_dir_all(self.project_dir()?)?;
            ensure_storage_capacity(&self.project_dir()?, payload.len() as u64)?;
            write_atomic(&self.history_path()?, &payload)?;
            dropped.then(|| CleanupSnapshot {
                live,
                live_refs: refs
                    .iter()
                    .map(|(number, revision)| (*number, revision.clone()))
                    .collect(),
                stale_before: Some(index.next_number),
            })
        };
        if let Some(snapshot) = snapshot
            && let Err(error) = self.cleanup.submit(snapshot)
        {
            tracing::warn!(%error, "unreferenced project files could not be scheduled for collection");
        }
        Ok(())
    }
}

impl ProjectStorage for ProjectFiles {
    fn write_revision(
        &self,
        meta: &RevisionMeta,
        session: &CreativeSession,
    ) -> Result<(), PortError> {
        self.write_revision_document(meta, session)
            .map_err(storage_error)
    }

    fn read_revision(&self, number: RevisionNumber) -> Result<CreativeSession, PortError> {
        self.read_session(number).map_err(storage_error)
    }

    fn write_history(&self, index: &HistoryIndex) -> Result<(), PortError> {
        self.write_history_document(index).map_err(storage_error)
    }

    fn write_work(&self, work: &WorkState) -> Result<(), PortError> {
        self.write_work_document(work).map_err(storage_error)
    }

    fn check_new_references(
        &self,
        previous: &CreativeSession,
        candidate: &CreativeSession,
    ) -> Result<(), PortError> {
        crate::asset::validate_new_references(&self.library, previous, candidate)
            .map_err(PortError::Storage)
    }
}

fn storage_error(error: io::Error) -> PortError {
    PortError::Storage(error.to_string())
}

fn collect_project_files(
    project_dir: &Path,
    snapshot: &CleanupSnapshot,
    current_refs: Option<&BTreeMap<RevisionNumber, RevisionRefs>>,
) -> io::Result<()> {
    match fs::read_dir(project_dir.join("revisions")) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry?;
                let path = entry.path();
                let name = entry.file_name();
                let Some(name) = name.to_str() else {
                    continue;
                };
                if name.starts_with('.') {
                    if temporary_file_is_stale(&entry.metadata()?)
                        && let Err(error) = fs::remove_file(&path)
                        && error.kind() != io::ErrorKind::NotFound
                    {
                        return Err(error);
                    }
                    continue;
                }
                let Some(number) = revision_number(&path) else {
                    continue;
                };
                let stale = !snapshot.live.contains(&number)
                    && snapshot.stale_before.is_none_or(|before| number < before);
                if stale {
                    match fs::remove_file(&path) {
                        Ok(()) => {}
                        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                        Err(error) => return Err(error),
                    }
                }
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut referenced = snapshot
        .live_refs
        .values()
        .flat_map(|revision| revision.blobs.iter().cloned())
        .collect::<BTreeSet<_>>();
    if let Some(current_refs) = current_refs {
        for revision in current_refs.values() {
            referenced.extend(revision.blobs.iter().cloned());
        }
    }
    BlobStore::new(project_dir, BlobCache::default()).remove_unreferenced(&referenced)
}

fn is_linked(session: &CreativeSession) -> bool {
    session
        .score_source
        .as_ref()
        .is_some_and(|source| source.path.is_some())
}

/// Lists the numbers of the revisions on the line and of the score base.
fn live_numbers(index: &HistoryIndex) -> impl Iterator<Item = RevisionNumber> {
    index
        .entries
        .iter()
        .map(|entry| entry.number)
        .chain(index.score_base.as_ref().map(|meta| meta.number))
}

fn revision_number(path: &Path) -> Option<RevisionNumber> {
    if path.extension()? != "json" {
        return None;
    }
    path.file_stem()?.to_str()?.parse().ok()
}

fn session_ids(session: &CreativeSession) -> Vec<String> {
    session
        .arrangement
        .tracks
        .iter()
        .map(|track| track.id.to_string())
        .chain(
            session
                .arrangement
                .mixer
                .buses
                .iter()
                .map(|bus| bus.id.clone()),
        )
        .collect()
}

struct CapacityMeasurement {
    directory: PathBuf,
    available: u64,
    measured_at: Instant,
}

fn ensure_storage_capacity(directory: &Path, payload_bytes: u64) -> io::Result<()> {
    let required_bytes = payload_bytes.saturating_add(STORAGE_HEADROOM_BYTES);
    let Some(available) = cached_available_space(directory)? else {
        return Ok(());
    };
    if available < required_bytes {
        return Err(io::Error::new(
            io::ErrorKind::StorageFull,
            format!(
                "Not enough free disk space for an atomic project save ({required_bytes} bytes required, {available} available)."
            ),
        ));
    }
    Ok(())
}

fn capacity_measurement_is_fresh(
    measured_directory: &Path,
    directory: &Path,
    available: u64,
    elapsed: Duration,
) -> bool {
    measured_directory == directory
        && available >= STORAGE_CAPACITY_CACHE_MIN_BYTES
        && elapsed < STORAGE_CAPACITY_CACHE_TTL
}

fn cached_available_space(directory: &Path) -> io::Result<Option<u64>> {
    let cache = STORAGE_CAPACITY_CACHE.get_or_init(|| Mutex::new(None));
    {
        let guard = cache.lock().map_err(|error| {
            io::Error::other(format!("storage capacity cache lock poisoned: {error}"))
        })?;
        if let Some(measurement) = guard.as_ref()
            && capacity_measurement_is_fresh(
                &measurement.directory,
                directory,
                measurement.available,
                Instant::now().saturating_duration_since(measurement.measured_at),
            )
        {
            return Ok(Some(measurement.available));
        }
    }
    let Some(available) = available_space(directory)? else {
        return Ok(None);
    };
    let mut guard = cache.lock().map_err(|error| {
        io::Error::other(format!("storage capacity cache lock poisoned: {error}"))
    })?;
    *guard = Some(CapacityMeasurement {
        directory: directory.to_path_buf(),
        available,
        measured_at: Instant::now(),
    });
    Ok(Some(available))
}

#[cfg(windows)]
fn available_space(directory: &Path) -> io::Result<Option<u64>> {
    use std::{os::windows::ffi::OsStrExt, ptr::null_mut};
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let mut path = directory.as_os_str().encode_wide().collect::<Vec<_>>();
    path.push(0);
    let mut free_bytes = 0_u64;
    let success =
        unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut free_bytes, null_mut(), null_mut()) };
    if success == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(Some(free_bytes))
    }
}

#[cfg(unix)]
fn available_space(directory: &Path) -> io::Result<Option<u64>> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let path = CString::new(directory.as_os_str().as_bytes()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "path contains a null character",
        )
    })?;
    let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    if unsafe { libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let stats = unsafe { stats.assume_init() };
    let available = (stats.f_bavail as u64).saturating_mul(stats.f_frsize as u64);
    Ok(Some(available))
}

#[cfg(not(any(windows, unix)))]
fn available_space(_directory: &Path) -> io::Result<Option<u64>> {
    Ok(None)
}

fn invalid_data<E: std::fmt::Display>(error: E) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{clip_id, device_id, track_id as tid};
    use riffra_core::now_ms;
    use riffra_core::{
        AudioClip, Origin, ScoreSource, TimelineTick, Track, TrackInstrument, mint_asset_id,
    };

    const PROJECT_ID: &str = "01900000-0000-7000-8000-000000000001";

    fn test_root(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("riffra-project-files-{name}-{}", now_ms()))
    }

    fn files(root: &Path) -> ProjectFiles {
        crate::ProjectStore::new(crate::LibraryDb::open(root).unwrap())
            .project_files(PROJECT_ID)
            .unwrap()
    }

    fn source(action: &str) -> CommitSource {
        CommitSource::new(Origin::Agent, action)
    }

    /// A song with one track whose VST3 plugin holds `state` and a Score body.
    fn song(state: &str, track: &str) -> CreativeSession {
        let mut session = CreativeSession::new(1_000);
        let mut track_model = Track::instrument(tid(track), "Lead".into());
        let mut instrument = TrackInstrument::vst3(
            device_id(&format!("device:{track}")),
            "Synth".into(),
            "Synth.vst3".into(),
        )
        .unwrap();
        instrument.as_vst3_mut().unwrap().state_data = Some(state.into());
        track_model.instrument = Some(instrument);
        session.arrangement.tracks.push(track_model);
        session.score_source = Some(ScoreSource {
            file_name: "score.yaml".into(),
            yaml: format!("meta: {{title: {state}}}").into(),
            path: None,
            bindings: Default::default(),
            production_inputs: Default::default(),
        });
        session
    }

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

    fn index(entries: &[RevisionMeta], cursor: usize, score_base: Option<usize>) -> HistoryIndex {
        HistoryIndex {
            entries: entries.to_vec(),
            cursor,
            score_base: score_base.map(|position| entries[position].clone()),
            next_number: entries.last().unwrap().number + 1,
        }
    }

    fn stored_blob_ref_count(value: &serde_json::Value) -> usize {
        match value {
            serde_json::Value::Object(fields) => fields
                .iter()
                .map(|(key, field)| {
                    let reference = matches!(key.as_str(), "stateData" | "yaml")
                        && field.get("storage").and_then(|storage| storage.as_str()) == Some("ref")
                        && field.get("sha256").is_some_and(|sha256| sha256.is_string());
                    usize::from(reference) + stored_blob_ref_count(field)
                })
                .sum(),
            serde_json::Value::Array(items) => items.iter().map(stored_blob_ref_count).sum(),
            _ => 0,
        }
    }

    fn blob_count(root: &Path) -> usize {
        fs::read_dir(root.join("projects").join(PROJECT_ID).join("blobs"))
            .unwrap()
            .count()
    }

    fn wait_until(mut condition: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !condition() {
            assert!(
                Instant::now() < deadline,
                "condition was not reached in time"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn make_old(path: &Path) {
        let file = fs::File::options().write(true).open(path).unwrap();
        file.set_modified(std::time::SystemTime::now() - Duration::from_secs(120))
            .unwrap();
    }

    #[test]
    fn a_stored_project_reopens_with_its_history_work_and_blobs_only_as_references() {
        // Arrange
        let root = test_root("round-trip");
        let project = files(&root);
        let first = song("state-one", "track:1");
        let second = song("state-two", "track:1");
        project
            .create(
                &source("project.create"),
                &first,
                &WorkState::for_song(&first),
            )
            .unwrap();
        let mut work = WorkState::for_song(&second);
        work.note = "note".into();
        let entries = [meta(1, Origin::Agent), meta(2, Origin::Agent)];
        project.write_revision(&entries[1], &second).unwrap();
        project.write_work(&work).unwrap();
        project.write_history(&index(&entries, 1, None)).unwrap();

        // Act
        let loaded = files(&root).load().unwrap();

        // Assert
        assert_eq!(loaded.index, index(&entries, 1, None));
        assert_eq!(loaded.head, second);
        assert_eq!(loaded.work, work);
        assert!(!loaded.recovered);
        let document = fs::read_to_string(
            root.join("projects")
                .join(PROJECT_ID)
                .join("revisions/2.json"),
        )
        .unwrap();
        assert!(!document.contains("state-two") && !document.contains("meta: {title"));
        let document: serde_json::Value = serde_json::from_str(&document).unwrap();
        assert_eq!(stored_blob_ref_count(&document), 2);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_revision_that_references_an_unregistered_asset_still_loads() {
        // Arrange
        let root = test_root("unknown-asset");
        let mut session = CreativeSession::new(1_000);
        session
            .arrangement
            .tracks
            .push(Track::audio(tid("main"), "Main".into()));
        session.arrangement.audio_clips.push(AudioClip::full_source(
            clip_id("clip:1"),
            "Take".into(),
            tid("main"),
            mint_asset_id(),
            TimelineTick(0),
            48_000,
            4_800,
        ));
        files(&root)
            .create(
                &source("project.create"),
                &session,
                &WorkState::for_song(&session),
            )
            .unwrap();

        // Act
        let loaded = files(&root).load().unwrap();

        // Assert
        assert_eq!(loaded.head.arrangement.audio_clips.len(), 1);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn an_unreadable_history_is_rebuilt_from_the_revisions() {
        // Arrange
        let root = test_root("rebuild");
        let project = files(&root);
        let first = song("state-one", "track:1");
        project
            .create(
                &source("project.create"),
                &first,
                &WorkState::for_song(&first),
            )
            .unwrap();
        let entries = [
            meta(1, Origin::Agent),
            meta(2, Origin::ScoreFile),
            meta(3, Origin::Person),
        ];
        project
            .write_revision(&entries[1], &song("state-two", "track:1"))
            .unwrap();
        project
            .write_revision(&entries[2], &song("state-three", "track:1"))
            .unwrap();
        project.write_history(&index(&entries, 2, Some(1))).unwrap();
        fs::write(
            root.join("projects").join(PROJECT_ID).join("history.json"),
            b"not json",
        )
        .unwrap();

        // Act
        let loaded = files(&root).load().unwrap();

        // Assert
        assert!(loaded.recovered);
        assert_eq!(loaded.index.entries[1..], entries[1..]);
        assert_eq!((loaded.index.cursor, loaded.index.next_number), (2, 4));
        assert_eq!(loaded.index.score_base, None);
        assert_eq!(loaded.head, song("state-three", "track:1"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn an_unreadable_head_falls_back_to_the_newest_readable_revision() {
        // Arrange
        let root = test_root("fallback");
        let project = files(&root);
        let first = song("state-one", "track:1");
        project
            .create(
                &source("project.create"),
                &first,
                &WorkState::for_song(&first),
            )
            .unwrap();
        let entries = [meta(1, Origin::Agent), meta(2, Origin::Agent)];
        project
            .write_revision(&entries[1], &song("state-two", "track:1"))
            .unwrap();
        project.write_history(&index(&entries, 1, None)).unwrap();
        let directory = root.join("projects").join(PROJECT_ID);
        fs::write(directory.join("revisions/2.json"), b"not json").unwrap();

        // Act
        let loaded = files(&root).load().unwrap();

        // Assert
        assert!(loaded.recovered);
        assert_eq!(loaded.index.cursor, 0);
        assert_eq!(loaded.head, first);
        fs::write(directory.join("revisions/1.json"), b"not json").unwrap();
        assert_eq!(
            files(&root).load().unwrap_err().0.kind(),
            io::ErrorKind::InvalidData
        );
        assert!(directory.join("revisions/1.json").is_file());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn collection_keeps_the_line_and_the_score_base_and_drops_the_rest() {
        // Arrange
        let root = test_root("collection");
        let project = files(&root);
        let directory = root.join("projects").join(PROJECT_ID);
        let base = song("score-state", "track:base");
        let line = song("line-state", "track:line");
        let dropped = song("dropped-state", "track:dropped");
        project
            .create(
                &source("project.create"),
                &base,
                &WorkState::for_song(&base),
            )
            .unwrap();
        let entries = [
            meta(1, Origin::ScoreFile),
            meta(2, Origin::Agent),
            meta(3, Origin::Agent),
        ];
        project.write_revision(&entries[1], &line).unwrap();
        project.write_revision(&entries[2], &dropped).unwrap();
        let mut work = WorkState::for_song(&dropped);
        work.track_mut(&tid("track:dropped")).muted = true;
        work.track_mut(&tid("track:line")).muted = true;
        project.write_work(&work).unwrap();
        project.write_history(&index(&entries, 2, Some(0))).unwrap();
        assert_eq!(blob_count(&root), 6);

        // Act: the dropped revision leaves the line, and a new head replaces it.
        let head = song("head-state", "track:head");
        let next = [
            entries[0].clone(),
            entries[1].clone(),
            meta(4, Origin::Agent),
        ];
        project.write_revision(&next[2], &head).unwrap();
        project.write_history(&index(&next, 2, Some(0))).unwrap();

        // Assert
        wait_until(|| !directory.join("revisions/3.json").exists() && blob_count(&root) == 6);
        for number in [1, 2, 4] {
            assert!(directory.join(format!("revisions/{number}.json")).is_file());
        }
        let loaded = files(&root).load().unwrap();
        assert_eq!(loaded.score_base, Some(base));
        assert!(!loaded.work.tracks.contains_key(&tid("track:dropped")));
        assert!(loaded.work.tracks.contains_key(&tid("track:line")));
        let _ = fs::remove_dir_all(root);
    }
    #[test]
    fn background_cleanup_keeps_young_temporary_files_and_work_state() {
        // Arrange
        let root = test_root("background-cleanup");
        let project = files(&root);
        let directory = root.join("projects").join(PROJECT_ID);
        let kept = song("kept-state", "track:kept");
        let dropped = song("dropped-state", "track:dropped");
        project
            .create(
                &source("project.create"),
                &kept,
                &WorkState::for_song(&kept),
            )
            .unwrap();
        let entries = [meta(1, Origin::Agent), meta(2, Origin::Agent)];
        project.write_revision(&entries[1], &dropped).unwrap();
        let mut work = WorkState::for_song(&dropped);
        work.track_mut(&tid("track:dropped")).muted = true;
        project.write_work(&work).unwrap();
        let live_index = HistoryIndex {
            entries: vec![entries[0].clone()],
            cursor: 0,
            score_base: None,
            next_number: 3,
        };
        project.write_history(&live_index).unwrap();
        let work_before = fs::read(directory.join("work.json")).unwrap();
        let revisions = directory.join("revisions");
        let blobs = directory.join("blobs");
        fs::write(revisions.join(".young.tmp"), b"young").unwrap();
        fs::write(blobs.join(".young.tmp"), b"young").unwrap();
        fs::write(revisions.join(".old.tmp"), b"old").unwrap();
        fs::write(blobs.join(".old.tmp"), b"old").unwrap();
        make_old(&revisions.join(".old.tmp"));
        make_old(&blobs.join(".old.tmp"));

        // Act: the dropped revision schedules background collection.
        project.write_history(&live_index).unwrap();

        // Assert
        wait_until(|| {
            !revisions.join(".old.tmp").exists()
                && !blobs.join(".old.tmp").exists()
                && !revisions.join("2.json").exists()
        });
        assert!(revisions.join(".young.tmp").is_file());
        assert!(blobs.join(".young.tmp").is_file());
        assert_eq!(fs::read(directory.join("work.json")).unwrap(), work_before);
        let mut saved = WorkState::for_song(&kept);
        saved.track_mut(&tid("track:dropped")).muted = true;
        project.write_work(&saved).unwrap();
        let saved = deserialize_work(&fs::read(directory.join("work.json")).unwrap()).unwrap();
        assert!(!saved.tracks.contains_key(&tid("track:dropped")));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn work_state_at_another_ppq_is_rounded_and_preserved_on_load() {
        // Arrange
        let root = test_root("work-ppq-rounding");
        let mut session = CreativeSession::new(1_000);
        session.arrangement.timebase.ppq = 7;
        let mut work = WorkState::for_song(&session);
        work.ppq = 960;
        work.loop_range = riffra_core::TimelineLoopRange {
            enabled: true,
            start_tick: TimelineTick(0),
            end_tick: TimelineTick(960),
        };
        work.markers.push(riffra_core::Marker {
            id: "marker:1".into(),
            name: "A".into(),
            tick: 960,
        });
        let project = files(&root);

        // Act
        project
            .create(&source("project.create"), &session, &work)
            .unwrap();
        let loaded = project.load().unwrap();

        // Assert
        assert_eq!(loaded.work.ppq, 7);
        assert_eq!(loaded.work.loop_range.end_tick, TimelineTick(7));
        assert_eq!(loaded.work.markers[0].tick, 7);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn only_a_plentiful_capacity_measurement_for_the_same_directory_is_reused() {
        // Arrange
        let directory = Path::new("project-a");
        let other = Path::new("project-b");
        let plentiful = STORAGE_CAPACITY_CACHE_MIN_BYTES;

        // Act
        let fresh = capacity_measurement_is_fresh(
            directory,
            directory,
            plentiful,
            Duration::from_millis(4_999),
        );
        let expired = capacity_measurement_is_fresh(
            directory,
            directory,
            plentiful,
            STORAGE_CAPACITY_CACHE_TTL,
        );
        let scarce =
            capacity_measurement_is_fresh(directory, directory, plentiful - 1, Duration::ZERO);
        let other_directory =
            capacity_measurement_is_fresh(directory, other, plentiful, Duration::ZERO);

        // Assert
        assert!(fresh);
        assert!(!expired);
        assert!(!scarce);
        assert!(!other_directory);
    }
}
