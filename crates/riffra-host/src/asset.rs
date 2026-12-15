//! Persistence for the canonical `Asset` domain model.
//!
//! The authoritative Asset metadata lives in the same SQLite database the
//! Library reads from. This module owns the canonical columns and the
//! registration/load path; the Desktop library module remains the search/read
//! API over the same data.
//!
//! Registration order (per design):
//! 1. confirm the content file exists on disk;
//! 2. upsert the canonical Asset metadata;
//! 3. record provenance source relations in `asset_relations`.
//!
//! A missing canonical record is never synthesised from a lone file: bringing a
//! file into Riffra always goes through [`register`], which mints a new
//! [`AssetId`]. A failure at any step leaves already-written metadata and files
//! intact.

use crate::now_ms;
use riffra_core::CreativeSession;
use riffra_core::{Asset, AssetId, AssetKind, Provenance, ProvenanceOperation};
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use std::collections::HashMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

const DERIVED_FROM: &str = "derived-from";

/// Bytes read from each file per step of a content comparison.
const CONTENT_COMPARE_CHUNK: usize = 64 * 1024;

/// Most Asset ids one content-location query binds at a time.
const ASSET_LOOKUP_CHUNK: usize = 512;

fn database_path(data_root: &Path) -> PathBuf {
    data_root.join("library").join("riffra.db")
}

fn open(data_root: &Path) -> Result<Connection, String> {
    let directory = data_root.join("library");
    std::fs::create_dir_all(&directory)
        .map_err(|error| format!("Library directory could not be created: {error}"))?;
    let connection = Connection::open(database_path(data_root))
        .map_err(|error| format!("Library database could not be opened: {error}"))?;
    connection
        .busy_timeout(Duration::from_secs(5))
        .map_err(|error| format!("Library database busy timeout could not be set: {error}"))?;
    ensure_schema(&connection)?;
    Ok(connection)
}

/// Ensures the canonical Asset tables exist. The full column set is declared
/// up front in the single `CREATE TABLE` so no `ALTER TABLE` introspection is
/// needed at startup. The Library module owns the `library_entries` table.
/// The single canonical definition of the `assets` store, shared by the asset
/// repository and the library read model so the two never drift apart.
pub fn ensure_assets_schema(connection: &Connection) -> Result<(), String> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS assets (
                 id TEXT PRIMARY KEY,
                 name TEXT NOT NULL,
                 kind TEXT NOT NULL,
                 tag TEXT,
                 note TEXT,
                 created_at_ms INTEGER,
                 updated_at_ms INTEGER,
                 content_location TEXT,
                 provenance_operation TEXT,
                 provenance_parameters TEXT,
                 favorite INTEGER NOT NULL DEFAULT 0
             );
             CREATE INDEX IF NOT EXISTS idx_assets_updated ON assets(updated_at_ms DESC);
             CREATE INDEX IF NOT EXISTS idx_assets_kind ON assets(kind);
             CREATE INDEX IF NOT EXISTS idx_assets_content_location ON assets(content_location);",
        )
        .map_err(|error| format!("Asset schema could not be prepared: {error}"))
}

/// Version of the shared Library database schema.
///
/// The canonical Asset store and the Library read model write one database
/// file, whose version lives in the file header. Reading and writing Assets
/// works before the read model exists, so this module never marks a version:
/// only the owner of the complete schema does, through
/// [`mark_library_schema_current`].
const LIBRARY_SCHEMA_VERSION: i64 = 1;

/// Reports whether the database already holds the complete schema of this
/// build.
pub fn library_schema_is_current(connection: &Connection) -> Result<bool, String> {
    connection
        .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
        .map(|version| version == LIBRARY_SCHEMA_VERSION)
        .map_err(|error| format!("Library schema version could not be read: {error}"))
}

/// Marks the database as holding the complete schema of this build.
pub fn mark_library_schema_current(connection: &Connection) -> Result<(), String> {
    connection
        .execute_batch(&format!("PRAGMA user_version = {LIBRARY_SCHEMA_VERSION};"))
        .map_err(|error| format!("Library schema version could not be stored: {error}"))
}

fn ensure_schema(connection: &Connection) -> Result<(), String> {
    if library_schema_is_current(connection)? {
        return Ok(());
    }
    connection
        .execute_batch("PRAGMA journal_mode = WAL;")
        .map_err(|error| format!("Asset schema could not be prepared: {error}"))?;
    ensure_assets_schema(connection)?;
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS asset_relations (
                 asset_id TEXT NOT NULL,
                 related_asset_id TEXT NOT NULL,
                 relation TEXT NOT NULL,
                 PRIMARY KEY (asset_id, related_asset_id, relation)
             );",
        )
        .map_err(|error| format!("Asset schema could not be prepared: {error}"))?;
    Ok(())
}

fn kind_to_db(kind: AssetKind) -> &'static str {
    match kind {
        AssetKind::Audio => "audio",
        AssetKind::Midi => "midi",
    }
}

fn kind_from_db(value: &str) -> Option<AssetKind> {
    Some(match value {
        "audio" => AssetKind::Audio,
        "midi" => AssetKind::Midi,
        _ => return None,
    })
}

fn operation_to_db(operation: ProvenanceOperation) -> &'static str {
    match operation {
        ProvenanceOperation::Recorded => "recorded",
        ProvenanceOperation::Processed => "processed",
        ProvenanceOperation::Rendered => "rendered",
        ProvenanceOperation::Imported => "imported",
    }
}

fn operation_from_db(value: &str) -> Option<ProvenanceOperation> {
    Some(match value {
        "recorded" => ProvenanceOperation::Recorded,
        "processed" => ProvenanceOperation::Processed,
        "rendered" => ProvenanceOperation::Rendered,
        "imported" => ProvenanceOperation::Imported,
        _ => return None,
    })
}

/// Registers a content file as a brand-new canonical Asset, minting a fresh
/// [`AssetId`]. Returns the new id.
///
/// # Errors
/// Returns a string error when the content file is missing or the metadata
/// could not be persisted. Existing metadata and files are never deleted on
/// failure.
pub fn register(
    data_root: &Path,
    kind: AssetKind,
    name: &str,
    content_location: &str,
    provenance: Option<Provenance>,
) -> Result<AssetId, String> {
    let asset = Asset::register(kind, name, content_location, provenance, now_ms());
    register_with_id(
        data_root,
        &asset.id,
        asset.kind,
        &asset.name,
        &asset.content_location,
        asset.provenance.clone(),
    )?;
    Ok(asset.id)
}

/// Registers a canonical Asset under an explicit id, used by Project Import to
/// preserve asset ids across machines. Conflicts (same id, different content)
/// are rejected here before any row is changed.
///
/// # Errors
/// Returns a string error when the content file is missing or the metadata
/// could not be persisted.
pub(crate) fn register_with_id(
    data_root: &Path,
    id: &AssetId,
    kind: AssetKind,
    name: &str,
    content_location: &str,
    provenance: Option<Provenance>,
) -> Result<(), String> {
    register_with_id_impl(
        data_root,
        id,
        kind,
        name,
        content_location,
        provenance,
        true,
    )
}

/// Registers canonical metadata for an Asset whose source content is missing.
pub(crate) fn register_missing_with_id(
    data_root: &Path,
    id: &AssetId,
    kind: AssetKind,
    name: &str,
    content_location: &str,
    provenance: Option<Provenance>,
) -> Result<(), String> {
    register_with_id_impl(
        data_root,
        id,
        kind,
        name,
        content_location,
        provenance,
        false,
    )
}

fn register_with_id_impl(
    data_root: &Path,
    id: &AssetId,
    kind: AssetKind,
    name: &str,
    content_location: &str,
    provenance: Option<Provenance>,
    require_content_file: bool,
) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err("Asset name must not be empty.".into());
    }
    if content_location.trim().is_empty() {
        return Err("Asset content location must not be empty.".into());
    }
    if require_content_file && !Path::new(content_location).is_file() {
        return Err(format!(
            "Asset content file does not exist: {content_location}"
        ));
    }
    if let Some(existing) = load(data_root, id)? {
        let content_missing = !Path::new(&existing.content_location).is_file();
        if existing.kind != kind
            || (!content_missing && !same_content(&existing.content_location, content_location))
        {
            return Err(format!(
                "Asset id conflict: {} already refers to different production content.",
                id.as_str()
            ));
        }
    }
    let now = now_ms();
    let mut connection = open(data_root)?;
    let transaction = connection
        .transaction()
        .map_err(|error| format!("Asset registration transaction could not start: {error}"))?;
    upsert_asset_row(
        &transaction,
        id,
        kind,
        name,
        content_location,
        now,
        &provenance,
    )?;
    set_source_relations(&transaction, id, provenance.as_ref())?;
    transaction
        .commit()
        .map_err(|error| format!("Asset registration could not be committed: {error}"))?;
    Ok(())
}

fn same_content(existing: &str, incoming: &str) -> bool {
    if existing == incoming {
        return true;
    }
    let (Ok(existing_meta), Ok(incoming_meta)) = (fs::metadata(existing), fs::metadata(incoming))
    else {
        return false;
    };
    if existing_meta.len() != incoming_meta.len() {
        return false;
    }
    let mut remaining = existing_meta.len();
    let (Ok(existing), Ok(incoming)) = (fs::File::open(existing), fs::File::open(incoming)) else {
        return false;
    };
    let mut existing = io::BufReader::new(existing);
    let mut incoming = io::BufReader::new(incoming);
    let mut existing_chunk = [0_u8; CONTENT_COMPARE_CHUNK];
    let mut incoming_chunk = [0_u8; CONTENT_COMPARE_CHUNK];
    while remaining > 0 {
        let len = remaining.min(CONTENT_COMPARE_CHUNK as u64) as usize;
        if existing.read_exact(&mut existing_chunk[..len]).is_err()
            || incoming.read_exact(&mut incoming_chunk[..len]).is_err()
            || existing_chunk[..len] != incoming_chunk[..len]
        {
            return false;
        }
        remaining -= len as u64;
    }
    true
}

/// Registers a new production asset derived from canonical source assets.
/// Production output receives a fresh id and persisted source relations.
pub fn register_derived(
    data_root: &Path,
    source_ids: &[AssetId],
    kind: AssetKind,
    name: &str,
    content_location: &str,
    operation: ProvenanceOperation,
    parameters: serde_json::Map<String, serde_json::Value>,
) -> Result<AssetId, String> {
    let sources = source_ids
        .iter()
        .map(|id| {
            load(data_root, id)?.ok_or_else(|| format!("Source asset is not registered: {id}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let source_refs = sources.iter().collect::<Vec<_>>();
    let asset = Asset::derive(
        &source_refs,
        kind,
        name,
        content_location,
        operation,
        parameters,
        now_ms(),
    )
    .map_err(|error| error.to_string())?;
    register_with_id(
        data_root,
        &asset.id,
        asset.kind,
        &asset.name,
        &asset.content_location,
        asset.provenance.clone(),
    )?;
    Ok(asset.id)
}

/// Discards a job output registration before that output is published.
///
/// # Errors
/// Returns an error if the location changed, another Asset depends on the output,
/// or the metadata transaction fails. This operation never removes content files.
pub fn discard_output_registration(
    data_root: &Path,
    id: &AssetId,
    content_location: &str,
) -> Result<(), String> {
    let mut connection = open(data_root)?;
    let transaction = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    let removed = transaction
        .execute(
            "DELETE FROM assets WHERE id = ?1 AND content_location = ?2
         AND NOT EXISTS (SELECT 1 FROM asset_relations WHERE related_asset_id = ?1)",
            params![id.as_str(), content_location],
        )
        .map_err(|error| format!("output registration could not be discarded: {error}"))?;
    if removed != 1 {
        return Err("output registration changed or has dependent assets".into());
    }
    transaction
        .execute(
            "DELETE FROM asset_relations WHERE asset_id = ?1",
            params![id.as_str()],
        )
        .map_err(|error| format!("output relations could not be discarded: {error}"))?;
    transaction
        .commit()
        .map_err(|error| format!("output discard could not be committed: {error}"))
}

/// Removes registrations owned by one managed Render after verifying that no
/// other Asset depends on them.
///
/// # Errors
/// Returns an error when an Asset is missing, its location changed, another
/// Asset depends on it, or the deletion transaction fails.
pub fn remove_render_assets(data_root: &Path, assets: &[(AssetId, String)]) -> Result<(), String> {
    let mut seen = std::collections::HashSet::new();
    if assets.iter().any(|(id, _)| !seen.insert(id.as_str())) {
        return Err("render manifest contains a duplicate Asset ID".into());
    }
    let mut connection = open(data_root)?;
    let transaction = connection
        .transaction()
        .map_err(|error| format!("render Asset deletion transaction could not start: {error}"))?;
    for (id, expected_location) in assets {
        let location = transaction
            .query_row(
                "SELECT content_location FROM assets WHERE id = ?1",
                params![id.as_str()],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(|error| format!("render Asset {id} could not be inspected: {error}"))?
            .ok_or_else(|| format!("render Asset is not registered: {id}"))?;
        if location != *expected_location {
            return Err(format!(
                "render Asset {id} points to an unexpected file: {location}"
            ));
        }
        let other_owner = transaction
            .query_row(
                "SELECT id FROM assets WHERE content_location = ?1 AND id != ?2 LIMIT 1",
                params![expected_location, id.as_str()],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(|error| format!("render file ownership could not be inspected: {error}"))?;
        if let Some(other_owner) = other_owner {
            return Err(format!(
                "render file {} is also owned by Asset {other_owner}",
                expected_location
            ));
        }
        let dependent = transaction
            .query_row(
                "SELECT asset_id FROM asset_relations WHERE related_asset_id = ?1 LIMIT 1",
                params![id.as_str()],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(|error| format!("render Asset references could not be inspected: {error}"))?;
        if let Some(dependent) = dependent {
            return Err(format!(
                "render Asset {id} is referenced by Asset {dependent}"
            ));
        }
    }
    for (id, expected_location) in assets {
        let removed = transaction
            .execute(
                "DELETE FROM assets WHERE id = ?1 AND content_location = ?2",
                params![id.as_str(), expected_location],
            )
            .map_err(|error| format!("render Asset {id} could not be removed: {error}"))?;
        if removed != 1 {
            return Err(format!("render Asset {id} changed during deletion"));
        }
        transaction
            .execute(
                "DELETE FROM asset_relations WHERE asset_id = ?1",
                params![id.as_str()],
            )
            .map_err(|error| format!("render Asset relations could not be removed: {error}"))?;
    }
    transaction
        .commit()
        .map_err(|error| format!("render Asset deletion could not be committed: {error}"))
}

/// Returns how many Asset IDs from a Render manifest still have registrations.
///
/// # Errors
/// Returns an error when the Asset store cannot be inspected.
pub fn registered_render_asset_count(data_root: &Path, ids: &[AssetId]) -> Result<usize, String> {
    let connection = open(data_root)?;
    let mut statement = connection
        .prepare("SELECT 1 FROM assets WHERE id = ?1")
        .map_err(|error| format!("render Asset lookup could not be prepared: {error}"))?;
    let mut count = 0;
    for id in ids {
        if statement
            .exists(params![id.as_str()])
            .map_err(|error| format!("render Asset {id} could not be inspected: {error}"))?
        {
            count += 1;
        }
    }
    Ok(count)
}

/// Lists Assets that depend on any of the supplied Render Assets.
///
/// # Errors
/// Returns an error when the Asset store cannot be inspected.
pub fn render_asset_dependents(
    data_root: &Path,
    ids: &[AssetId],
) -> Result<Vec<(AssetId, AssetId)>, String> {
    let connection = open(data_root)?;
    let mut statement = connection
        .prepare("SELECT asset_id FROM asset_relations WHERE related_asset_id = ?1")
        .map_err(|error| format!("render Asset reference lookup could not be prepared: {error}"))?;
    let mut dependents = Vec::new();
    for id in ids {
        let rows = statement
            .query_map(params![id.as_str()], |row| row.get::<_, String>(0))
            .map_err(|error| {
                format!("render Asset {id} references could not be inspected: {error}")
            })?;
        for row in rows {
            let dependent = row.map_err(|error| {
                format!("render Asset {id} reference could not be read: {error}")
            })?;
            let dependent = AssetId::from_normalized(dependent).map_err(|error| {
                format!("render Asset reference contains an invalid id: {error}")
            })?;
            dependents.push((dependent, id.clone()));
        }
    }
    Ok(dependents)
}

/// Returns canonical Assets that claim any of the supplied Render file paths.
///
/// # Errors
/// Returns an error when the Asset store or one of its matching rows cannot be read.
pub fn render_asset_location_owners(
    data_root: &Path,
    locations: &[String],
) -> Result<Vec<(AssetId, String)>, String> {
    let connection = open(data_root)?;
    let mut statement = connection
        .prepare("SELECT id FROM assets WHERE content_location = ?1")
        .map_err(|error| format!("render Asset location lookup could not be prepared: {error}"))?;
    let mut owners = Vec::new();
    for location in locations {
        let rows = statement
            .query_map(params![location], |row| row.get::<_, String>(0))
            .map_err(|error| format!("render file owners could not be inspected: {error}"))?;
        for row in rows {
            let id =
                row.map_err(|error| format!("render file owner could not be read: {error}"))?;
            let id = AssetId::from_normalized(id)
                .map_err(|error| format!("render file owner has an invalid Asset ID: {error}"))?;
            owners.push((id, location.clone()));
        }
    }
    Ok(owners)
}

/// Updates management metadata without changing the production content or id.
pub fn update_metadata(
    data_root: &Path,
    id: &AssetId,
    tag: Option<String>,
    note: Option<String>,
) -> Result<(), String> {
    let asset = load(data_root, id)?.ok_or_else(|| "Asset was not found.".to_string())?;
    let updated = asset.update_metadata(None, Some(tag), Some(note), None, now_ms());
    let connection = open(data_root)?;
    connection
        .execute(
            "UPDATE assets SET name = ?1, tag = ?2, note = ?3, favorite = ?4, updated_at_ms = ?5 WHERE id = ?6",
            params![
                updated.name,
                updated.tag,
                updated.note,
                i64::from(updated.favorite),
                updated.updated_at_ms as i64,
                id.as_str(),
            ],
        )
        .map_err(|error| format!("Asset metadata could not be updated: {error}"))?;
    Ok(())
}

/// Updates canonical file locations after a filesystem move while retaining
/// the same Asset IDs and production content.
pub fn relocate_content_location(
    data_root: &Path,
    old_prefix: &str,
    new_prefix: &str,
) -> Result<(), String> {
    if old_prefix.trim().is_empty() || new_prefix.trim().is_empty() {
        return Ok(());
    }
    let connection = open(data_root)?;
    let old_prefix = old_prefix.trim_end_matches(['\\', '/']);
    let new_prefix = new_prefix.trim_end_matches(['\\', '/']);
    connection
        .execute(
            "UPDATE assets
             SET content_location = ?2 || substr(content_location, length(?1) + 1),
                 updated_at_ms = ?3
             WHERE content_location = ?1
                OR (substr(content_location, 1, length(?1)) = ?1
                    AND substr(content_location, length(?1) + 1, 1) IN ('/', '\\'))",
            params![old_prefix, new_prefix, now_ms() as i64],
        )
        .map_err(|error| format!("Asset locations could not be relocated: {error}"))?;
    Ok(())
}

fn upsert_asset_row(
    transaction: &Connection,
    id: &AssetId,
    kind: AssetKind,
    name: &str,
    content_location: &str,
    now_ms: u64,
    provenance: &Option<Provenance>,
) -> Result<(), String> {
    let db_kind = kind_to_db(kind);
    let (operation, parameters) = match provenance {
        Some(provenance) => (
            Some(operation_to_db(provenance.operation)),
            Some(
                serde_json::to_string(&provenance.parameters).map_err(|error| {
                    format!("Provenance parameters could not be encoded: {error}")
                })?,
            ),
        ),
        None => (None, None),
    };
    transaction
        .execute(
            "INSERT INTO assets (
                 id, name, kind, tag, note,
                 created_at_ms, updated_at_ms,
                 content_location, provenance_operation, provenance_parameters, favorite
             )
             VALUES (?1, ?2, ?3, NULL, NULL, ?5, ?5, ?4, ?6, ?7, 0)
             ON CONFLICT(id) DO UPDATE SET
                 name = excluded.name,
                 kind = excluded.kind,
                 updated_at_ms = excluded.updated_at_ms,
                 content_location = excluded.content_location,
                 provenance_operation = excluded.provenance_operation,
                 provenance_parameters = excluded.provenance_parameters",
            params![
                id.as_str(),
                name,
                db_kind,
                content_location,
                now_ms as i64,
                operation,
                parameters,
            ],
        )
        .map_err(|error| format!("Asset metadata could not be persisted: {error}"))?;
    Ok(())
}

fn set_source_relations(
    transaction: &Connection,
    id: &AssetId,
    provenance: Option<&Provenance>,
) -> Result<(), String> {
    transaction
        .execute(
            "DELETE FROM asset_relations WHERE asset_id = ?1 AND relation = ?2",
            params![id.as_str(), DERIVED_FROM],
        )
        .map_err(|error| format!("Stale provenance relations could not be cleared: {error}"))?;
    if let Some(provenance) = provenance {
        for source in provenance.source_asset_ids() {
            transaction
                .execute(
                    "INSERT OR IGNORE INTO asset_relations (asset_id, related_asset_id, relation)
                     VALUES (?1, ?2, ?3)",
                    params![id.as_str(), source.as_str(), DERIVED_FROM],
                )
                .map_err(|error| format!("Provenance relation could not be persisted: {error}"))?;
        }
    }
    Ok(())
}

/// Resolves an [`AssetId`] to its content file location. Returns `None` when the
/// canonical record is missing (a lone file is never auto-restored).
///
/// # Errors
/// Returns an error when the database or saved location cannot be read.
pub fn resolve_content_location(data_root: &Path, id: &AssetId) -> Result<Option<String>, String> {
    let connection = open(data_root)?;
    let location: Option<String> = connection
        .query_row(
            "SELECT content_location FROM assets WHERE id = ?1",
            params![id.as_str()],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| format!("asset content location could not be read: {error}"))?;
    match location {
        Some(location) if location.is_empty() => Err("asset content location is empty".into()),
        location => Ok(location),
    }
}

/// Resolves the registered content locations for a set of assets.
///
/// # Errors
/// Returns an error if the database or a saved location cannot be read.
pub fn resolve_content_locations(
    data_root: &Path,
    ids: &std::collections::HashSet<AssetId>,
) -> Result<HashMap<AssetId, String>, String> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let connection = open(data_root)?;
    let ids = ids.iter().collect::<Vec<_>>();
    let mut result = HashMap::with_capacity(ids.len());
    for chunk in ids.chunks(ASSET_LOOKUP_CHUNK) {
        let placeholders = std::iter::repeat_n("?", chunk.len())
            .collect::<Vec<_>>()
            .join(",");
        let mut statement = connection
            .prepare(&format!(
                "SELECT id, content_location FROM assets WHERE id IN ({placeholders})"
            ))
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map(
                params_from_iter(chunk.iter().map(|id| id.as_str())),
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
            )
            .map_err(|error| format!("asset content location could not be read: {error}"))?;
        for row in rows {
            let (id, location) =
                row.map_err(|error| format!("asset content location could not be read: {error}"))?;
            let Some(location) = location else {
                continue;
            };
            if location.is_empty() {
                return Err("asset content location is empty".into());
            }
            let id = AssetId::from_normalized(&id)
                .map_err(|error| format!("asset id could not be read: {error}"))?;
            result.insert(id, location);
        }
    }
    Ok(result)
}

/// Resolves a string AssetId (any form accepted by [`AssetId::from_normalized`])
/// to a validated on-disk audio file path. Shared by background jobs that need
/// to hand a path to a worker without exposing Asset storage internals to the
/// command layer. The Asset must exist, must be an audio Asset, and its
/// content file must still be present.
pub fn resolve_audio_path(data_root: &Path, value: &str) -> Result<PathBuf, String> {
    let asset_id =
        AssetId::from_normalized(value).map_err(|error| format!("Asset id is invalid: {error}"))?;
    let asset = load(data_root, &asset_id)?
        .ok_or_else(|| format!("Audio asset is not registered: {asset_id}"))?;
    if asset.kind != AssetKind::Audio {
        return Err(format!("Asset {asset_id} is not an audio asset."));
    }
    let path = PathBuf::from(asset.content_location);
    if !path.is_file() {
        return Err(format!(
            "Audio asset content does not exist: {}",
            path.display()
        ));
    }
    Ok(path)
}

/// Verifies that every canonical AssetId that `candidate` references and
/// `previous` did not has a corresponding canonical Asset record.
///
/// References `previous` already held are not checked, so a Project can keep
/// editing a song whose Assets were removed. This intentionally does not
/// inspect the content file. A canonical record whose file has gone missing is
/// still a valid session reference and is surfaced separately as a missing
/// dependency by the missing-dependency workflow.
pub(crate) fn validate_new_references(
    data_root: &Path,
    previous: &CreativeSession,
    candidate: &CreativeSession,
) -> Result<(), String> {
    let known = asset_references(previous)
        .into_iter()
        .map(|(_, _, asset_id, _)| asset_id)
        .collect::<std::collections::HashSet<_>>();
    let references = asset_references(candidate)
        .into_iter()
        .filter(|(_, _, asset_id, _)| !known.contains(asset_id))
        .collect::<Vec<_>>();
    if references.is_empty() {
        return Ok(());
    }

    let connection = open(data_root)
        .map_err(|error| format!("Session Asset validation could not open the Library: {error}"))?;
    let mut lookup = connection
        .prepare("SELECT id, kind, name, content_location FROM assets WHERE id = ?1")
        .map_err(|error| format!("Session Asset validation could not prepare a lookup: {error}"))?;
    let mut checked = std::collections::HashMap::new();
    for (reference_kind, reference_id, asset_id, expected_kind) in references {
        if let Some(previous_kind) = checked.get(&asset_id) {
            if *previous_kind != expected_kind {
                return Err(format!(
                    "Session references AssetId {asset_id} as both {previous_kind:?} and {expected_kind:?}."
                ));
            }
            continue;
        }
        checked.insert(asset_id.clone(), expected_kind);
        let record = lookup
            .query_row(params![asset_id.as_str()], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })
            .optional()
            .map_err(|error| {
                format!("Session Asset validation could not read '{asset_id}': {error}")
            })?;
        let Some((id, kind, name, content_location)) = record else {
            return Err(format!(
                "Session references unknown AssetId {asset_id} ({reference_kind} '{reference_id}')."
            ));
        };
        let actual_kind = kind.as_deref().and_then(kind_from_db);
        let is_canonical = id
            .and_then(|value| AssetId::from_normalized(value).ok())
            .is_some()
            && actual_kind.is_some()
            && name.is_some()
            && content_location.is_some();
        if !is_canonical {
            return Err(format!(
                "Session references unknown AssetId {asset_id} ({reference_kind} '{reference_id}')."
            ));
        }
        if actual_kind != Some(expected_kind) {
            return Err(format!(
                "Session {reference_kind} '{reference_id}' references AssetId {asset_id} of a different kind."
            ));
        }
    }
    Ok(())
}

/// Lists every Asset reference of a session with the expected Asset kind and
/// a description of where the reference is made.
fn asset_references(session: &CreativeSession) -> Vec<(&'static str, String, AssetId, AssetKind)> {
    let mut references = Vec::new();
    session
        .arrangement
        .visit_asset_references(|owner, asset_id, kind| {
            let (label, reference_id) = match owner {
                riffra_core::AssetReferenceOwner::AudioClip(id) => {
                    ("arrangement audio clip", id.as_str())
                }
                riffra_core::AssetReferenceOwner::MidiClip(id) => {
                    ("arrangement MIDI clip", id.as_str())
                }
                riffra_core::AssetReferenceOwner::Take(id) => ("recording take", id.as_str()),
            };
            references.push((label, reference_id.to_owned(), asset_id.clone(), kind));
        });
    references
}

/// Builds a collision-resistant destination under the canonical import folder.
pub(crate) fn unique_import_destination(
    data_root: &Path,
    name: &str,
    source: &Path,
) -> Result<PathBuf, String> {
    let extension = source
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("wav");
    unique_import_destination_with_ext(data_root, name, extension)
}

/// Builds a collision-resistant destination under the canonical import folder
/// with an explicit extension.
pub(crate) fn unique_import_destination_with_ext(
    data_root: &Path,
    name: &str,
    extension: &str,
) -> Result<PathBuf, String> {
    let directory = data_root.join("assets").join("imports");
    fs::create_dir_all(&directory)
        .map_err(|error| format!("Import asset folder could not be created: {error}"))?;
    let safe = safe_name(name, "asset");
    let extension = extension.trim_start_matches('.');
    if extension.is_empty()
        || !extension
            .chars()
            .all(|character| character.is_ascii_alphanumeric())
    {
        return Err("Import asset extension is invalid.".into());
    }
    let mut destination = directory.join(format!("{safe}-{}.{extension}", now_ms()));
    let mut suffix = 1_u32;
    while destination.exists() {
        destination = directory.join(format!("{safe}-{}-{suffix}.{extension}", now_ms()));
        suffix = suffix.saturating_add(1);
    }
    Ok(destination)
}

/// Copies an external WAV into the canonical import folder and registers it as
/// a new Audio Asset. The caller owns the returned registration until it is
/// retained by a committed Session; use [`discard_staged_audio_import`] to roll
/// it back without touching existing Assets.
///
/// # Errors
/// Returns an error when the source cannot be copied or registration fails. A
/// failed registration removes the copied file again.
pub fn stage_audio_import(
    data_root: &Path,
    source: &Path,
    name: &str,
) -> Result<(AssetId, String), String> {
    let destination = unique_import_destination(data_root, name, source)?;
    if let Err(error) = fs::copy(source, &destination) {
        let _ = fs::remove_file(&destination);
        return Err(format!("audio file could not be imported: {error}"));
    }
    let location = destination.to_string_lossy().into_owned();
    match register(
        data_root,
        AssetKind::Audio,
        name,
        &location,
        Some(Provenance::imported()),
    ) {
        Ok(id) => Ok((id, location)),
        Err(error) => {
            let _ = fs::remove_file(&destination);
            Err(error)
        }
    }
}

/// Discards an Audio Asset registration staged by [`stage_audio_import`] and
/// removes its copied content file. Existing Assets with other references are
/// never removed.
///
/// # Errors
/// Returns an error when the registration cannot be discarded. A missing file
/// is treated as already removed.
pub fn discard_staged_audio_import(
    data_root: &Path,
    id: &AssetId,
    content_location: &str,
) -> Result<(), String> {
    discard_output_registration(data_root, id, content_location)?;
    match fs::remove_file(content_location) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!(
            "staged audio file could not be removed: {content_location}: {error}"
        )),
    }
}

/// Imports a Standard MIDI File as an immutable canonical Asset.
pub fn import_midi_asset(
    data_root: &Path,
    source_path: &str,
    name: Option<&str>,
) -> Result<AssetId, String> {
    let source = Path::new(source_path);
    let is_midi = source
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("mid") || extension.eq_ignore_ascii_case("midi")
        });
    if !is_midi {
        return Err("Selected file is not a Standard MIDI File (.mid / .midi).".into());
    }
    let bytes =
        fs::read(source).map_err(|error| format!("MIDI file could not be read: {error}"))?;
    let stem = source
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("midi");
    let display_name = name
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(stem);
    import_midi_bytes(data_root, display_name, &bytes)
}

/// Imports validated Standard MIDI File bytes as an immutable canonical Asset.
pub fn import_midi_bytes(data_root: &Path, name: &str, bytes: &[u8]) -> Result<AssetId, String> {
    if name.trim().is_empty() {
        return Err("MIDI asset name must not be empty.".into());
    }
    crate::midi_file::parse_smf(bytes, None)?;
    let destination = unique_import_destination_with_ext(data_root, name, "mid")?;
    crate::atomic_io::write_atomic(&destination, bytes)
        .map_err(|error| format!("MIDI file could not be imported: {error}"))?;
    match register(
        data_root,
        AssetKind::Midi,
        name,
        &destination.to_string_lossy(),
        Some(Provenance::imported()),
    ) {
        Ok(id) => Ok(id),
        Err(error) => {
            let _ = fs::remove_file(&destination);
            Err(error)
        }
    }
}

/// Loads a full canonical [`Asset`] by id, including its provenance source ids.
///
/// # Errors
/// Returns an error when the database or stored asset metadata cannot be read.
pub fn load(data_root: &Path, id: &AssetId) -> Result<Option<Asset>, String> {
    let connection = open(data_root)?;
    let row = connection
        .query_row(
            "SELECT id, kind, name, content_location,
                     created_at_ms, updated_at_ms, tag, note, favorite,
                     provenance_operation, provenance_parameters
              FROM assets WHERE id = ?1",
            params![id.as_str()],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<i64>>(4)?,
                    row.get::<_, Option<i64>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, Option<String>>(7)?,
                    row.get::<_, Option<i64>>(8)?,
                    row.get::<_, Option<String>>(9)?,
                    row.get::<_, Option<String>>(10)?,
                ))
            },
        )
        .optional()
        .map_err(|error| format!("asset could not be read: {error}"))?;
    let Some(row) = row else {
        return Ok(None);
    };
    let (
        id_value,
        kind_value,
        name,
        content_location,
        created_at_ms,
        updated_at_ms,
        tag,
        note,
        favorite,
        operation,
        parameters,
    ) = row;
    let kind = kind_value
        .as_deref()
        .and_then(kind_from_db)
        .ok_or("asset has an invalid kind")?;
    let provenance = build_provenance(&connection, id.as_str(), operation, parameters)?;
    let created_at_ms = created_at_ms
        .map(u64::try_from)
        .transpose()
        .map_err(|_| "asset has an invalid creation timestamp")?;
    let updated_at_ms = updated_at_ms
        .map(u64::try_from)
        .transpose()
        .map_err(|_| "asset has an invalid update timestamp")?;
    Ok(Some(Asset {
        id: AssetId::from_normalized(id_value)
            .map_err(|error| format!("asset has an invalid id: {error}"))?,
        kind,
        name,
        content_location,
        created_at_ms: created_at_ms.unwrap_or_default(),
        updated_at_ms: updated_at_ms.unwrap_or_default(),
        provenance,
        tag,
        note,
        favorite: favorite.unwrap_or(0) != 0,
    }))
}

fn build_provenance(
    connection: &Connection,
    asset_id: &str,
    operation: Option<String>,
    parameters: Option<String>,
) -> Result<Option<Provenance>, String> {
    let Some(operation) = operation else {
        return Ok(None);
    };
    let operation =
        operation_from_db(&operation).ok_or("asset has an invalid provenance operation")?;
    let parameters = parameters
        .map(|value| serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&value))
        .transpose()
        .map_err(|error| format!("asset provenance parameters could not be read: {error}"))?
        .unwrap_or_default();
    let mut statement = connection
        .prepare(
            "SELECT related_asset_id FROM asset_relations
         WHERE asset_id = ?1 AND relation = ?2",
        )
        .map_err(|error| format!("asset provenance query could not be prepared: {error}"))?;
    let source_ids = statement
        .query_map(params![asset_id, DERIVED_FROM], |row| {
            row.get::<_, String>(0)
        })
        .map_err(|error| format!("asset provenance could not be queried: {error}"))?
        .map(|row| {
            let value =
                row.map_err(|error| format!("asset provenance source could not be read: {error}"))?;
            AssetId::from_normalized(value)
                .map_err(|error| format!("asset provenance source is invalid: {error}"))
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(Some(Provenance {
        source_asset_ids: source_ids,
        operation,
        parameters,
    }))
}

pub(crate) fn safe_name(value: &str, fallback: &str) -> String {
    let mut result = value
        .chars()
        .filter_map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                Some(character)
            } else if character.is_whitespace() {
                Some('-')
            } else {
                None
            }
        })
        .collect::<String>();
    result.truncate(80);
    if result.is_empty() {
        fallback.into()
    } else {
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{clip_id, track_id};
    use riffra_core::{AudioClip, MidiClip, TimelineTick, Track};
    use riffra_core::{ProvenanceOperation, mint_asset_id};

    fn root(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("riffra-assets-{label}-{nanos}"))
    }

    fn write_wav(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"RIFF\0\0\0\0WAVE").unwrap();
    }

    #[test]
    fn load_distinguishes_missing_assets_from_database_and_record_errors() {
        // Arrange
        let root = root("load-errors");
        let id = mint_asset_id();
        let location = root.join("source.wav");
        fs::create_dir_all(&root).unwrap();
        fs::write(&location, b"audio").unwrap();

        // Act / Assert
        assert!(load(&root, &id).unwrap().is_none());
        assert!(resolve_content_location(&root, &id).unwrap().is_none());
        register_with_id(
            &root,
            &id,
            AssetKind::Audio,
            "Source",
            &location.to_string_lossy(),
            None,
        )
        .unwrap();
        assert!(load(&root, &id).unwrap().unwrap().provenance.is_none());
        let missing = mint_asset_id();
        let ids = [id.clone(), missing].into_iter().collect();
        let locations = resolve_content_locations(&root, &ids).unwrap();
        assert_eq!(locations.len(), 1);
        assert_eq!(
            locations.get(&id),
            Some(&location.to_string_lossy().into_owned())
        );
        let connection = open(&root).unwrap();
        connection
            .execute("UPDATE assets SET content_location = ''", [])
            .unwrap();
        assert!(resolve_content_locations(&root, &ids).is_err());
        connection
            .execute(
                "UPDATE assets SET content_location = ?1",
                [location.to_string_lossy().as_ref()],
            )
            .unwrap();
        for (column, value) in [
            ("kind", "invalid"),
            ("provenance_operation", "invalid"),
            ("provenance_parameters", "invalid"),
        ] {
            connection.execute("UPDATE assets SET kind = 'audio', provenance_operation = 'imported', provenance_parameters = '{}'", []).unwrap();
            connection
                .execute(&format!("UPDATE assets SET {column} = ?1"), [value])
                .unwrap();
            assert!(load(&root, &id).is_err(), "{column}");
        }
        connection
            .execute("UPDATE assets SET provenance_parameters = '{}'", [])
            .unwrap();
        connection
            .execute(
                "INSERT INTO asset_relations VALUES (?1, 'invalid', 'derived-from')",
                [id.as_str()],
            )
            .unwrap();
        assert!(load(&root, &id).is_err());
        connection.execute("DROP TABLE assets", []).unwrap();
        connection
            .execute("CREATE TABLE assets (id TEXT)", [])
            .unwrap();
        assert!(load(&root, &id).is_err());
        assert!(resolve_content_location(&root, &id).is_err());
        drop(connection);
        fs::remove_dir_all(&root).unwrap();
        fs::create_dir_all(root.join("library/riffra.db")).unwrap();
        assert!(load(&root, &id).is_err());
        assert!(resolve_content_location(&root, &id).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn register_mints_a_fresh_id_and_resolves_back_to_the_content_file() {
        let root = root("register");
        let wav = root.join("take.wav");
        write_wav(&wav);
        let id = register(
            &root,
            AssetKind::Audio,
            "take",
            &wav.to_string_lossy(),
            Some(Provenance::recorded_root()),
        )
        .unwrap();
        assert!(id.as_str().starts_with("asset:"));
        let resolved = resolve_content_location(&root, &id).unwrap().unwrap();
        assert_eq!(resolved, wav.to_string_lossy());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn register_refuses_a_missing_content_file() {
        let root = root("missing");
        let error = register(
            &root,
            AssetKind::Audio,
            "ghost",
            &root.join("nope.wav").to_string_lossy(),
            None,
        )
        .unwrap_err();
        assert!(error.contains("does not exist"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn load_round_trips_asset_and_provenance_sources() {
        let root = root("load");
        let source_wav = root.join("raw.wav");
        let processed_wav = root.join("processed.wav");
        write_wav(&source_wav);
        write_wav(&processed_wav);
        let source = register(
            &root,
            AssetKind::Audio,
            "raw",
            &source_wav.to_string_lossy(),
            Some(Provenance::recorded_root()),
        )
        .unwrap();
        let processed = register(
            &root,
            AssetKind::Audio,
            "processed",
            &processed_wav.to_string_lossy(),
            Some(Provenance {
                source_asset_ids: vec![source.clone()],
                operation: ProvenanceOperation::Processed,
                parameters: serde_json::Map::new(),
            }),
        )
        .unwrap();
        let loaded = load(&root, &processed).unwrap().unwrap();
        assert_eq!(loaded.id, processed);
        assert_eq!(loaded.kind, AssetKind::Audio);
        assert_eq!(loaded.content_location, processed_wav.to_string_lossy());
        let provenance = loaded.provenance.unwrap();
        assert_eq!(provenance.operation, ProvenanceOperation::Processed);
        assert!(provenance.source_asset_ids.contains(&source));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn resolve_returns_none_when_no_canonical_record_exists() {
        let root = root("none");
        let orphan = mint_asset_id();
        assert!(resolve_content_location(&root, &orphan).unwrap().is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn reference_validation_rejects_unknown_arrangement_asset() {
        let root = root("validate-clip");
        let asset_id = mint_asset_id();
        let mut session = CreativeSession::new(1_000);
        session
            .arrangement
            .tracks
            .push(Track::audio(track_id("main"), "Main".into()));
        session.arrangement.audio_clips.push(AudioClip::full_source(
            clip_id("clip:unknown"),
            "unknown".into(),
            track_id("main"),
            asset_id,
            TimelineTick(0),
            48_000,
            4_800,
        ));

        let error = validate_new_references(&root, &CreativeSession::new(0), &session).unwrap_err();
        assert!(error.contains("arrangement audio clip 'clip:unknown'"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn reference_validation_rejects_unknown_midi_asset() {
        let root = root("validate-midi-clip");
        let asset_id = mint_asset_id();
        let mut session = CreativeSession::new(1_000);
        session.arrangement.tracks.push(Track::instrument(
            track_id("instrument"),
            "Instrument".into(),
        ));
        session.arrangement.midi_clips.push(MidiClip {
            instrument_control_events: Vec::new(),
            id: clip_id("midi-clip:unknown"),
            name: "unknown".into(),
            track_id: track_id("instrument"),
            asset_id: Some(asset_id),
            start_tick: TimelineTick(0),
            duration_ticks: 960,
            notes: Vec::new(),
            events: Vec::new(),
            muted: false,
            loop_enabled: false,
            recording_take_id: None,
        });

        let error = validate_new_references(&root, &CreativeSession::new(0), &session).unwrap_err();
        assert!(error.contains("arrangement MIDI clip 'midi-clip:unknown'"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn reference_validation_rejects_an_asset_of_the_wrong_kind() {
        // Arrange
        let root = root("validate-kind");
        std::fs::create_dir_all(&root).unwrap();
        let wav = root.join("audio.wav");
        std::fs::write(&wav, b"audio").unwrap();
        let audio = register(
            &root,
            AssetKind::Audio,
            "audio",
            &wav.to_string_lossy(),
            None,
        )
        .unwrap();
        let mut session = CreativeSession::new(1_000);
        session.arrangement.tracks.push(Track::instrument(
            track_id("instrument"),
            "Instrument".into(),
        ));
        session.arrangement.midi_clips.push(MidiClip {
            instrument_control_events: Vec::new(),
            id: clip_id("midi-clip:wrong-kind"),
            name: "wrong".into(),
            track_id: track_id("instrument"),
            asset_id: Some(audio),
            start_tick: TimelineTick(0),
            duration_ticks: 960,
            notes: Vec::new(),
            events: Vec::new(),
            muted: false,
            loop_enabled: false,
            recording_take_id: None,
        });

        // Act
        let error = validate_new_references(&root, &CreativeSession::new(0), &session).unwrap_err();

        // Assert
        assert!(error.contains("different kind"), "{error}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn relocating_content_locations_matches_only_a_complete_path_prefix() {
        // Arrange
        let root = root("relocate-prefix");
        let old = root.join("a_b");
        let sibling_root = root.join("axb");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&sibling_root).unwrap();
        let inside = old.join("a.wav");
        let sibling = sibling_root.join("b.wav");
        std::fs::write(&inside, b"inside").unwrap();
        std::fs::write(&sibling, b"sibling").unwrap();
        let inside_id = register(
            &root,
            AssetKind::Audio,
            "inside",
            &inside.to_string_lossy(),
            None,
        )
        .unwrap();
        let sibling_id = register(
            &root,
            AssetKind::Audio,
            "sibling",
            &sibling.to_string_lossy(),
            None,
        )
        .unwrap();
        let new = root.join("new");

        // Act
        relocate_content_location(&root, &old.to_string_lossy(), &new.to_string_lossy()).unwrap();

        // Assert
        assert_eq!(
            load(&root, &inside_id).unwrap().unwrap().content_location,
            new.join("a.wav").to_string_lossy()
        );
        assert_eq!(
            load(&root, &sibling_id).unwrap().unwrap().content_location,
            sibling.to_string_lossy()
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn reference_validation_skips_the_database_without_new_references() {
        // Arrange
        let root = root("validate-no-new");
        let mut previous = CreativeSession::new(1_000);
        previous
            .arrangement
            .tracks
            .push(Track::audio(track_id("main"), "Main".into()));
        previous
            .arrangement
            .audio_clips
            .push(AudioClip::full_source(
                clip_id("clip:kept"),
                "kept".into(),
                track_id("main"),
                mint_asset_id(),
                TimelineTick(0),
                48_000,
                4_800,
            ));
        let mut candidate = previous.clone();
        candidate.project_name = Some("Renamed".into());

        // Act
        let result = validate_new_references(&root, &previous, &candidate);

        // Assert
        assert!(result.is_ok());
        assert!(!root.join("library/riffra.db").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn import_midi_bytes_registers_the_payload_and_rejects_an_empty_name() {
        let root = root("midi-bytes");
        let mut track = Vec::new();
        track.extend_from_slice(&[0, 0x90, 60, 100, 0x83, 0x60, 0x80, 60, 0, 0, 0xff, 0x2f, 0]);
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"MThd");
        bytes.extend_from_slice(&[0, 0, 0, 6, 0, 0, 0, 1, 1, 0xe0]);
        bytes.extend_from_slice(b"MTrk");
        bytes.extend_from_slice(&(track.len() as u32).to_be_bytes());
        bytes.extend_from_slice(&track);

        let id = import_midi_bytes(&root, "dropped", &bytes).unwrap();
        let asset = load(&root, &id).unwrap().unwrap();
        assert_eq!(asset.kind, AssetKind::Midi);
        assert_eq!(asset.name, "dropped");
        assert_eq!(
            asset.provenance.unwrap().operation,
            ProvenanceOperation::Imported
        );
        let destination = PathBuf::from(asset.content_location);
        assert!(destination.starts_with(root.join("assets/imports")));
        assert_eq!(
            destination.extension().and_then(|value| value.to_str()),
            Some("mid")
        );
        assert_eq!(std::fs::read(destination).unwrap(), bytes);
        assert!(
            import_midi_bytes(&root, "   ", &bytes)
                .unwrap_err()
                .contains("must not be empty")
        );
        let _ = std::fs::remove_dir_all(root);
    }
    #[test]
    fn reference_validation_rejects_unknown_take_asset() {
        let root = root("validate-take");
        let asset_id = mint_asset_id();
        let mut session = CreativeSession::new(1_000);
        let track_id = track_id("main");
        session
            .arrangement
            .tracks
            .push(Track::audio(track_id.clone(), "Main".into()));
        let take_id: riffra_core::TakeId = "take:1".try_into().unwrap();
        let recording_id: riffra_core::RecordingSessionId = "recording:1".try_into().unwrap();
        let clip = riffra_core::AudioClip {
            recording_take_id: Some(take_id.clone()),
            ..riffra_core::AudioClip::full_source(
                clip_id("clip:take"),
                "Take".into(),
                track_id.clone(),
                mint_asset_id(),
                TimelineTick(0),
                48_000,
                4_800,
            )
        };
        session.arrangement.audio_clips.push(clip.clone());
        let previous = session.clone();
        session
            .arrangement
            .recording_sessions
            .push(riffra_core::RecordingSessionRecord {
                id: recording_id.clone(),
                start_tick: TimelineTick(0),
                track_slots: vec![riffra_core::RecordingSessionTrackSlot {
                    track_id: track_id.clone(),
                    active_take_id: take_id.clone(),
                    timeline_clip_id: clip.id,
                }],
                pass_ids: vec!["pass:1".into()],
            });
        session
            .arrangement
            .recording_passes
            .push(riffra_core::RecordingPassRecord {
                id: "pass:1".into(),
                session_id: recording_id.clone(),
                ordinal: 1,
                start_tick: TimelineTick(0),
                duration_ticks: 960,
                partial_start: false,
                partial_end: false,
                track_take_ids: vec![take_id.clone()],
            });
        session
            .arrangement
            .takes
            .push(riffra_core::RecordingTakeRecord {
                id: take_id,
                session_id: recording_id,
                pass_id: "pass:1".into(),
                track_id,
                start_tick: TimelineTick(0),
                duration_ticks: 960,
                source_start_sample: 0,
                source_end_sample: 4_800,
                raw_audio: Some(riffra_core::TakeAudioSource {
                    asset_id,
                    source_start_sample: 0,
                    source_end_sample: 4_800,
                    tail_end_sample: 4_800,
                    sample_rate: 48_000,
                }),
                processed_audio: None,
                midi_asset_id: None,
            });

        let error = validate_new_references(&root, &previous, &session).unwrap_err();
        assert!(error.contains("recording take 'take:1'"), "{error}");
        let _ = std::fs::remove_dir_all(root);
    }
}
