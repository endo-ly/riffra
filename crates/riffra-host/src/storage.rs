use crate::plugin_state_store::PluginStateStore;
use riffra_core::{
    CreativeSession, PortError, SessionStorage, deserialize_session_document,
    is_supported_schema_version, serialize_session_document,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};
const GENERATIONS_TO_KEEP: usize = 20;
const STORAGE_HEADROOM_BYTES: u64 = 64 * 1024;
const SUMMARY_HEAD_BYTES: u64 = 8 * 1024;
static SESSION_SAVE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

/// Result of loading the active session, including how the load resolved.
#[derive(Debug, Clone)]
pub struct LoadedSession {
    /// The normalized session that was loaded or created.
    pub session: CreativeSession,
    /// Whether a generation was used instead of the active file.
    pub recovered_from_generation: bool,
}

/// Error returned when the active session cannot be loaded safely.
#[derive(Debug)]
pub struct SessionLoadError(pub io::Error);

impl From<io::Error> for SessionLoadError {
    fn from(error: io::Error) -> Self {
        Self(error)
    }
}

impl std::fmt::Display for SessionLoadError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "session could not be loaded: {}", self.0)
    }
}

impl std::error::Error for SessionLoadError {}

/// Persistent session files and generation recovery for one data root.
#[derive(Clone, Debug)]
pub struct SessionStore {
    data_root: PathBuf,
    project_id: String,
}

impl SessionStorage for SessionStore {
    fn save(&self, session: &CreativeSession) -> Result<(), PortError> {
        SessionStore::save(self, session).map_err(|error| PortError::Storage(error.to_string()))
    }
}

impl SessionStore {
    /// Creates a store rooted at one Project container.
    pub fn new(data_root: &Path, project_id: &str) -> Self {
        Self {
            data_root: data_root.to_path_buf(),
            project_id: project_id.to_owned(),
        }
    }

    /// Returns the Project UUID addressed by this store.
    pub fn project_id(&self) -> io::Result<String> {
        crate::validate_project_id(&self.project_id).map_err(invalid_data)?;
        Ok(self.project_id.clone())
    }

    fn project_dir(&self) -> io::Result<PathBuf> {
        Ok(self.data_root.join("projects").join(self.project_id()?))
    }

    fn generations_dir(&self) -> io::Result<PathBuf> {
        Ok(self.project_dir()?.join("generations"))
    }

    fn plugin_states(&self) -> io::Result<PluginStateStore> {
        Ok(PluginStateStore::new(&self.project_dir()?))
    }

    fn current_path(&self) -> io::Result<PathBuf> {
        Ok(self.project_dir()?.join("session.json"))
    }

    /// Creates the Project and generation directories when they are missing.
    pub fn ensure_layout(&self) -> io::Result<()> {
        fs::create_dir_all(self.generations_dir()?)
    }

    /// Loads an existing Project without creating a replacement session.
    pub fn load_existing(&self) -> Result<LoadedSession, SessionLoadError> {
        self.ensure_layout()?;
        self.load_saved()?.ok_or_else(|| {
            SessionLoadError(io::Error::new(
                io::ErrorKind::NotFound,
                "Project has no readable session or generation",
            ))
        })
    }

    fn load_saved(&self) -> Result<Option<LoadedSession>, SessionLoadError> {
        let current = self.current_path()?;
        if current.is_file() {
            match self.read_active(&current) {
                Ok(session) => {
                    return Ok(Some(LoadedSession {
                        session,
                        recovered_from_generation: false,
                    }));
                }
                Err(error) => {
                    if let Some(session) = self.newest_valid_generation()? {
                        return Ok(Some(LoadedSession {
                            session,
                            recovered_from_generation: true,
                        }));
                    }
                    // A corrupt current session with no valid generation is a
                    // hard load failure. Creating a new file here would destroy
                    // the only recoverable copy of the user's session.
                    return Err(SessionLoadError(error));
                }
            }
        }

        Ok(self
            .newest_valid_generation()?
            .map(|session| LoadedSession {
                session,
                recovered_from_generation: true,
            }))
    }

    /// Reads and validates the active session without touching the original on failure.
    fn read_active(&self, path: &Path) -> Result<CreativeSession, io::Error> {
        let payload = fs::read(path)?;
        let mut session = deserialize_session_document(&payload)
            .map_err(|error| corrupt_io_error(&format!("current session is invalid: {error}")))?;
        self.plugin_states()?
            .hydrate(&mut session)
            .map_err(|error| corrupt_io_error(&error.to_string()))?;
        let session = session
            .validate_and_normalize()
            .map_err(|error| corrupt_io_error(&error))?;
        crate::asset::validate_session_references(&self.data_root, &session)
            .map_err(|error| corrupt_io_error(&error))?;
        Ok(session)
    }

    fn newest_valid_generation(&self) -> io::Result<Option<CreativeSession>> {
        for candidate in self.generation_files_newest_first()? {
            if let Ok(session) = self.read_generation(&candidate) {
                return Ok(Some(session));
            }
        }
        Ok(None)
    }

    /// Reads a generation using the current schema. Recovery never offers a
    /// session the app cannot open.
    fn read_generation(&self, path: &Path) -> io::Result<CreativeSession> {
        let payload = fs::read(path)?;
        let mut session = deserialize_session_document(&payload).map_err(invalid_data)?;
        self.plugin_states()?
            .hydrate(&mut session)
            .map_err(invalid_data)?;
        let session = session.validate_and_normalize().map_err(invalid_data)?;
        crate::asset::validate_session_references(&self.data_root, &session)
            .map_err(invalid_data)?;
        Ok(session)
    }

    /// Saves a normalized session using generation backup and atomic replace.
    ///
    /// # Errors
    /// Returns an I/O or validation error without replacing the active file.
    pub fn save(&self, session: &CreativeSession) -> io::Result<()> {
        // Multiple async Tauri commands can now reach the persistence boundary
        // at the same time. Serialize the generation/current swap so two
        // saves cannot copy, replace, or prune each other's files.
        let _save_guard = SESSION_SAVE_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .map_err(|error| io::Error::other(format!("session save lock poisoned: {error}")))?;
        let mut normalized = session
            .clone()
            .validate_and_normalize()
            .map_err(invalid_data)?;
        crate::asset::validate_session_references(&self.data_root, &normalized)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        self.ensure_layout()?;
        let plugin_states = self.plugin_states()?;
        plugin_states.externalize(&mut normalized)?;
        let current = self.current_path()?;
        let payload = serialize_session_document(&normalized)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let current_bytes = current
            .metadata()
            .map(|metadata| metadata.len())
            .unwrap_or_default();
        let project_dir = self.project_dir()?;
        ensure_storage_capacity(
            &project_dir,
            required_space(payload.len() as u64, current_bytes),
        )?;
        if current.is_file() {
            let generation =
                self.generations_dir()?
                    .join(format!("{}-{}.json", now_ms(), std::process::id()));
            fs::copy(&current, generation)?;
        }
        let temporary =
            project_dir.join(format!(".current-{}-{}.tmp", std::process::id(), now_ms()));
        {
            let mut file = File::create(&temporary)?;
            file.write_all(&payload)?;
            file.sync_all()?;
        }

        replace_file(&temporary, &current)?;
        self.prune_generations()?;
        // Collection is housekeeping the next save repeats; it must not fail
        // a stored Session.
        if let Err(error) = self.collect_unreferenced_plugin_states(&plugin_states, &current) {
            tracing::warn!(%error, "unreferenced plugin state could not be collected");
        }
        Ok(())
    }

    fn collect_unreferenced_plugin_states(
        &self,
        plugin_states: &PluginStateStore,
        current: &Path,
    ) -> io::Result<()> {
        let mut documents = self.generation_files_newest_first()?;
        documents.push(current.to_path_buf());
        plugin_states.remove_unreferenced(&documents)
    }

    /// Lists readable generation metadata from newest to oldest.
    pub fn recovery_candidates(&self) -> io::Result<Vec<RecoveryCandidate>> {
        self.ensure_layout()?;
        let mut candidates = Vec::new();
        for path in self.generation_files_newest_first()? {
            let Ok(payload) = fs::read(&path) else {
                continue;
            };
            let Some(mut metadata) = peek_recovery_metadata(&payload) else {
                continue;
            };
            metadata.file_name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_owned();
            candidates.push(metadata);
        }
        Ok(candidates)
    }

    /// Reads the active Session and every saved generation for reference audits.
    ///
    /// # Errors
    /// Returns an error if any saved Session cannot be validated safely.
    pub fn saved_sessions(&self) -> io::Result<Vec<CreativeSession>> {
        let current = self.current_path()?;
        let mut sessions = Vec::new();
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_file() => {
                sessions.push(self.read_active(&current)?);
            }
            Ok(_) => {
                return Err(invalid_data("current Session is not a regular file"));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let generations = self.generations_dir()?;
        let mut paths = Vec::new();
        for entry in fs::read_dir(generations)? {
            let entry = entry?;
            let path = entry.path();
            if !path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
            {
                continue;
            }
            if !entry.file_type()?.is_file() {
                return Err(invalid_data(format!(
                    "Session generation is not a regular file: {}",
                    path.display()
                )));
            }
            paths.push(path);
        }
        paths.sort_by(|left, right| right.file_name().cmp(&left.file_name()));
        for path in paths {
            sessions.push(self.read_generation(&path)?);
        }
        if sessions.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "project has no saved Session to inspect",
            ));
        }
        Ok(sessions)
    }

    /// Restores one validated generation as the active session.
    ///
    /// # Errors
    /// Returns an error for an unsafe generation name or an invalid generation
    /// payload.
    pub fn restore_generation(&self, file_name: &str) -> io::Result<CreativeSession> {
        if file_name.trim().is_empty()
            || file_name
                != Path::new(file_name)
                    .file_name()
                    .and_then(|value| value.to_str())
                    .unwrap_or_default()
            || !file_name.ends_with(".json")
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Recovery generation name is invalid.",
            ));
        }
        let path = self.generations_dir()?.join(file_name);
        let session = self.read_generation(&path)?;
        self.save(&session)?;
        Ok(session)
    }

    fn generation_files_newest_first(&self) -> io::Result<Vec<PathBuf>> {
        let mut files = fs::read_dir(self.generations_dir()?)?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
            })
            .collect::<Vec<_>>();
        files.sort_by(|left, right| right.file_name().cmp(&left.file_name()));
        Ok(files)
    }

    fn prune_generations(&self) -> io::Result<()> {
        for stale in self
            .generation_files_newest_first()?
            .into_iter()
            .skip(GENERATIONS_TO_KEEP)
        {
            let _ = fs::remove_file(stale);
        }
        Ok(())
    }

    pub(crate) fn summary(&self) -> io::Result<crate::ProjectSummary> {
        let path = self.current_path()?;
        if let Some(fields) = read_summary_head(&path)? {
            return Ok(project_summary(
                self.project_id()?,
                fields.project_name,
                fields.updated_at_ms,
            ));
        }

        let payload = fs::read(path)?;
        let session = deserialize_session_document(&payload).map_err(invalid_data)?;
        Ok(project_summary(
            self.project_id()?,
            session.project_name,
            session.updated_at_ms,
        ))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct SessionSummaryHead {
    schema_version: u32,
    session: SessionSummaryFields,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct SessionSummaryFields {
    #[serde(rename = "sessionId")]
    _session_id: String,
    updated_at_ms: u64,
    project_name: Option<String>,
}

fn read_summary_head(path: &Path) -> io::Result<Option<SessionSummaryFields>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(SUMMARY_HEAD_BYTES)
        .read_to_end(&mut bytes)?;
    Ok(parse_summary_head(&bytes))
}

fn parse_summary_head(bytes: &[u8]) -> Option<SessionSummaryFields> {
    let lines = bytes
        .split_inclusive(|byte| *byte == b'\n')
        .take(6)
        .collect::<Vec<_>>();
    if lines.len() != 6 || !lines[5].ends_with(b"\n") {
        return None;
    }

    let joined = lines.concat();
    let text = std::str::from_utf8(&joined).ok()?;
    let lines = text.lines().collect::<Vec<_>>();
    if lines.len() != 6
        || lines[0].trim() != "{"
        || !line_has_json_key(lines[1], "schemaVersion")
        || !line_has_json_key(lines[2], "session")
        || !line_has_json_key(lines[3], "sessionId")
        || !line_has_json_key(lines[4], "updatedAtMs")
        || !line_has_json_key(lines[5], "projectName")
    {
        return None;
    }

    let mut document = text.to_owned();
    let last_non_whitespace = document.trim_end().len().checked_sub(1)?;
    if document.as_bytes()[last_non_whitespace] != b',' {
        return None;
    }
    document.remove(last_non_whitespace);
    document.push_str("  }\n}\n");

    let head: SessionSummaryHead = serde_json::from_str(&document).ok()?;
    is_supported_schema_version(head.schema_version).then_some(head.session)
}

fn line_has_json_key(line: &str, key: &str) -> bool {
    line.trim_start()
        .strip_prefix('"')
        .and_then(|line| line.strip_prefix(key))
        .and_then(|line| line.strip_prefix('"'))
        .is_some_and(|line| line.trim_start().starts_with(':'))
}

fn project_summary(
    project_id: String,
    project_name: Option<String>,
    updated_at_ms: u64,
) -> crate::ProjectSummary {
    crate::ProjectSummary {
        project_id,
        name: project_name
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| "Untitled Project".into()),
        updated_at_ms,
        error: None,
    }
}

/// Extracts recovery-listing metadata from a session document without
/// validating Asset references, so listing candidates never touches the Asset
/// store.
fn peek_recovery_metadata(payload: &[u8]) -> Option<RecoveryCandidate> {
    let session = deserialize_session_document(payload).ok()?;
    Some(RecoveryCandidate {
        file_name: String::new(),
        updated_at_ms: session.updated_at_ms,
        session_id: session.session_id,
        project_name: session.project_name,
        note: session.settings.note,
    })
}

fn required_space(payload_bytes: u64, current_bytes: u64) -> u64 {
    payload_bytes
        .saturating_add(current_bytes)
        .saturating_add(STORAGE_HEADROOM_BYTES)
}

fn ensure_storage_capacity(directory: &Path, required_bytes: u64) -> io::Result<()> {
    let Some(available) = available_space(directory)? else {
        return Ok(());
    };
    if available < required_bytes {
        return Err(io::Error::new(
            io::ErrorKind::StorageFull,
            format!(
                "Not enough free disk space for an atomic session save ({} bytes required, {} available).",
                required_bytes, available
            ),
        ));
    }
    Ok(())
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

#[cfg(not(windows))]
fn available_space(_directory: &Path) -> io::Result<Option<u64>> {
    Ok(None)
}

fn corrupt_io_error(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_owned())
}

fn invalid_data<E: std::fmt::Display>(error: E) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

/// Replaces a session file without deleting the old file first. Windows does
/// not let `std::fs::rename` overwrite an existing destination, so use the
/// native replace primitive there; the fallback platforms already provide an
/// atomic same-filesystem rename.
pub fn replace_file(temporary: &Path, destination: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
        };
        let mut source = temporary.as_os_str().encode_wide().collect::<Vec<_>>();
        source.push(0);
        let mut target = destination.as_os_str().encode_wide().collect::<Vec<_>>();
        target.push(0);
        let success = unsafe {
            MoveFileExW(
                source.as_ptr(),
                target.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if success == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        fs::rename(temporary, destination)
    }
}

/// Returns the current Unix timestamp in milliseconds.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

/// Metadata displayed for one recoverable session generation.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryCandidate {
    /// Generation filename relative to the generations directory.
    pub file_name: String,
    /// Session update timestamp stored in the generation.
    pub updated_at_ms: u64,
    /// Session identity stored in the generation.
    pub session_id: String,
    /// Optional project display name.
    pub project_name: Option<String>,
    /// Session note stored in the generation.
    pub note: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_core::{AssetId, AssetKind, AudioClip, TimelineTick, Track, mint_asset_id};

    const TEST_PROJECT_ID: &str = "01900000-0000-7000-8000-000000000001";

    fn test_root(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("riffra-{name}-{}", now_ms()))
    }

    fn write_wav(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"RIFF\0\0\0\0WAVE").unwrap();
    }

    fn push_audio_clip(session: &mut CreativeSession, id: &str, name: &str, asset_id: AssetId) {
        if session.arrangement.tracks.is_empty() {
            session
                .arrangement
                .tracks
                .push(Track::audio("main".into(), "Main".into()));
        }
        session.arrangement.audio_clips.push(AudioClip::full_source(
            id.into(),
            name.into(),
            "main".into(),
            asset_id,
            TimelineTick(0),
            48_000,
            4_800,
        ));
    }

    #[test]
    fn keeps_last_valid_generation_when_current_is_corrupt() {
        let root = test_root("recovery");
        let store = SessionStore::new(&root, TEST_PROJECT_ID);
        let mut first = CreativeSession::new(now_ms());
        first.settings.note = "recover me".into();
        store.save(&first).unwrap();
        let mut second = first.clone();
        second.settings.note = "newer".into();
        store.save(&second).unwrap();
        fs::write(
            root.join("projects")
                .join(TEST_PROJECT_ID)
                .join("session.json"),
            b"not json",
        )
        .unwrap();

        let loaded = store.load_existing().unwrap();
        assert!(loaded.recovered_from_generation);
        assert_eq!(loaded.session.settings.note, "recover me");
        assert!(!store.recovery_candidates().unwrap().is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_project_without_a_corrupt_generation_offers_no_recovery() {
        let root = test_root("no-recovery");
        let store = SessionStore::new(&root, TEST_PROJECT_ID);
        store.save(&CreativeSession::new(now_ms())).unwrap();

        assert!(store.recovery_candidates().unwrap().is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn refuses_to_replace_a_corrupt_current_when_no_generation_exists() {
        let root = test_root("corrupt-without-recovery");
        let store = SessionStore::new(&root, TEST_PROJECT_ID);
        store.ensure_layout().unwrap();
        let current = root
            .join("projects")
            .join(TEST_PROJECT_ID)
            .join("session.json");
        fs::write(&current, b"not json").unwrap();
        let original = fs::read(&current).unwrap();

        let error = store.load_existing().unwrap_err();
        assert_eq!(error.0.kind(), io::ErrorKind::InvalidData);
        assert_eq!(fs::read(&current).unwrap(), original);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn an_unversioned_session_is_rejected_without_changing_the_file() {
        // Arrange
        let root = test_root("unversioned");
        let store = SessionStore::new(&root, TEST_PROJECT_ID);
        store.ensure_layout().unwrap();
        let current = root
            .join("projects")
            .join(TEST_PROJECT_ID)
            .join("session.json");
        fs::write(
            &current,
            serde_json::to_vec(&CreativeSession::new(now_ms())).unwrap(),
        )
        .unwrap();
        let original = fs::read(&current).unwrap();

        // Act
        let error = store.load_existing().unwrap_err();

        // Assert
        assert!(
            error
                .to_string()
                .contains("unsupported session schema version")
        );
        assert_eq!(fs::read(&current).unwrap(), original);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn loads_and_round_trips_a_session() {
        let root = test_root("roundtrip");
        let store = SessionStore::new(&root, TEST_PROJECT_ID);
        let mut session = CreativeSession::new(now_ms());
        session.project_name = Some("Clean".into());
        session
            .arrangement
            .tracks
            .push(Track::instrument("voice".into(), "Voice".into()));
        session.arrangement.midi_clips.push(riffra_core::MidiClip {
            id: "clip".into(),
            name: "Voice".into(),
            track_id: "voice".into(),
            asset_id: None,
            start_tick: TimelineTick(0),
            duration_ticks: 960,
            notes: vec![
                riffra_core::MidiNote {
                    id: "one".into(),
                    note: 60,
                    start_tick: TimelineTick(0),
                    duration_ticks: 240,
                    velocity: 100,
                    channel: 1,
                    lyric: Some("き".into()),
                },
                riffra_core::MidiNote {
                    id: "two".into(),
                    note: 62,
                    start_tick: TimelineTick(240),
                    duration_ticks: 240,
                    velocity: 100,
                    channel: 1,
                    lyric: None,
                },
            ],
            events: vec![],
            instrument_control_events: vec![],
            muted: false,
            loop_enabled: false,
            recording_take_id: None,
        });
        store.save(&session).unwrap();
        let loaded = store.load_existing().unwrap();
        assert_eq!(loaded.session.project_name.as_deref(), Some("Clean"));
        let notes = &loaded.session.arrangement.midi_clips[0].notes;
        assert_eq!(notes[0].lyric.as_deref(), Some("き"));
        assert_eq!(notes[1].lyric, None);
        let summary = store.summary().unwrap();
        assert_eq!(summary.name, "Clean");
        assert_eq!(summary.updated_at_ms, session.updated_at_ms);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn summary_reads_only_the_head_of_large_sessions() {
        // Arrange
        let root = test_root("summary-large-head");
        let store = SessionStore::new(&root, TEST_PROJECT_ID);
        store.ensure_layout().unwrap();
        let mut session = CreativeSession::new(1_234);
        session.project_name = Some("日本語, \"引用\"\n二行目".into());
        session.score_source = Some(riffra_core::ScoreSource {
            file_name: "score.yaml".into(),
            yaml: "日".repeat(64 * 1024),
            path: None,
            bindings: Default::default(),
            production_inputs: Default::default(),
        });
        let mut payload = String::from_utf8(serialize_session_document(&session).unwrap()).unwrap();
        let yaml_start = payload.find("\"yaml\": \"").unwrap() + "\"yaml\": \"".len();
        assert!(yaml_start < SUMMARY_HEAD_BYTES as usize);
        if (SUMMARY_HEAD_BYTES as usize - yaml_start).is_multiple_of('日'.len_utf8()) {
            session.score_source.as_mut().unwrap().yaml.push('日');
            payload = String::from_utf8(serialize_session_document(&session).unwrap()).unwrap();
        }
        let yaml_start = payload.find("\"yaml\": \"").unwrap() + "\"yaml\": \"".len();
        assert_ne!(
            (SUMMARY_HEAD_BYTES as usize - yaml_start) % '日'.len_utf8(),
            0
        );
        let arrangement = payload.find("\"arrangement\":").unwrap();
        let corrupted = format!(
            "{}\"arrangement\": false,\n    \"settings\": {{}}\n  }}\n}}\n",
            &payload[..arrangement]
        );
        let current = root
            .join("projects")
            .join(TEST_PROJECT_ID)
            .join("session.json");
        fs::write(&current, corrupted.as_bytes()).unwrap();

        // Act
        let summary = store.summary().unwrap();
        let load = store.load_existing();

        // Assert
        assert!(fs::metadata(&current).unwrap().len() > SUMMARY_HEAD_BYTES);
        assert_eq!(summary.name, "日本語, \"引用\"\n二行目");
        assert_eq!(summary.updated_at_ms, 1_234);
        assert!(summary.error.is_none());
        assert!(load.is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn summary_reads_fields_in_any_order() {
        // Arrange
        let root = test_root("summary-field-order");
        let store = SessionStore::new(&root, TEST_PROJECT_ID);
        store.ensure_layout().unwrap();
        let current = root
            .join("projects")
            .join(TEST_PROJECT_ID)
            .join("session.json");
        let mut session = CreativeSession::new(5_678);
        session.project_name = Some("Reordered Fields".into());
        session.score_source = Some(riffra_core::ScoreSource {
            file_name: "score.yaml".into(),
            yaml: "score".into(),
            path: None,
            bindings: Default::default(),
            production_inputs: Default::default(),
        });
        let legacy_order = format!(
            "{{\n  \"schemaVersion\": {},\n  \"session\": {{\n    \"scoreSource\": {},\n    \"sessionId\": {},\n    \"updatedAtMs\": {},\n    \"projectName\": {},\n    \"arrangement\": {},\n    \"settings\": {}\n  }}\n}}\n",
            riffra_core::SESSION_SCHEMA_VERSION,
            serde_json::to_string(&session.score_source).unwrap(),
            serde_json::to_string(&session.session_id).unwrap(),
            session.updated_at_ms,
            serde_json::to_string(&session.project_name).unwrap(),
            serde_json::to_string(&session.arrangement).unwrap(),
            serde_json::to_string(&session.settings).unwrap(),
        );
        fs::write(&current, legacy_order).unwrap();

        // Act
        let old_order_summary = store.summary().unwrap();
        // Assert
        assert_eq!(old_order_summary.name, "Reordered Fields");
        assert_eq!(old_order_summary.updated_at_ms, 5_678);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn save_rejects_a_session_with_an_unknown_asset_reference() {
        let root = test_root("save-unknown-asset");
        let store = SessionStore::new(&root, TEST_PROJECT_ID);
        let mut session = CreativeSession::new(now_ms());
        push_audio_clip(&mut session, "clip:unknown", "unknown", mint_asset_id());

        let error = store.save(&session).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(
            !root
                .join("projects")
                .join(TEST_PROJECT_ID)
                .join("session.json")
                .exists()
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn load_rejects_a_current_session_with_an_unknown_asset_reference() {
        let root = test_root("load-unknown-asset");
        let store = SessionStore::new(&root, TEST_PROJECT_ID);
        store.ensure_layout().unwrap();
        let current = root
            .join("projects")
            .join(TEST_PROJECT_ID)
            .join("session.json");

        let mut session = CreativeSession::new(now_ms());
        push_audio_clip(&mut session, "clip:unknown", "unknown", mint_asset_id());
        let payload = serialize_session_document(&session).unwrap();
        fs::write(&current, &payload).unwrap();
        let original = fs::read(&current).unwrap();

        // Load must reject the unknown reference rather than adopting an
        // unrecoverable session, and must never overwrite the original file.
        let error = store.load_existing().unwrap_err();
        assert_eq!(error.0.kind(), io::ErrorKind::InvalidData);
        assert_eq!(fs::read(&current).unwrap(), original);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn load_falls_back_to_a_valid_generation_when_current_has_unknown_asset() {
        let root = test_root("load-fallback-generation");
        let store = SessionStore::new(&root, TEST_PROJECT_ID);
        store.ensure_layout().unwrap();

        // A valid generation that references no external asset.
        let mut generation = CreativeSession::new(now_ms());
        generation.project_name = Some("Recoverable".into());
        let generation_payload = serialize_session_document(&generation).unwrap();
        fs::write(
            root.join("projects")
                .join(TEST_PROJECT_ID)
                .join("generations")
                .join(format!("{}-{}.json", now_ms(), std::process::id())),
            &generation_payload,
        )
        .unwrap();

        // Current session references an unknown asset and must be rejected.
        let current = root
            .join("projects")
            .join(TEST_PROJECT_ID)
            .join("session.json");
        let mut session = CreativeSession::new(now_ms());
        push_audio_clip(&mut session, "clip:unknown", "unknown", mint_asset_id());
        fs::write(&current, serialize_session_document(&session).unwrap()).unwrap();

        let loaded = store.load_existing().unwrap();
        assert!(loaded.recovered_from_generation);
        assert_eq!(loaded.session.project_name.as_deref(), Some("Recoverable"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn save_accepts_a_registered_asset_when_its_content_file_is_missing() {
        let root = test_root("save-missing-content");
        let wav = root.join("take.wav");
        write_wav(&wav);
        let asset_id = crate::asset::register(
            &root,
            AssetKind::Audio,
            "take",
            &wav.to_string_lossy(),
            None,
        )
        .unwrap();
        std::fs::remove_file(&wav).unwrap();

        let mut session = CreativeSession::new(now_ms());
        push_audio_clip(&mut session, "clip:asset-backed", "asset-backed", asset_id);
        SessionStore::new(&root, TEST_PROJECT_ID)
            .save(&session)
            .unwrap();
        assert!(
            root.join("projects")
                .join(TEST_PROJECT_ID)
                .join("session.json")
                .is_file()
        );
        let _ = fs::remove_dir_all(root);
    }
}
