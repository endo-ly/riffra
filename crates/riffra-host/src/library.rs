use crate::asset;
use crate::recording::RecordingAsset;
use riffra_core::{AssetId, CreativeSession, WorkState};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};
use ts_rs::TS;

const SEARCH_LIMIT: i64 = 200;

fn database_path(data_root: &Path) -> PathBuf {
    data_root.join("library").join("riffra.db")
}

fn open(data_root: &Path) -> Result<Connection, String> {
    let directory = data_root.join("library");
    fs::create_dir_all(&directory)
        .map_err(|error| format!("Library directory could not be created: {error}"))?;
    let connection = Connection::open(database_path(data_root))
        .map_err(|error| format!("Library database could not be opened: {error}"))?;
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
    if crate::library_schema_is_current(connection)? {
        return Ok(());
    }
    connection
        .execute_batch("PRAGMA journal_mode = WAL;")
        .map_err(|error| format!("Library schema could not be prepared: {error}"))?;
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
    crate::mark_library_schema_current(connection)
}

#[derive(Clone, Copy)]
enum MetadataUpdate {
    Replace,
    PreserveExisting,
}

const UPSERT_ENTRY_SQL: &str = "INSERT INTO library_entries
        (id, name, kind, path, tag, note, created_at_ms, updated_at_ms, stability)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
     ON CONFLICT(id) DO UPDATE SET
        name = excluded.name,
        kind = excluded.kind,
        path = excluded.path,
        tag = CASE WHEN ?10 THEN COALESCE(library_entries.tag, excluded.tag) ELSE excluded.tag END,
        note = CASE WHEN ?10 THEN COALESCE(library_entries.note, excluded.note) ELSE excluded.note END,
        updated_at_ms = excluded.updated_at_ms,
        stability = excluded.stability";

fn upsert_library_entry(
    statement: &mut rusqlite::Statement<'_>,
    asset: &LibraryAsset,
    metadata_update: MetadataUpdate,
) -> Result<(), String> {
    statement
        .execute(params![
            asset.id,
            asset.name,
            asset.kind,
            asset.path,
            asset.tag,
            asset.note,
            asset.created_at_ms.map(|value| value as i64),
            asset.updated_at_ms.map(|value| value as i64),
            asset.stability,
            matches!(metadata_update, MetadataUpdate::PreserveExisting),
        ])
        .map_err(|error| format!("Library entry could not be indexed: {error}"))?;
    Ok(())
}

fn upsert_entry(
    connection: &Connection,
    asset: &LibraryAsset,
    metadata_update: MetadataUpdate,
) -> Result<(), String> {
    let mut statement = connection
        .prepare(UPSERT_ENTRY_SQL)
        .map_err(|error| format!("Library entry could not be prepared: {error}"))?;
    upsert_library_entry(&mut statement, asset, metadata_update)
}

pub fn sync_session(
    data_root: &Path,
    project_id: &str,
    session: &CreativeSession,
    work: &WorkState,
) -> Result<(), String> {
    let connection = open(data_root)?;
    let library_project_id = format!("project:{project_id}");
    let project = LibraryAsset {
        id: library_project_id,
        name: session
            .project_name
            .clone()
            .unwrap_or_else(|| "Untitled Project".into()),
        kind: "project".into(),
        path: Some(
            data_root
                .join("projects")
                .join(project_id)
                .to_string_lossy()
                .into_owned(),
        ),
        tag: None,
        note: (!work.note.is_empty()).then(|| work.note.clone()),
        created_at_ms: Some(session.updated_at_ms),
        updated_at_ms: Some(session.updated_at_ms),
        stability: "saved".into(),
    };
    upsert_entry(&connection, &project, MetadataUpdate::Replace)
}

fn with_upsert_transaction(
    data_root: &Path,
    write: impl FnOnce(&mut rusqlite::Statement<'_>) -> Result<(), String>,
) -> Result<(), String> {
    let mut connection = open(data_root)?;
    let transaction = connection
        .transaction()
        .map_err(|error| format!("Library index transaction could not start: {error}"))?;
    {
        let mut statement = transaction
            .prepare(UPSERT_ENTRY_SQL)
            .map_err(|error| format!("Library entry could not be prepared: {error}"))?;
        write(&mut statement)?;
    }
    transaction
        .commit()
        .map_err(|error| format!("Library index could not be committed: {error}"))
}

/// One plugin row to index, projected from a catalog entry by the caller.
#[derive(Clone, Debug)]
pub struct PluginRecord {
    pub id: String,
    pub name: String,
    pub path: String,
    pub vendor: Option<String>,
    pub version: Option<String>,
    pub modified_at_ms: Option<u64>,
    pub stability: String,
}

/// Indexes plugins by their catalog entries.
pub fn index_plugins(data_root: &Path, plugins: &[PluginRecord]) -> Result<(), String> {
    with_upsert_transaction(data_root, |statement| {
        for plugin in plugins {
            upsert_library_entry(
                statement,
                &LibraryAsset {
                    id: format!("plugin:{}", plugin.id),
                    name: plugin.name.clone(),
                    kind: "plugin".into(),
                    path: Some(plugin.path.clone()),
                    tag: plugin.vendor.clone(),
                    note: plugin.version.clone(),
                    created_at_ms: plugin.modified_at_ms,
                    updated_at_ms: plugin.modified_at_ms,
                    stability: plugin.stability.clone(),
                },
                MetadataUpdate::Replace,
            )?;
        }
        Ok(())
    })
}

pub fn sync_recordings(data_root: &Path, recordings: &[RecordingAsset]) -> Result<(), String> {
    let indexed_at = riffra_core::now_ms();
    with_upsert_transaction(data_root, |statement| {
        for recording in recordings {
            // RecordingCapture is a Capture Domain State, not a Canonical Asset.
            // Its Library row is a Read Model pointing at the capture; the
            // canonical Raw/Processed/MIDI outputs are tracked separately as
            // Canonical Assets of kind Audio/Midi.
            let recording_id = recording_asset_id(&recording.id);
            upsert_library_entry(
                statement,
                &LibraryAsset {
                    id: recording_id.clone(),
                    name: recording.name.clone(),
                    kind: "recording".into(),
                    path: recording
                        .processed_path
                        .clone()
                        .or_else(|| recording.raw_path.clone()),
                    tag: None,
                    note: recording
                        .capture
                        .as_ref()
                        .and_then(|value| value.source.clone()),
                    created_at_ms: recording.capture.as_ref().map(|value| value.started_at_ms),
                    updated_at_ms: Some(indexed_at),
                    stability: recording.state.clone(),
                },
                MetadataUpdate::PreserveExisting,
            )?;
        }
        Ok(())
    })
}

pub fn search(data_root: &Path, query: &str) -> Result<Vec<LibraryAsset>, String> {
    let connection = open(data_root)?;
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let pattern = format!("%{}%", query.replace('%', "\\%").replace('_', "\\_"));
    // Search across both stores: Canonical Assets (`assets`) and non-canonical
    // Library Read Model entries (`library_entries`). Tag/note/name are not
    // duplicated between them, so the UNION does not produce stale copies.
    let mut statement = connection
        .prepare(
            "SELECT id, name, kind, path, tag, note, created_at_ms, updated_at_ms, stability FROM (
                SELECT id, name, kind AS kind, content_location AS path, tag, note,
                       created_at_ms, updated_at_ms,
                       CASE WHEN favorite = 0 THEN 'saved' ELSE 'favorite' END AS stability
                FROM assets
                UNION ALL
                SELECT id, name, kind, path, tag, note, created_at_ms, updated_at_ms, stability
                FROM library_entries
             )
             WHERE name LIKE ?1 ESCAPE '\\'
                OR kind LIKE ?1 ESCAPE '\\'
                OR path LIKE ?1 ESCAPE '\\'
                OR tag LIKE ?1 ESCAPE '\\'
                OR note LIKE ?1 ESCAPE '\\'
             ORDER BY COALESCE(updated_at_ms, 0) DESC
             LIMIT ?2",
        )
        .map_err(|error| format!("Library search could not be prepared: {error}"))?;
    let rows = statement
        .query_map(params![pattern, SEARCH_LIMIT], row_to_asset)
        .map_err(|error| format!("Library search failed: {error}"))?;
    rows.map(|row| row.map_err(|error| format!("Library result could not be read: {error}")))
        .collect()
}

pub fn update_metadata(
    data_root: &Path,
    id: &str,
    tag: Option<String>,
    note: Option<String>,
) -> Result<LibraryAsset, String> {
    if id.trim().is_empty() || id.len() > 512 {
        return Err("Library asset id is invalid.".into());
    }
    let tag = tag
        .map(|value| value.trim().chars().take(128).collect::<String>())
        .filter(|value| !value.is_empty());
    let note = note
        .map(|value| value.trim().chars().take(16_384).collect::<String>())
        .filter(|value| !value.is_empty());
    // Dispatch on whether `id` refers to a Canonical Asset or to a Library
    // Read Model entry. The metadata is written to whichever store owns the
    // row; nothing is mirrored across the two.
    if let Ok(asset_id) = AssetId::from_normalized(id)
        && asset::load(data_root, &asset_id)?.is_some()
    {
        asset::update_metadata(data_root, &asset_id, tag.clone(), note.clone())?;
        let connection = open(data_root)?;
        return connection
            .query_row(
                "SELECT id, name, kind, content_location AS path, tag, note,
                        created_at_ms, updated_at_ms,
                        CASE WHEN favorite = 0 THEN 'saved' ELSE 'favorite' END AS stability
                 FROM assets WHERE id = ?1",
                params![id],
                row_to_asset,
            )
            .map_err(|error| format!("Library asset could not be read after update: {error}"));
    }
    let connection = open(data_root)?;
    let changed = connection
        .execute(
            "UPDATE library_entries SET tag = ?1, note = ?2, updated_at_ms = ?3 WHERE id = ?4",
            params![tag, note, riffra_core::now_ms() as i64, id],
        )
        .map_err(|error| format!("Library metadata could not be updated: {error}"))?;
    if changed == 0 {
        return Err("Library asset was not found.".into());
    }
    let mut statement = connection
        .prepare(
            "SELECT id, name, kind, path, tag, note, created_at_ms, updated_at_ms, stability
             FROM library_entries WHERE id = ?1",
        )
        .map_err(|error| format!("Library asset lookup could not be prepared: {error}"))?;
    statement
        .query_row(params![id], row_to_asset)
        .map_err(|error| format!("Library asset could not be read after update: {error}"))
}

pub fn recording_asset_id(id: &str) -> String {
    if id.starts_with("recording:") {
        id.to_owned()
    } else {
        format!("recording:{id}")
    }
}

fn recording_key(id: &str) -> &str {
    id.strip_prefix("recording:").unwrap_or(id)
}

pub fn remove_recording_assets(data_root: &Path, id: &str) -> Result<(), String> {
    let key = recording_key(id);
    let connection = open(data_root)?;
    let transaction = connection
        .unchecked_transaction()
        .map_err(|error| format!("Library cleanup transaction could not start: {error}"))?;
    for asset_id in [format!("recording:{key}"), format!("midi:{key}")] {
        transaction
            .execute(
                "DELETE FROM library_entries WHERE id = ?1",
                params![asset_id],
            )
            .map_err(|error| format!("Library entry could not be removed: {error}"))?;
    }
    transaction
        .commit()
        .map_err(|error| format!("Library cleanup could not be committed: {error}"))
}

pub fn relocate_recording(
    data_root: &Path,
    old_id: &str,
    new_id: &str,
    audio_path: Option<&str>,
) -> Result<(), String> {
    let old_key = recording_key(old_id);
    let new_key = recording_key(new_id);
    if old_key == new_key {
        return Ok(());
    }
    let old_recording_id = format!("recording:{old_key}");
    let new_recording_id = format!("recording:{new_key}");
    let new_name = Path::new(new_key)
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "Recording name could not be derived during relocation.".to_string())?;
    let mut connection = open(data_root)?;
    let transaction = connection
        .transaction()
        .map_err(|error| format!("Library relocation transaction could not start: {error}"))?;
    let changed = transaction
        .execute(
            "UPDATE library_entries SET id = ?1, name = ?2, path = ?3 WHERE id = ?4",
            params![new_recording_id, new_name, audio_path, old_recording_id],
        )
        .map_err(|error| format!("Recording Library entry could not be relocated: {error}"))?;
    if changed == 0 {
        return Err("Recording Library entry was not found.".into());
    }
    transaction
        .commit()
        .map_err(|error| format!("Library relocation could not be committed: {error}"))
}

pub fn related(data_root: &Path, id: &str) -> Result<Vec<LibraryAsset>, String> {
    let connection = open(data_root)?;
    // Related entries are resolved through Canonical Asset Provenance.
    let mut statement = connection
        .prepare(
            "SELECT a.id, a.name, a.kind, a.content_location AS path, a.tag, a.note,
                    a.created_at_ms, a.updated_at_ms,
                    CASE WHEN a.favorite = 0 THEN 'saved' ELSE 'favorite' END AS stability
             FROM assets a
             JOIN asset_relations r
               ON (r.asset_id = a.id AND r.related_asset_id = ?1)
               OR (r.related_asset_id = a.id AND r.asset_id = ?1)
             WHERE a.id != ?1
             ORDER BY COALESCE(updated_at_ms, 0) DESC
             LIMIT ?2",
        )
        .map_err(|error| format!("Related asset query could not be prepared: {error}"))?;
    let rows = statement
        .query_map(params![id, SEARCH_LIMIT], row_to_asset)
        .map_err(|error| format!("Related asset query failed: {error}"))?;
    rows.map(|row| row.map_err(|error| format!("Related asset could not be read: {error}")))
        .collect()
}

fn row_to_asset(row: &Row<'_>) -> rusqlite::Result<LibraryAsset> {
    Ok(LibraryAsset {
        id: row.get(0)?,
        name: row.get(1)?,
        kind: row.get(2)?,
        path: row.get(3)?,
        tag: row.get(4)?,
        note: row.get(5)?,
        created_at_ms: row
            .get::<_, Option<i64>>(6)?
            .and_then(|value| u64::try_from(value).ok()),
        updated_at_ms: row
            .get::<_, Option<i64>>(7)?
            .and_then(|value| u64::try_from(value).ok()),
        stability: row.get(8)?,
    })
}

/// One searchable library row.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, TS)]
#[serde(rename_all = "camelCase")]
pub struct LibraryAsset {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub path: Option<String>,
    pub tag: Option<String>,
    pub note: Option<String>,
    pub created_at_ms: Option<u64>,
    pub updated_at_ms: Option<u64>,
    pub stability: String,
}

/// A named user collection of instruments.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct InstrumentCollection {
    pub id: i64,
    pub name: String,
}

/// Refreshes the derived Library read model after a canonical commit.
pub fn refresh(data_root: &Path, project_id: &str, session: &CreativeSession, work: &WorkState) {
    if let Err(error) = sync_session(data_root, project_id, session, work) {
        tracing::warn!(error = %error, "library read model refresh failed");
    }
}

/// Opens the shared library database, creating its schema when needed.
pub fn open_library(data_root: &Path) -> Result<Connection, String> {
    open(data_root)
}

/// Persisted library preferences and memberships of one instrument.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InstrumentPreferences {
    /// Whether the instrument is marked as a favorite.
    pub favorite: bool,
    pub category_override: Option<String>,
    pub user_tags: Vec<String>,
    pub collection_ids: Vec<i64>,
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

fn read_preferences(
    connection: &Connection,
    instrument_id: &str,
) -> Result<(bool, Option<String>), String> {
    let preferences = connection
        .query_row(
            "SELECT favorite, category_override
             FROM instrument_preferences WHERE instrument_id = ?1",
            params![instrument_id],
            |row| {
                let favorite: i64 = row.get(0)?;
                Ok((favorite != 0, row.get::<_, Option<String>>(1)?))
            },
        )
        .optional()
        .map_err(|error| format!("instrument preferences could not be read: {error}"))?;
    Ok(preferences.unwrap_or((false, None)))
}

fn read_user_tags(connection: &Connection, instrument_id: &str) -> Result<Vec<String>, String> {
    let mut statement = connection
        .prepare(
            "SELECT tag FROM instrument_user_tags
             WHERE instrument_id = ?1 ORDER BY tag COLLATE NOCASE",
        )
        .map_err(|error| format!("instrument tags query could not be prepared: {error}"))?;
    let rows = statement
        .query_map(params![instrument_id], |row| row.get(0))
        .map_err(|error| format!("instrument tags query failed: {error}"))?;
    rows.map(|row| row.map_err(|error| format!("instrument tag could not be read: {error}")))
        .collect()
}

fn read_collection_ids(connection: &Connection, instrument_id: &str) -> Result<Vec<i64>, String> {
    let mut statement = connection
        .prepare(
            "SELECT collection_id FROM instrument_collection_items
             WHERE instrument_id = ?1 ORDER BY collection_id",
        )
        .map_err(|error| format!("instrument collection query could not be prepared: {error}"))?;
    let rows = statement
        .query_map(params![instrument_id], |row| row.get(0))
        .map_err(|error| format!("instrument collection query failed: {error}"))?;
    rows.map(|row| {
        row.map_err(|error| format!("instrument collection membership could not be read: {error}"))
    })
    .collect()
}

fn preferences_for(
    connection: &Connection,
    instrument_id: &str,
) -> Result<InstrumentPreferences, String> {
    let (favorite, category_override) = read_preferences(connection, instrument_id)?;
    Ok(InstrumentPreferences {
        favorite,
        category_override,
        user_tags: read_user_tags(connection, instrument_id)?,
        collection_ids: read_collection_ids(connection, instrument_id)?,
    })
}

/// Reads one instrument's persisted preferences and memberships.
pub fn instrument_preferences_for(
    data_root: &Path,
    instrument_id: &str,
) -> Result<InstrumentPreferences, String> {
    let connection = open(data_root)?;
    preferences_for(&connection, instrument_id)
}

/// Reads every instrument's persisted preferences and memberships by instrument ID.
pub fn all_instrument_preferences(
    data_root: &Path,
) -> Result<std::collections::HashMap<String, InstrumentPreferences>, String> {
    let connection = open(data_root)?;
    let mut statement = connection
        .prepare("SELECT instrument_id FROM instrument_preferences")
        .map_err(|error| format!("instrument preferences query could not be prepared: {error}"))?;
    let ids = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|error| format!("instrument preferences query failed: {error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("instrument preference could not be read: {error}"))?;
    drop(statement);
    let mut out = std::collections::HashMap::new();
    for id in ids {
        out.insert(id.clone(), preferences_for(&connection, &id)?);
    }
    // Instruments can have tags or memberships without a preferences row.
    let mut statement = connection
        .prepare(
            "SELECT instrument_id FROM instrument_user_tags
             UNION SELECT instrument_id FROM instrument_collection_items",
        )
        .map_err(|error| format!("instrument preferences query could not be prepared: {error}"))?;
    let extra = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|error| format!("instrument preferences query failed: {error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("instrument preference could not be read: {error}"))?;
    drop(statement);
    for id in extra {
        if !out.contains_key(&id) {
            out.insert(id.clone(), preferences_for(&connection, &id)?);
        }
    }
    Ok(out)
}

/// Sets the favorite flag for an instrument.
pub fn set_instrument_favorite(
    data_root: &Path,
    instrument_id: &str,
    favorite: bool,
) -> Result<(), String> {
    let connection = open(data_root)?;
    connection
        .execute(
            "INSERT INTO instrument_preferences (instrument_id, favorite, updated_at_ms)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(instrument_id) DO UPDATE SET
                 favorite = excluded.favorite,
                 updated_at_ms = excluded.updated_at_ms",
            params![
                instrument_id,
                i64::from(favorite),
                riffra_core::now_ms() as i64
            ],
        )
        .map_err(|error| format!("instrument favorite could not be saved: {error}"))?;
    Ok(())
}

/// Sets or clears the category override for an instrument.
pub fn set_instrument_category_override(
    data_root: &Path,
    instrument_id: &str,
    category: Option<String>,
) -> Result<(), String> {
    let connection = open(data_root)?;
    connection
        .execute(
            "INSERT INTO instrument_preferences (instrument_id, category_override, updated_at_ms)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(instrument_id) DO UPDATE SET
                 category_override = excluded.category_override,
                 updated_at_ms = excluded.updated_at_ms",
            params![instrument_id, category, riffra_core::now_ms() as i64],
        )
        .map_err(|error| format!("instrument category could not be saved: {error}"))?;
    Ok(())
}

/// Replaces the user tags of an instrument.
pub fn set_instrument_user_tags(
    data_root: &Path,
    instrument_id: &str,
    tags: &[String],
) -> Result<(), String> {
    let mut connection = open(data_root)?;
    let transaction = connection
        .transaction()
        .map_err(|error| format!("instrument tags transaction could not start: {error}"))?;
    transaction
        .execute(
            "DELETE FROM instrument_user_tags WHERE instrument_id = ?1",
            params![instrument_id],
        )
        .map_err(|error| format!("instrument tags could not be replaced: {error}"))?;
    for tag in tags {
        transaction
            .execute(
                "INSERT INTO instrument_user_tags (instrument_id, tag) VALUES (?1, ?2)",
                params![instrument_id, tag],
            )
            .map_err(|error| format!("instrument tag could not be saved: {error}"))?;
    }
    transaction
        .commit()
        .map_err(|error| format!("instrument tags could not be committed: {error}"))
}

fn map_collection_write_error(operation: &str, error: rusqlite::Error) -> String {
    if error.to_string().to_lowercase().contains("unique") {
        return "instrument collection name is already in use".into();
    }
    format!("instrument collection could not {operation}: {error}")
}

/// Lists collections in stable case-insensitive name order.
pub fn list_instrument_collections(data_root: &Path) -> Result<Vec<InstrumentCollection>, String> {
    let connection = open(data_root)?;
    let mut statement = connection
        .prepare(
            "SELECT id, name
             FROM instrument_collections
             ORDER BY name COLLATE NOCASE, id",
        )
        .map_err(|error| format!("instrument collections query could not be prepared: {error}"))?;
    let rows = statement
        .query_map([], |row| {
            Ok(InstrumentCollection {
                id: row.get(0)?,
                name: row.get(1)?,
            })
        })
        .map_err(|error| format!("instrument collections query failed: {error}"))?;
    rows.map(|row| row.map_err(|error| format!("instrument collection could not be read: {error}")))
        .collect()
}

/// Creates a collection and returns its persisted identity.
pub fn create_instrument_collection(
    data_root: &Path,
    name: String,
) -> Result<InstrumentCollection, String> {
    let name = crate::library::normalize_collection_name(name)?;
    let connection = open(data_root)?;
    let timestamp = riffra_core::now_ms() as i64;
    connection
        .execute(
            "INSERT INTO instrument_collections (name, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?2)",
            params![name, timestamp],
        )
        .map_err(|error| map_collection_write_error("create", error))?;
    let id = connection.last_insert_rowid();
    Ok(InstrumentCollection { id, name })
}

/// Renames an existing collection.
pub fn rename_instrument_collection(
    data_root: &Path,
    id: i64,
    name: String,
) -> Result<InstrumentCollection, String> {
    let name = crate::library::normalize_collection_name(name)?;
    let connection = open(data_root)?;
    let changed = connection
        .execute(
            "UPDATE instrument_collections SET name = ?1, updated_at_ms = ?2 WHERE id = ?3",
            params![name, riffra_core::now_ms() as i64, id],
        )
        .map_err(|error| map_collection_write_error("rename", error))?;
    if changed == 0 {
        return Err("instrument collection was not found".into());
    }
    Ok(InstrumentCollection { id, name })
}

/// Deletes a collection and its membership rows atomically.
pub fn delete_instrument_collection(data_root: &Path, id: i64) -> Result<(), String> {
    let mut connection = open(data_root)?;
    let transaction = connection.transaction().map_err(|error| {
        format!("instrument collection delete transaction could not start: {error}")
    })?;
    transaction
        .execute(
            "DELETE FROM instrument_collection_items WHERE collection_id = ?1",
            params![id],
        )
        .map_err(|error| {
            format!("instrument collection memberships could not be deleted: {error}")
        })?;
    let changed = transaction
        .execute(
            "DELETE FROM instrument_collections WHERE id = ?1",
            params![id],
        )
        .map_err(|error| format!("instrument collection could not be deleted: {error}"))?;
    if changed == 0 {
        return Err("instrument collection was not found".into());
    }
    transaction
        .commit()
        .map_err(|error| format!("instrument collection delete could not be committed: {error}"))
}

/// Adds or removes an instrument from a collection.
pub fn set_instrument_collection_membership(
    data_root: &Path,
    collection_id: i64,
    instrument_id: &str,
    included: bool,
) -> Result<(), String> {
    let connection = open(data_root)?;
    let exists: Option<i64> = connection
        .query_row(
            "SELECT id FROM instrument_collections WHERE id = ?1",
            params![collection_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| format!("instrument collection could not be checked: {error}"))?;
    if exists.is_none() {
        return Err("instrument collection was not found".into());
    }
    if included {
        connection
            .execute(
                "INSERT INTO instrument_collection_items (collection_id, instrument_id)
                 VALUES (?1, ?2) ON CONFLICT DO NOTHING",
                params![collection_id, instrument_id],
            )
            .map_err(|error| {
                format!("instrument collection membership could not be saved: {error}")
            })?;
    } else {
        connection
            .execute(
                "DELETE FROM instrument_collection_items
                 WHERE collection_id = ?1 AND instrument_id = ?2",
                params![collection_id, instrument_id],
            )
            .map_err(|error| {
                format!("instrument collection membership could not be removed: {error}")
            })?;
    }
    Ok(())
}

/// Validates and trims a collection name.
pub fn normalize_collection_name(name: String) -> Result<String, String> {
    let name = name.trim().to_owned();
    validate_instrument_text(&name, 96, "instrument collection name")?;
    Ok(name)
}

fn validate_instrument_text(value: &str, max_chars: usize, label: &str) -> Result<(), String> {
    if value.is_empty() || value.chars().count() > max_chars {
        return Err(format!("{label} must contain 1 to {max_chars} characters"));
    }
    if value.chars().any(char::is_control) {
        return Err(format!("{label} cannot contain control characters"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_core::{AssetKind, Provenance};

    use riffra_core::CreativeSession;

    const TEST_PROJECT_ID: &str = "01900000-0000-7000-8000-000000000001";

    fn root(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("riffra-library-{name}-{}", riffra_core::now_ms()))
    }

    #[test]
    fn indexes_session_and_finds_assets_across_kinds() {
        // Arrange
        let directory = root("search");
        let mut session = CreativeSession::new(riffra_core::now_ms());
        sync_session(
            &directory,
            TEST_PROJECT_ID,
            &session,
            &WorkState::for_song(&session),
        )
        .unwrap();

        // Act
        let results = search(&directory, "project").unwrap();

        // Assert
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].kind, "project");

        // A renamed Project is re-indexed even though the row already exists.
        session.project_name = Some("Renamed Song".into());
        sync_session(
            &directory,
            TEST_PROJECT_ID,
            &session,
            &WorkState::for_song(&session),
        )
        .unwrap();
        let renamed = search(&directory, "Renamed").unwrap();
        assert_eq!(renamed.len(), 1);
        assert_eq!(renamed[0].name, "Renamed Song");
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn updates_metadata_and_traverses_related_assets() {
        let directory = root("metadata");
        fs::create_dir_all(&directory).unwrap();
        let wav = directory.join("source.wav");
        fs::write(&wav, b"RIFF\0\0\0\0WAVE").unwrap();
        let source_id = crate::asset::register(
            &directory,
            AssetKind::Audio,
            "Source Take",
            &wav.to_string_lossy(),
            None,
        )
        .unwrap();
        let derived_wav = directory.join("derived.wav");
        fs::write(&derived_wav, b"RIFF\0\0\0\0WAVE").unwrap();
        let _derived_id = crate::asset::register(
            &directory,
            AssetKind::Audio,
            "Derived Take",
            &derived_wav.to_string_lossy(),
            Some(riffra_core::Provenance {
                source_asset_ids: vec![source_id.clone()],
                operation: riffra_core::ProvenanceOperation::Processed,
                parameters: serde_json::Map::new(),
            }),
        )
        .unwrap();
        let updated = update_metadata(
            &directory,
            source_id.as_str(),
            Some("idea, guitar".into()),
            Some("keep this take".into()),
        )
        .unwrap();
        assert_eq!(updated.tag.as_deref(), Some("idea, guitar"));
        let related_assets = related(&directory, source_id.as_str()).unwrap();
        assert_eq!(related_assets.len(), 1);
        assert_eq!(related_assets[0].kind, "audio");
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn fresh_environment_creates_empty_library_entries_table() {
        let directory = root("fresh");
        let connection = open(&directory).unwrap();
        let entry_count: i64 = connection
            .query_row("SELECT COUNT(*) FROM library_entries", [], |row| row.get(0))
            .unwrap();
        assert_eq!(entry_count, 0);
        let asset_count: i64 = connection
            .query_row("SELECT COUNT(*) FROM assets", [], |row| row.get(0))
            .unwrap();
        assert_eq!(asset_count, 0);
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn search_returns_canonical_assets_and_library_entries_without_duplication() {
        let directory = root("union-search");
        fs::create_dir_all(&directory).unwrap();
        let wav = directory.join("take.wav");
        fs::write(&wav, b"RIFF\0\0\0\0WAVE").unwrap();
        let canonical_id = crate::asset::register(
            &directory,
            AssetKind::Audio,
            "Important take",
            &wav.to_string_lossy(),
            Some(Provenance::recorded_root()),
        )
        .unwrap();
        // Library Read Model entry that happens to share a search token.
        let session = CreativeSession::new(riffra_core::now_ms());
        sync_session(
            &directory,
            TEST_PROJECT_ID,
            &session,
            &WorkState::for_song(&session),
        )
        .unwrap();

        let results = search(&directory, "important").unwrap();
        let canonical_match = results
            .iter()
            .find(|asset| asset.id == canonical_id.as_str());
        assert!(
            canonical_match.is_some(),
            "canonical Asset must be reachable through search without a mirrored library row"
        );
        // No library_entries row should masquerade as the canonical Asset.
        let duplicates = results
            .iter()
            .filter(|asset| asset.id == canonical_id.as_str())
            .count();
        assert_eq!(duplicates, 1);
        let _ = fs::remove_dir_all(directory);
    }
}
