//! Shared handle to the Library database (`library/riffra.db`).

use crate::LatestWorker;
use riffra_core::{CreativeSession, WorkState};
use rusqlite::Connection;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

const SESSION_SYNC_DEBOUNCE: Duration = Duration::from_secs(1);
const BUSY_TIMEOUT_MS: u64 = 5_000;

fn database_path(data_root: &Path) -> PathBuf {
    data_root.join("library").join("riffra.db")
}

fn open_connection(data_root: &Path) -> Result<Connection, String> {
    let directory = data_root.join("library");
    fs::create_dir_all(&directory)
        .map_err(|error| format!("Library directory could not be created: {error}"))?;
    let connection = Connection::open(database_path(data_root))
        .map_err(|error| format!("Library database could not be opened: {error}"))?;
    connection
        .busy_timeout(Duration::from_millis(BUSY_TIMEOUT_MS))
        .map_err(|error| format!("Library database busy timeout could not be set: {error}"))?;
    connection
        .execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")
        .map_err(|error| format!("Library database pragmas could not be set: {error}"))?;
    ensure_schema(&connection)?;
    Ok(connection)
}

/// Final schema for the Library Read Model store.
///
/// Canonical Production Assets (`audio`/`midi`/`sample`/`generationDefinition`) are owned by the shared `assets` store, whose schema
/// is defined once in `asset::ensure_assets_schema`. Library Read
/// Model entries (project/plugin/recording-capture) live in `library_entries`.
/// Provenance relations between canonical Assets use `asset_relations`.
fn ensure_schema(connection: &Connection) -> Result<(), String> {
    if crate::asset::library_schema_is_current(connection)? {
        return Ok(());
    }
    crate::asset::ensure_assets_schema(connection)?;
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS asset_relations (
                 asset_id TEXT NOT NULL,
                 related_asset_id TEXT NOT NULL,
                 relation TEXT NOT NULL,
                 PRIMARY KEY (asset_id, related_asset_id, relation)
             );
             CREATE TABLE IF NOT EXISTS library_entries (
                 id TEXT PRIMARY KEY,
                 name TEXT NOT NULL,
                 kind TEXT NOT NULL,
                 path TEXT,
                 tag TEXT,
                 note TEXT,
                 created_at_ms INTEGER,
                 updated_at_ms INTEGER,
                 stability TEXT NOT NULL DEFAULT 'unknown'
             );
             CREATE INDEX IF NOT EXISTS idx_library_entries_updated
                 ON library_entries(updated_at_ms DESC);
             CREATE INDEX IF NOT EXISTS idx_library_entries_kind ON library_entries(kind);",
        )
        .map_err(|error| format!("Library schema could not be prepared: {error}"))?;
    ensure_instrument_schema(connection)?;
    crate::asset::mark_library_schema_current(connection)
}

fn ensure_instrument_schema(connection: &Connection) -> Result<(), String> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS instrument_preferences (
                 instrument_id TEXT PRIMARY KEY,
                 favorite INTEGER NOT NULL DEFAULT 0 CHECK (favorite IN (0, 1)),
                 category_override TEXT,
                 updated_at_ms INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS instrument_user_tags (
                 instrument_id TEXT NOT NULL,
                 tag TEXT NOT NULL COLLATE NOCASE,
                 PRIMARY KEY (instrument_id, tag)
             );
             CREATE TABLE IF NOT EXISTS instrument_collections (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 name TEXT NOT NULL COLLATE NOCASE UNIQUE,
                 created_at_ms INTEGER NOT NULL,
                 updated_at_ms INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS instrument_collection_items (
                 collection_id INTEGER NOT NULL,
                 instrument_id TEXT NOT NULL,
                 PRIMARY KEY (collection_id, instrument_id)
             );",
        )
        .map_err(|error| format!("instrument library schema could not be prepared: {error}"))
}

/// Shareable handle to the Library database connection.
#[derive(Clone)]
pub struct LibraryDb {
    store: Arc<SessionStore>,
    worker: Arc<LatestWorker<HashMap<String, SessionRecord>>>,
}

impl std::fmt::Debug for LibraryDb {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LibraryDb")
            .field("data_root", &self.store.data_root)
            .finish_non_exhaustive()
    }
}

struct SessionStore {
    connection: Mutex<Connection>,
    data_root: PathBuf,
    state: Mutex<SessionSyncState>,
    write_gate: Mutex<()>,
}

#[derive(Default)]
struct SessionSyncState {
    synced: HashMap<String, SyncedSession>,
    latest_seq: HashMap<String, u64>,
    next_seq: u64,
}

struct SyncedSession {
    key: SessionKey,
    updated_at_ms: u64,
    seq: u64,
}

#[derive(PartialEq, Eq)]
struct SessionKey {
    project_name: Option<String>,
    note: Option<String>,
}

struct SessionRecord {
    project_id: String,
    project_name: Option<String>,
    note: Option<String>,
    updated_at_ms: u64,
    seq: u64,
}

impl LibraryDb {
    /// Opens the Library database for a DataRoot, initializing its pragmas and
    /// schema once.
    ///
    /// # Errors
    /// Returns an error when the database directory cannot be created, the
    /// database cannot be opened, or its pragmas or schema cannot be prepared.
    pub fn open(data_root: &Path) -> Result<Self, String> {
        let connection = open_connection(data_root)?;
        let store = Arc::new(SessionStore {
            connection: Mutex::new(connection),
            data_root: data_root.to_path_buf(),
            state: Mutex::new(SessionSyncState::default()),
            write_gate: Mutex::new(()),
        });
        let worker_store = Arc::clone(&store);
        let worker = Arc::new(LatestWorker::new(
            "riffra-library-sync",
            SESSION_SYNC_DEBOUNCE,
            move |records| worker_store.write_pending(records),
        ));
        Ok(Self { store, worker })
    }

    /// Returns the DataRoot this database belongs to.
    pub fn data_root(&self) -> &Path {
        &self.store.data_root
    }

    /// Locks the underlying SQLite connection.
    ///
    /// # Errors
    /// Returns an error when the connection lock was poisoned.
    pub fn lock(&self) -> Result<MutexGuard<'_, Connection>, String> {
        self.store
            .connection
            .lock()
            .map_err(|_| "Library database lock was poisoned".to_owned())
    }

    /// Stops the session index worker after flushing pending updates.
    ///
    /// # Errors
    /// Returns an error when the worker could not be joined.
    pub fn shutdown(&self) -> Result<(), String> {
        self.worker
            .stop_and_join()
            .map_err(|error| error.to_string())
    }

    /// Runs `PRAGMA wal_checkpoint(TRUNCATE)` on the shared connection.
    ///
    /// # Errors
    /// Returns an error when the database is busy or the checkpoint fails.
    pub fn checkpoint_truncate(&self) -> Result<(), String> {
        let connection = self.lock()?;
        connection
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .map_err(|error| format!("Library database checkpoint failed: {error}"))
    }

    pub(crate) fn sync_session(
        &self,
        project_id: &str,
        session: &CreativeSession,
        work: &WorkState,
    ) -> Result<(), String> {
        let key = SessionKey {
            project_name: session.project_name.clone(),
            note: (!work.note.is_empty()).then(|| work.note.clone()),
        };
        let action = {
            let mut state = self
                .store
                .state
                .lock()
                .map_err(|_| "Library session index lock was poisoned".to_owned())?;
            let existing = state
                .synced
                .get(project_id)
                .map(|synced| (synced.key == key, synced.updated_at_ms));
            let pending = match existing {
                Some((true, updated_at_ms)) if updated_at_ms == session.updated_at_ms => {
                    return Ok(());
                }
                Some((true, _)) => true,
                Some((false, _)) | None => false,
            };
            let seq = state.next_seq;
            state.next_seq = state.next_seq.saturating_add(1);
            state.latest_seq.insert(project_id.to_owned(), seq);
            SessionRecord {
                project_id: project_id.to_owned(),
                project_name: session.project_name.clone(),
                note: key.note,
                updated_at_ms: session.updated_at_ms,
                seq,
            }
            .into_action(pending)
        };
        match action {
            SessionAction::Immediate(record) => self.store.persist_record(record),
            SessionAction::Pending(record) => {
                let project_id = project_id.to_owned();
                self.worker
                    .update(move |pending| {
                        let records = pending.get_or_insert_with(HashMap::new);
                        let replace = records
                            .get(&project_id)
                            .is_none_or(|existing| existing.seq < record.seq);
                        if replace {
                            records.insert(project_id.clone(), record);
                        }
                    })
                    .map_err(|error| error.to_string())
            }
        }
    }
}

enum SessionAction {
    Immediate(SessionRecord),
    Pending(SessionRecord),
}

impl SessionRecord {
    fn into_action(self, pending: bool) -> SessionAction {
        if pending {
            SessionAction::Pending(self)
        } else {
            SessionAction::Immediate(self)
        }
    }
}

impl SessionStore {
    fn persist_record(&self, record: SessionRecord) -> Result<(), String> {
        let _gate = self
            .write_gate
            .lock()
            .map_err(|_| "Library session write lock was poisoned".to_owned())?;
        {
            let state = self
                .state
                .lock()
                .map_err(|_| "Library session index lock was poisoned".to_owned())?;
            if state
                .latest_seq
                .get(&record.project_id)
                .is_some_and(|latest| *latest > record.seq)
            {
                return Ok(());
            }
        }
        let connection = self
            .connection
            .lock()
            .map_err(|_| "Library database lock was poisoned".to_owned())?;
        crate::library::write_project_entry(
            &connection,
            &self.data_root,
            &record.project_id,
            record.project_name.as_deref(),
            record.note.as_deref(),
            record.updated_at_ms,
        )?;
        drop(connection);
        let mut state = self
            .state
            .lock()
            .map_err(|_| "Library session index lock was poisoned".to_owned())?;
        let replace = state
            .synced
            .get(&record.project_id)
            .is_none_or(|synced| synced.seq < record.seq);
        if replace {
            state.synced.insert(
                record.project_id.clone(),
                SyncedSession {
                    key: SessionKey {
                        project_name: record.project_name,
                        note: record.note,
                    },
                    updated_at_ms: record.updated_at_ms,
                    seq: record.seq,
                },
            );
        }
        Ok(())
    }

    fn write_pending(&self, records: HashMap<String, SessionRecord>) {
        for (project_id, record) in records {
            if let Err(error) = self.persist_record(record) {
                tracing::warn!(%error, project_id = %project_id, "library session index could not be updated");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;
    use std::time::Instant;

    const PROJECT_ID: &str = "01900000-0000-7000-8000-000000000001";

    fn root(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "riffra-library-db-{name}-{}",
            riffra_core::new_instance_id()
        ))
    }

    fn project_row(db: &LibraryDb) -> (String, Option<String>, u64) {
        let connection = db.lock().unwrap();
        connection
            .query_row(
                "SELECT name, note, updated_at_ms FROM library_entries WHERE id = ?1",
                params![format!("project:{PROJECT_ID}")],
                |row| Ok((row.get(0)?, row.get(1)?, row.get::<_, i64>(2)? as u64)),
            )
            .unwrap()
    }

    #[test]
    fn open_initializes_pragmas_and_schema() {
        // Arrange
        let root = root("open");

        // Act
        let db = LibraryDb::open(&root).unwrap();
        let journal: String = db
            .lock()
            .unwrap()
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        let synchronous: i64 = db
            .lock()
            .unwrap()
            .query_row("PRAGMA synchronous", [], |row| row.get(0))
            .unwrap();
        let busy_timeout: i64 = db
            .lock()
            .unwrap()
            .query_row("PRAGMA busy_timeout", [], |row| row.get(0))
            .unwrap();

        // Assert
        assert_eq!(journal.to_ascii_lowercase(), "wal");
        assert_eq!(synchronous, 1);
        assert_eq!(busy_timeout, 5_000);
        for table in [
            "library_entries",
            "assets",
            "asset_relations",
            "instrument_preferences",
            "instrument_user_tags",
            "instrument_collections",
            "instrument_collection_items",
        ] {
            let count: i64 = db
                .lock()
                .unwrap()
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    params![table],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(count, 1, "{table}");
        }
        drop(db);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn session_sync_updates_named_changes_immediately_and_debounces_timestamps() {
        // Arrange
        let root = root("session-sync");
        let db = LibraryDb::open(&root).unwrap();
        let mut session = CreativeSession::new(1_000);
        let mut work = WorkState::for_song(&session);
        db.sync_session(PROJECT_ID, &session, &work).unwrap();
        assert_eq!(project_row(&db), ("Untitled Project".into(), None, 1_000));

        // Act: only the timestamp changes first.
        session.updated_at_ms = 2_000;
        db.sync_session(PROJECT_ID, &session, &work).unwrap();

        // Assert: the timestamp-only update waits for the debounce worker.
        assert_eq!(project_row(&db).2, 1_000);
        let deadline = Instant::now() + Duration::from_secs(3);
        while project_row(&db).2 != 2_000 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(project_row(&db).2, 2_000);

        // Act / Assert: name and note changes write immediately and supersede pending work.
        session.project_name = Some("Renamed".into());
        session.updated_at_ms = 3_000;
        db.sync_session(PROJECT_ID, &session, &work).unwrap();
        assert_eq!(project_row(&db), ("Renamed".into(), None, 3_000));

        work.note = "authoring note".into();
        session.updated_at_ms = 3_500;
        db.sync_session(PROJECT_ID, &session, &work).unwrap();
        assert_eq!(
            project_row(&db),
            ("Renamed".into(), Some("authoring note".into()), 3_500)
        );

        session.updated_at_ms = 4_000;
        db.sync_session(PROJECT_ID, &session, &work).unwrap();
        db.shutdown().unwrap();
        assert_eq!(project_row(&db).2, 4_000);
        let checkpoint = db.checkpoint_truncate();
        assert!(checkpoint.is_ok(), "{checkpoint:?}");
        drop(db);
        let _ = fs::remove_dir_all(root);
    }
}
