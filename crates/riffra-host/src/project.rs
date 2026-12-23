use crate::asset;
use crate::library_db::LibraryDb;
use riffra_core::{
    AssetId, AssetKind, CreativeSession, Provenance, WorkState, deserialize_package_session,
    serialize_package_session,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashSet},
    fs,
    io::{Read, Write},
    path::{Component, Path},
};
use uuid::Uuid;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;
const MAX_PACKAGE_ENTRY_BYTES: u64 = 512 * 1024 * 1024;
const MAX_PACKAGE_TOTAL_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Summary of a completed project export.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectExport {
    /// Absolute path to the written `.riffra` package.
    pub path: String,
    /// Session identity included in the manifest.
    pub session_id: String,
    /// Timestamp supplied to the export operation.
    pub exported_at_ms: u64,
    /// Number of referenced Asset records in the manifest.
    pub asset_count: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PackagedAsset {
    asset_id: AssetId,
    name: String,
    asset_kind: AssetKind,
    provenance: Option<Provenance>,
    package_path: String,
    state: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PackagedInstrumentSnapshot {
    snapshot_id: String,
    files: Vec<String>,
}

/// Package metadata stored as `project.json`. The session and its work state
/// are stored as one document in `session.json`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectManifest {
    exported_at_ms: u64,
    assets: Vec<PackagedAsset>,
    #[serde(default)]
    instrument_snapshots: Vec<PackagedInstrumentSnapshot>,
}

/// Archive entry holding the package's session document.
const SESSION_ENTRY: &str = "session.json";

/// Reads one metadata entry of a package, bounded by the manifest size limit.
fn read_limited_entry(
    archive: &mut ZipArchive<fs::File>,
    name: &str,
    label: &str,
) -> Result<Vec<u8>, String> {
    let mut payload = Vec::new();
    archive
        .by_name(name)
        .map_err(|error| format!("Project archive has no {name} {label}: {error}"))?
        .take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut payload)
        .map_err(|error| format!("Project {label} could not be read: {error}"))?;
    if payload.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(format!(
            "Project {label} exceeds the {MAX_MANIFEST_BYTES} byte limit."
        ));
    }
    Ok(payload)
}

/// Collects the distinct asset ids referenced by a session's clips and takes.
fn referenced_asset_ids(session: &CreativeSession) -> Vec<AssetId> {
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    session
        .arrangement
        .visit_asset_references(|_, asset_id, _| {
            if seen.insert(asset_id.clone()) {
                ids.push(asset_id.clone());
            }
        });
    ids
}

/// Exports a session and its referenced Assets into a project package.
///
/// # Errors
/// Returns an error when the output archive, Asset content, or manifest cannot
/// be written.
pub fn export(
    db: &LibraryDb,
    session: &CreativeSession,
    work: &WorkState,
    exported_at_ms: u64,
    output: &Path,
) -> Result<ProjectExport, String> {
    let data_root = db.data_root();
    let mut assets = Vec::new();
    let mut asset_sources = Vec::new();
    for (index, asset_id) in referenced_asset_ids(session).into_iter().enumerate() {
        let Some(canonical) = asset::load(db, &asset_id)? else {
            assets.push(PackagedAsset {
                asset_id: asset_id.clone(),
                name: "missing".into(),
                asset_kind: referenced_asset_kind(session, &asset_id),
                provenance: None,
                package_path: String::new(),
                state: "missing".into(),
            });
            continue;
        };
        let source_path = Path::new(&canonical.content_location);
        let base = source_path
            .file_stem()
            .and_then(|name| name.to_str())
            .map(|name| asset::safe_name(name, "project"))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| asset::safe_name(&canonical.name, "project"));
        let extension = source_path
            .extension()
            .and_then(|extension| extension.to_str())
            .filter(|extension| {
                !extension.is_empty()
                    && extension
                        .chars()
                        .all(|character| character.is_ascii_alphanumeric())
            })
            .map(|extension| format!(".{extension}"))
            .unwrap_or_default();
        let (state, package_path) = if source_path.is_file() {
            let package_name = format!("{}-{}{}", index + 1, base, extension);
            let package_path = Path::new("assets").join(&package_name);
            asset_sources.push((package_path.clone(), source_path.to_path_buf()));
            (
                "collected".to_string(),
                package_path.to_string_lossy().replace('\\', "/"),
            )
        } else {
            ("missing".to_string(), String::new())
        };
        assets.push(PackagedAsset {
            asset_id,
            name: canonical.name,
            asset_kind: canonical.kind,
            provenance: canonical.provenance,
            package_path,
            state,
        });
    }
    let instrument_snapshots = referenced_instrument_snapshots(data_root, session)?;

    let manifest = ProjectManifest {
        exported_at_ms,
        assets,
        instrument_snapshots,
    };
    let payload = serde_json::to_vec_pretty(&manifest)
        .map_err(|error| format!("Project manifest could not be encoded: {error}"))?;
    let mut packaged_session = session.clone();
    if let Some(source) = packaged_session.score_source.as_mut() {
        source.path = None;
        source.bindings.clear();
    }
    let session_payload = serialize_package_session(&packaged_session, work)
        .map_err(|error| format!("Project session could not be encoded: {error}"))?;
    if output.extension().and_then(|extension| extension.to_str()) != Some("riffra") {
        return Err("Project export path must use the .riffra extension.".into());
    }
    let parent = output
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .map_err(|error| format!("Project export folder could not be created: {error}"))?;
    let file_name = output
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "Project export path is invalid.".to_string())?;
    let temporary = parent.join(format!(
        ".{file_name}.{}-{}.tmp",
        std::process::id(),
        exported_at_ms
    ));
    let result = (|| {
        let file = fs::File::create(&temporary)
            .map_err(|error| format!("Project archive could not be created: {error}"))?;
        let mut archive = ZipWriter::new(file);
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        archive
            .start_file("project.json", options)
            .map_err(|error| format!("Project manifest could not be archived: {error}"))?;
        archive
            .write_all(&payload)
            .map_err(|error| format!("Project manifest could not be archived: {error}"))?;
        archive
            .start_file(SESSION_ENTRY, options)
            .map_err(|error| format!("Project session could not be archived: {error}"))?;
        archive
            .write_all(&session_payload)
            .map_err(|error| format!("Project session could not be archived: {error}"))?;
        for (package_path, source_path) in asset_sources {
            let entry = package_path.to_string_lossy().replace('\\', "/");
            archive
                .start_file(entry, options)
                .map_err(|error| format!("Project Asset could not be archived: {error}"))?;
            let mut source = fs::File::open(&source_path)
                .map_err(|error| format!("Project Asset could not be opened: {error}"))?;
            std::io::copy(&mut source, &mut archive)
                .map_err(|error| format!("Project Asset could not be archived: {error}"))?;
        }
        for snapshot in &manifest.instrument_snapshots {
            for package_path in &snapshot.files {
                let entry = package_path.as_str();
                archive.start_file(entry, options).map_err(|error| {
                    format!("Project instrument snapshot could not be archived: {error}")
                })?;
                let relative = snapshot_file_relative_path(&snapshot.snapshot_id, package_path)?;
                let source_path = data_root
                    .join("project-instruments")
                    .join(&snapshot.snapshot_id)
                    .join(relative);
                let mut source = fs::File::open(&source_path).map_err(|error| {
                    format!("Project instrument snapshot could not be opened: {error}")
                })?;
                std::io::copy(&mut source, &mut archive).map_err(|error| {
                    format!("Project instrument snapshot could not be archived: {error}")
                })?;
            }
        }
        let file = archive
            .finish()
            .map_err(|error| format!("Project archive could not be finalized: {error}"))?;
        file.sync_all()
            .map_err(|error| format!("Project archive could not be synchronized: {error}"))?;
        crate::replace_file(&temporary, output)
            .map_err(|error| format!("Project archive could not be finalized: {error}"))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result?;
    Ok(ProjectExport {
        path: output.to_string_lossy().into_owned(),
        session_id: session.session_id.clone(),
        exported_at_ms,
        asset_count: manifest.assets.len(),
    })
}

/// Imports a `.riffra` archive and restores its Assets and canonical metadata.
///
/// # Errors
/// Returns an error when the manifest, packaged paths, or Asset conflicts are
/// invalid.
pub fn import(db: &LibraryDb, path: &Path) -> Result<(CreativeSession, WorkState), String> {
    let data_root = db.data_root();
    if path.extension().and_then(|extension| extension.to_str()) != Some("riffra") {
        return Err("Project package must use the .riffra extension.".into());
    }
    let file = fs::File::open(path)
        .map_err(|error| format!("Project archive could not be opened: {error}"))?;
    let mut archive =
        ZipArchive::new(file).map_err(|error| format!("Project archive is invalid: {error}"))?;
    let mut total_uncompressed = 0_u64;
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|error| format!("Project archive is invalid: {error}"))?;
        let name = entry
            .name()
            .map_err(|error| format!("Project archive is invalid: {error}"))?
            .into_owned();
        resolve_packaged_path(Path::new("."), &name)?;
        if entry.size() > MAX_PACKAGE_ENTRY_BYTES {
            return Err(format!(
                "Project archive entry '{name}' exceeds the {MAX_PACKAGE_ENTRY_BYTES} byte limit."
            ));
        }
        total_uncompressed = total_uncompressed.saturating_add(entry.size());
        if total_uncompressed > MAX_PACKAGE_TOTAL_BYTES {
            return Err(format!(
                "Project archive exceeds the {MAX_PACKAGE_TOTAL_BYTES} byte total limit."
            ));
        }
    }
    let manifest_payload = read_limited_entry(&mut archive, "project.json", "manifest")?;
    let manifest = serde_json::from_slice::<ProjectManifest>(&manifest_payload)
        .map_err(|error| format!("Project manifest is invalid: {error}"))?;
    let _exported_at_ms = manifest.exported_at_ms;
    let session_payload = read_limited_entry(&mut archive, SESSION_ENTRY, "session")?;
    let (session, mut work) = deserialize_package_session(&session_payload)
        .map_err(|error| format!("Project session is invalid: {error}"))?;
    let session = session.validate_and_normalize()?;
    work.rescale_nearest(session.arrangement.timebase.ppq);
    let work = work.validate_and_normalize(&session)?;
    validate_instrument_snapshot_references(&session, &manifest.instrument_snapshots)?;
    let mut manifest_asset_ids = HashSet::new();
    for asset in &manifest.assets {
        AssetId::from_normalized(asset.asset_id.as_str()).map_err(|_| {
            format!(
                "Project references a non-canonical AssetId: {}.",
                asset.asset_id
            )
        })?;
        resolve_packaged_path(Path::new("."), &asset.package_path)?;
        if !manifest_asset_ids.insert(asset.asset_id.clone()) {
            return Err(format!(
                "Project manifest contains duplicate AssetId: {}.",
                asset.asset_id
            ));
        }
    }
    let referenced_ids = referenced_asset_ids(&session)
        .into_iter()
        .collect::<HashSet<_>>();
    if manifest_asset_ids != referenced_ids {
        return Err(
            "Project manifest Assets do not match the Assets referenced by the session.".into(),
        );
    }
    let import_id = Uuid::now_v7();
    let staging_dir = data_root
        .join("assets")
        .join(format!(".riffra-import-{import_id}"));
    let snapshot_staging_dir = data_root
        .join("project-instruments")
        .join(format!(".riffra-import-{import_id}"));
    fs::create_dir_all(&staging_dir)
        .map_err(|error| format!("Project Asset staging folder could not be created: {error}"))?;
    fs::create_dir_all(&snapshot_staging_dir).map_err(|error| {
        format!("Project instrument snapshot staging folder could not be created: {error}")
    })?;
    let result = (|| {
        let mut staged_assets = Vec::new();
        let mut missing_assets = Vec::new();
        for (index, asset) in manifest.assets.iter().enumerate() {
            if asset.state == "missing" {
                missing_assets.push(asset.clone());
                continue;
            }
            if asset.state != "collected" {
                return Err(format!(
                    "Project Asset {} has an unsupported state.",
                    asset.asset_id
                ));
            }
            resolve_packaged_path(Path::new("."), &asset.package_path)?;
            let staging_path = staging_dir.join(format!("asset-{index}.tmp"));
            let mut entry = archive
                .by_name(&asset.package_path)
                .map_err(|error| format!("Project Asset is missing from the archive: {error}"))?;
            if entry.is_dir() {
                return Err(format!(
                    "Project Asset archive entry is not a file: {}",
                    asset.package_path
                ));
            }
            let mut destination = fs::File::create(&staging_path).map_err(|error| {
                format!("Project Asset staging file could not be created: {error}")
            })?;
            copy_zip_entry_limited(
                &mut entry,
                &mut destination,
                &asset.package_path,
                "Project Asset",
            )?;
            destination.sync_all().map_err(|error| {
                format!("Project Asset staging file could not be synchronized: {error}")
            })?;
            staged_assets.push((asset.clone(), staging_path));
        }
        stage_instrument_snapshots(
            &mut archive,
            &manifest.instrument_snapshots,
            &snapshot_staging_dir,
        )?;
        for (asset, staging_path) in &staged_assets {
            import_packaged_asset(db, asset, staging_path)?;
        }
        for asset in &missing_assets {
            import_missing_asset(db, asset)?;
        }
        install_instrument_snapshots(
            data_root,
            &manifest.instrument_snapshots,
            &snapshot_staging_dir,
        )?;
        Ok((session, work))
    })();
    let _ = fs::remove_dir_all(&staging_dir);
    let _ = fs::remove_dir_all(&snapshot_staging_dir);
    result
}

/// Imports one packaged asset, preserving its id. A same-id asset whose
/// existing content differs is rejected so import never silently overwrites
/// different production content.
fn import_packaged_asset(
    db: &LibraryDb,
    asset: &PackagedAsset,
    staging_path: &Path,
) -> Result<(), String> {
    let data_root = db.data_root();
    AssetId::from_normalized(asset.asset_id.as_str()).map_err(|_| {
        format!(
            "Project references a non-canonical AssetId: {}.",
            asset.asset_id
        )
    })?;
    if let Some(existing) = asset::load(db, &asset.asset_id)? {
        if Path::new(&existing.content_location).is_file() {
            if !files_equal(Path::new(&existing.content_location), staging_path)? {
                return Err(format!(
                    "Asset {} already exists with different content; refusing to overwrite.",
                    asset.asset_id
                ));
            }
            // Same id, same content: keep the existing asset as-is.
            return Ok(());
        }
        // Existing record but its content file is gone: restore from the package.
        let destination = asset::unique_import_destination(
            data_root,
            &asset.name,
            Path::new(&asset.package_path),
        )?;
        install_staged_asset(staging_path, &destination)?;
        if let Err(error) = asset::register_with_id(
            db,
            &asset.asset_id,
            asset.asset_kind,
            &asset.name,
            &destination.to_string_lossy(),
            asset.provenance.clone(),
        ) {
            let _ = fs::remove_file(&destination);
            return Err(error);
        }
        return Ok(());
    }
    let destination =
        asset::unique_import_destination(data_root, &asset.name, Path::new(&asset.package_path))?;
    install_staged_asset(staging_path, &destination)?;
    if let Err(error) = asset::register_with_id(
        db,
        &asset.asset_id,
        asset.asset_kind,
        &asset.name,
        &destination.to_string_lossy(),
        asset.provenance.clone(),
    ) {
        let _ = fs::remove_file(&destination);
        return Err(error);
    }
    Ok(())
}

fn import_missing_asset(db: &LibraryDb, asset: &PackagedAsset) -> Result<(), String> {
    if asset::load(db, &asset.asset_id)?.is_some() {
        return Ok(());
    }
    let location =
        asset::unique_import_destination_with_ext(db.data_root(), &asset.name, "missing")?;
    asset::register_missing_with_id(
        db,
        &asset.asset_id,
        asset.asset_kind,
        &asset.name,
        &location.to_string_lossy(),
        asset.provenance.clone(),
    )
}

fn referenced_instrument_snapshots(
    data_root: &Path,
    session: &CreativeSession,
) -> Result<Vec<PackagedInstrumentSnapshot>, String> {
    let snapshot_ids = referenced_instrument_snapshot_ids(session)?;
    let mut snapshots = snapshot_ids
        .into_iter()
        .map(|snapshot_id| {
            let root = data_root.join("project-instruments").join(&snapshot_id);
            let metadata = fs::symlink_metadata(&root).map_err(|error| {
                format!("Project instrument snapshot {snapshot_id} could not be read: {error}")
            })?;
            if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() {
                return Err(format!(
                    "Project instrument snapshot {snapshot_id} is not a directory"
                ));
            }
            let mut files = Vec::new();
            collect_snapshot_files(&root, &root, &snapshot_id, &mut files)?;
            if !files.iter().any(|path| path.ends_with("/definition.json")) {
                return Err(format!(
                    "Project instrument snapshot {snapshot_id} has no definition.json"
                ));
            }
            Ok(PackagedInstrumentSnapshot { snapshot_id, files })
        })
        .collect::<Result<Vec<_>, String>>()?;
    snapshots.sort_by(|left, right| left.snapshot_id.cmp(&right.snapshot_id));
    Ok(snapshots)
}

fn referenced_instrument_snapshot_ids(
    session: &CreativeSession,
) -> Result<HashSet<String>, String> {
    let mut snapshot_ids = HashSet::new();
    for track in &session.arrangement.tracks {
        let Some((_, snapshot_id)) = track
            .instrument
            .as_ref()
            .and_then(riffra_core::TrackInstrument::user_snapshot_ids)
        else {
            continue;
        };
        snapshot_ids.insert(canonical_snapshot_id(snapshot_id)?);
    }
    Ok(snapshot_ids)
}

fn validate_instrument_snapshot_references(
    session: &CreativeSession,
    snapshots: &[PackagedInstrumentSnapshot],
) -> Result<(), String> {
    let referenced = referenced_instrument_snapshot_ids(session)?;
    let mut packaged = HashSet::new();
    for snapshot in snapshots {
        let snapshot_id = canonical_snapshot_id(&snapshot.snapshot_id)?;
        if !packaged.insert(snapshot_id.clone()) {
            return Err(format!(
                "Project contains duplicate instrument snapshot: {snapshot_id}"
            ));
        }
    }
    if referenced != packaged {
        return Err(
            "Project instrument snapshots do not match the snapshots referenced by the session."
                .into(),
        );
    }
    Ok(())
}

fn collect_snapshot_files(
    root: &Path,
    current: &Path,
    snapshot_id: &str,
    files: &mut Vec<String>,
) -> Result<(), String> {
    let mut entries = fs::read_dir(current)
        .map_err(|error| format!("Project instrument snapshot could not be enumerated: {error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("Project instrument snapshot entry could not be read: {error}"))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let source = entry.path();
        let metadata = fs::symlink_metadata(&source).map_err(|error| {
            format!("Project instrument snapshot metadata could not be read: {error}")
        })?;
        let file_type = metadata.file_type();
        if file_type.is_symlink() {
            return Err(format!(
                "Project instrument snapshot contains a symlink: {}",
                source.display()
            ));
        }
        if file_type.is_dir() {
            collect_snapshot_files(root, &source, snapshot_id, files)?;
        } else if file_type.is_file() {
            let relative = source
                .strip_prefix(root)
                .map_err(|_| "Project instrument snapshot path escaped its root".to_string())?;
            let relative = relative
                .to_str()
                .ok_or_else(|| "Project instrument snapshot path is not valid UTF-8".to_string())?;
            resolve_packaged_path(Path::new("."), relative)?;
            files.push(format!(
                "instrument-snapshots/{snapshot_id}/{}",
                relative.replace('\\', "/")
            ));
        } else {
            return Err(format!(
                "Project instrument snapshot contains a special file: {}",
                source.display()
            ));
        }
    }
    Ok(())
}

fn canonical_snapshot_id(value: &str) -> Result<String, String> {
    let parsed = Uuid::parse_str(value)
        .map_err(|_| format!("Project instrument snapshot id is invalid: {value}"))?;
    let normalized = parsed.to_string();
    if normalized != value {
        return Err(format!(
            "Project instrument snapshot id must use canonical lowercase UUID form: {value}"
        ));
    }
    Ok(normalized)
}

fn snapshot_file_relative_path(
    snapshot_id: &str,
    package_path: &str,
) -> Result<std::path::PathBuf, String> {
    let prefix = format!("instrument-snapshots/{snapshot_id}/");
    let relative = package_path
        .strip_prefix(&prefix)
        .filter(|relative| !relative.is_empty())
        .ok_or_else(|| "Project instrument snapshot archive path is invalid.".to_string())?;
    resolve_packaged_path(Path::new(""), relative)
}

fn stage_instrument_snapshots(
    archive: &mut ZipArchive<fs::File>,
    snapshots: &[PackagedInstrumentSnapshot],
    staging_root: &Path,
) -> Result<(), String> {
    let mut seen_snapshots = HashSet::new();
    let mut seen_files = HashSet::new();
    for snapshot in snapshots {
        let snapshot_id = canonical_snapshot_id(&snapshot.snapshot_id)?;
        if !seen_snapshots.insert(snapshot_id.clone()) {
            return Err(format!(
                "Project contains duplicate instrument snapshot: {snapshot_id}"
            ));
        }
        let destination_root = staging_root.join(&snapshot_id);
        fs::create_dir_all(&destination_root).map_err(|error| {
            format!("Project instrument snapshot staging folder could not be created: {error}")
        })?;
        let mut has_definition = false;
        for package_path in &snapshot.files {
            let relative = snapshot_file_relative_path(&snapshot_id, package_path)?;
            if !seen_files.insert(package_path.clone()) {
                return Err(format!(
                    "Project contains duplicate instrument snapshot file: {package_path}"
                ));
            }
            if relative.file_name().and_then(|name| name.to_str()) == Some("definition.json")
                && relative.components().count() == 1
            {
                has_definition = true;
            }
            let destination = destination_root.join(&relative);
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent).map_err(|error| {
                    format!(
                        "Project instrument snapshot staging folder could not be created: {error}"
                    )
                })?;
            }
            let mut entry = archive.by_name(package_path).map_err(|error| {
                format!("Project instrument snapshot file is missing from the archive: {error}")
            })?;
            if entry.is_dir() {
                return Err(format!(
                    "Project instrument snapshot archive entry is not a file: {package_path}"
                ));
            }
            let mut output = fs::File::create(&destination).map_err(|error| {
                format!("Project instrument snapshot staging file could not be created: {error}")
            })?;
            copy_zip_entry_limited(
                &mut entry,
                &mut output,
                package_path,
                "Project instrument snapshot",
            )?;
            output.sync_all().map_err(|error| {
                format!(
                    "Project instrument snapshot staging file could not be synchronized: {error}"
                )
            })?;
        }
        if !has_definition {
            return Err(format!(
                "Project instrument snapshot {snapshot_id} has no definition.json"
            ));
        }
    }
    Ok(())
}

fn install_instrument_snapshots(
    data_root: &Path,
    snapshots: &[PackagedInstrumentSnapshot],
    staging_root: &Path,
) -> Result<(), String> {
    let destination_root = data_root.join("project-instruments");
    fs::create_dir_all(&destination_root).map_err(|error| {
        format!("Project instrument snapshot root could not be created: {error}")
    })?;
    let mut to_install = Vec::new();
    for snapshot in snapshots {
        let snapshot_id = canonical_snapshot_id(&snapshot.snapshot_id)?;
        let destination = destination_root.join(&snapshot_id);
        match fs::symlink_metadata(&destination) {
            Ok(_) => {
                let staged = staging_root.join(&snapshot_id);
                if snapshot_directories_equal(&destination, &staged)? {
                    fs::remove_dir_all(&staged).map_err(|error| {
                        format!(
                            "Project instrument snapshot staging folder could not be removed: {error}"
                        )
                    })?;
                } else {
                    return Err(format!(
                        "Project instrument snapshot already exists with different content: {snapshot_id}"
                    ));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                to_install.push(snapshot_id);
            }
            Err(error) => {
                return Err(format!(
                    "Project instrument snapshot could not be inspected: {error}"
                ));
            }
        }
    }
    for snapshot_id in to_install {
        fs::rename(
            staging_root.join(&snapshot_id),
            destination_root.join(&snapshot_id),
        )
        .map_err(|error| format!("Project instrument snapshot could not be installed: {error}"))?;
    }
    Ok(())
}

fn snapshot_directories_equal(left: &Path, right: &Path) -> Result<bool, String> {
    let left_files = snapshot_file_set(left)?;
    let right_files = snapshot_file_set(right)?;
    if left_files != right_files {
        return Ok(false);
    }
    for relative in left_files {
        if !files_equal_with_label(
            &left.join(&relative),
            &right.join(&relative),
            "Project instrument snapshot",
        )? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn snapshot_file_set(root: &Path) -> Result<BTreeSet<std::path::PathBuf>, String> {
    let metadata = fs::symlink_metadata(root)
        .map_err(|error| format!("Project instrument snapshot could not be inspected: {error}"))?;
    if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() {
        return Err("Project instrument snapshot is not a regular directory".into());
    }
    let mut files = BTreeSet::new();
    collect_snapshot_file_set(root, root, &mut files)?;
    Ok(files)
}

fn collect_snapshot_file_set(
    root: &Path,
    current: &Path,
    files: &mut BTreeSet<std::path::PathBuf>,
) -> Result<(), String> {
    let mut directory_entries = fs::read_dir(current)
        .map_err(|error| format!("Project instrument snapshot could not be enumerated: {error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("Project instrument snapshot entry could not be read: {error}"))?;
    directory_entries.sort_by_key(|entry| entry.file_name());
    for entry in directory_entries {
        let source = entry.path();
        let relative = source
            .strip_prefix(root)
            .map_err(|_| "Project instrument snapshot path escaped its root".to_string())?
            .to_path_buf();
        let metadata = fs::symlink_metadata(&source).map_err(|error| {
            format!("Project instrument snapshot metadata could not be read: {error}")
        })?;
        let file_type = metadata.file_type();
        if file_type.is_symlink() {
            return Err(format!(
                "Project instrument snapshot contains a symlink: {}",
                source.display()
            ));
        }
        if file_type.is_dir() {
            collect_snapshot_file_set(root, &source, files)?;
        } else if file_type.is_file() {
            files.insert(relative);
        } else {
            return Err(format!(
                "Project instrument snapshot contains a special file: {}",
                source.display()
            ));
        }
    }
    Ok(())
}

fn copy_zip_entry_limited(
    entry: &mut impl Read,
    destination: &mut impl Write,
    package_path: &str,
    label: &str,
) -> Result<(), String> {
    let mut buffer = vec![0u8; 1 << 20];
    let mut copied = 0_u64;
    loop {
        let read = entry
            .read(&mut buffer)
            .map_err(|error| format!("{label} could not be read: {error}"))?;
        if read == 0 {
            return Ok(());
        }
        copied = copied.saturating_add(read as u64);
        if copied > MAX_PACKAGE_ENTRY_BYTES {
            return Err(format!(
                "{label} '{package_path}' exceeds the {MAX_PACKAGE_ENTRY_BYTES} byte limit."
            ));
        }
        destination
            .write_all(&buffer[..read])
            .map_err(|error| format!("{label} staging file could not be written: {error}"))?;
    }
}

fn install_staged_asset(staging_path: &Path, destination: &Path) -> Result<(), String> {
    fs::rename(staging_path, destination)
        .map_err(|error| format!("Imported asset could not be installed: {error}"))
}

fn resolve_packaged_path(
    package_root: &Path,
    package_path: &str,
) -> Result<std::path::PathBuf, String> {
    let relative = Path::new(package_path);
    if relative.is_absolute()
        || relative.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err("Project package path is not a safe relative path.".into());
    }
    Ok(package_root.join(relative))
}

fn files_equal(left: &Path, right: &Path) -> Result<bool, String> {
    files_equal_with_label(left, right, "Asset")
}

fn files_equal_with_label(left: &Path, right: &Path, label: &str) -> Result<bool, String> {
    let left_size = fs::metadata(left)
        .map_err(|error| format!("{label} file could not be compared: {error}"))?
        .len();
    let right_size = fs::metadata(right)
        .map_err(|error| format!("{label} file could not be compared: {error}"))?
        .len();
    if left_size != right_size {
        return Ok(false);
    }
    Ok(file_digest(left, label)? == file_digest(right, label)?)
}

fn file_digest(path: &Path, label: &str) -> Result<[u8; 32], String> {
    let mut file = fs::File::open(path)
        .map_err(|error| format!("{label} file could not be compared: {error}"))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 16];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("{label} file could not be compared: {error}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().into())
}

fn referenced_asset_kind(session: &CreativeSession, asset_id: &AssetId) -> AssetKind {
    let mut kind = AssetKind::Audio;
    session
        .arrangement
        .visit_asset_references(|_, referenced, referenced_kind| {
            if referenced == asset_id {
                kind = referenced_kind;
            }
        });
    kind
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_db(path: &Path) -> LibraryDb {
        LibraryDb::open(path).unwrap()
    }

    fn export(
        data_root: &Path,
        session: &CreativeSession,
        work: &WorkState,
        exported_at_ms: u64,
        output: &Path,
    ) -> Result<ProjectExport, String> {
        super::export(&open_db(data_root), session, work, exported_at_ms, output)
    }

    fn import(data_root: &Path, path: &Path) -> Result<(CreativeSession, WorkState), String> {
        super::import(&open_db(data_root), path)
    }

    mod asset {
        use super::*;

        pub(super) fn register(
            data_root: &Path,
            kind: AssetKind,
            name: &str,
            content_location: &str,
            provenance: Option<riffra_core::Provenance>,
        ) -> Result<AssetId, String> {
            crate::asset::register(
                &open_db(data_root),
                kind,
                name,
                content_location,
                provenance,
            )
        }

        pub(super) fn register_with_id(
            data_root: &Path,
            id: &AssetId,
            kind: AssetKind,
            name: &str,
            content_location: &str,
            provenance: Option<riffra_core::Provenance>,
        ) -> Result<(), String> {
            crate::asset::register_with_id(
                &open_db(data_root),
                id,
                kind,
                name,
                content_location,
                provenance,
            )
        }

        pub(super) fn load(
            data_root: &Path,
            id: &AssetId,
        ) -> Result<Option<riffra_core::Asset>, String> {
            crate::asset::load(&open_db(data_root), id)
        }

        pub(super) fn resolve_content_location(
            data_root: &Path,
            id: &AssetId,
        ) -> Result<Option<String>, String> {
            crate::asset::resolve_content_location(&open_db(data_root), id)
        }

        pub(super) fn validate_new_references(
            data_root: &Path,
            previous: &CreativeSession,
            candidate: &CreativeSession,
        ) -> Result<(), String> {
            crate::asset::validate_new_references(&open_db(data_root), previous, candidate)
        }
    }

    use crate::midi_file::parse_smf;
    use crate::test_support::{clip_id, device_id, track_id};
    use riffra_core::now_ms;
    use riffra_core::{AssetId, AssetKind, TrackInstrument, mint_asset_id};
    use riffra_core::{AudioClip, CreativeSession, MidiClip, TimelineTick, Track};

    fn register(root: &Path, name: &str, content: &[u8]) -> AssetId {
        let path = root.join(name);
        fs::create_dir_all(root).unwrap();
        fs::write(&path, content).unwrap();
        asset::register(root, AssetKind::Audio, name, &path.to_string_lossy(), None).unwrap()
    }

    fn session_with_clip(root: &Path, asset_id: AssetId) -> CreativeSession {
        let mut session = CreativeSession::new(now_ms());
        session.project_name = Some("Clean Session".into());
        session
            .arrangement
            .tracks
            .push(Track::audio(track_id("main"), "Main".into()));
        session.arrangement.audio_clips.push(AudioClip::full_source(
            clip_id("clip:1"),
            "take".into(),
            track_id("main"),
            asset_id,
            TimelineTick(0),
            48_000,
            4_800,
        ));
        let _ = root;
        session
    }

    fn session_with_midi_clip(asset_id: AssetId) -> CreativeSession {
        let mut session = CreativeSession::new(now_ms());
        session.project_name = Some("MIDI Session".into());
        session.arrangement.tracks.push(Track::instrument(
            track_id("instrument"),
            "Instrument".into(),
        ));
        session.arrangement.midi_clips.push(MidiClip {
            instrument_control_events: Vec::new(),
            id: clip_id("midi-clip:1"),
            name: "bass".into(),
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
        session
    }

    fn export_session(
        data_root: &Path,
        session: &CreativeSession,
        exported_at_ms: u64,
        output: &Path,
    ) -> Result<ProjectExport, String> {
        export(
            data_root,
            session,
            &WorkState::for_song(session),
            exported_at_ms,
            output,
        )
    }

    fn import_session(data_root: &Path, path: &Path) -> Result<CreativeSession, String> {
        import(data_root, path).map(|(session, _)| session)
    }

    fn package_path(root: &Path, name: &str) -> std::path::PathBuf {
        root.join(name)
    }

    fn read_manifest(path: &Path) -> serde_json::Value {
        let file = fs::File::open(path).unwrap();
        let mut archive = ZipArchive::new(file).unwrap();
        let mut payload = Vec::new();
        archive
            .by_name("project.json")
            .unwrap()
            .read_to_end(&mut payload)
            .unwrap();
        serde_json::from_slice(&payload).unwrap()
    }

    fn write_manifest_package(
        path: &Path,
        manifest: &serde_json::Value,
        session: &CreativeSession,
    ) {
        let file = fs::File::create(path).unwrap();
        let mut archive = ZipWriter::new(file);
        archive
            .start_file("project.json", SimpleFileOptions::default())
            .unwrap();
        archive
            .write_all(&serde_json::to_vec(manifest).unwrap())
            .unwrap();
        archive
            .start_file(SESSION_ENTRY, SimpleFileOptions::default())
            .unwrap();
        archive
            .write_all(&serialize_package_session(session, &WorkState::for_song(session)).unwrap())
            .unwrap();
        archive.finish().unwrap().sync_all().unwrap();
    }

    #[test]
    fn export_distinguishes_unregistered_assets_from_database_failures() {
        // Arrange
        let root = std::env::temp_dir().join(format!("riffra-project-db-error-{}", now_ms()));
        let session = session_with_midi_clip(riffra_core::mint_asset_id());
        let output = package_path(&root, "missing.riffra");

        // Act / Assert
        let exported = export_session(&root, &session, 42, &output).unwrap();
        let manifest = read_manifest(Path::new(&exported.path));
        assert_eq!(manifest["assets"][0]["state"], "missing");
        {
            let db = LibraryDb::open(&root).unwrap();
            let connection = db.lock().unwrap();
            connection.execute("DROP TABLE assets", []).unwrap();
            connection
                .execute("CREATE TABLE assets (id TEXT)", [])
                .unwrap();
        }
        assert!(export_session(&root, &session, 42, &output).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn exports_session_manifest_without_path_traversal() {
        let root = std::env::temp_dir().join(format!("riffra-project-{}", now_ms()));
        let session = CreativeSession::new(now_ms());
        let mut work = WorkState::for_song(&session);
        work.note = "packaged note".into();
        let output = package_path(&root, "roundtrip.riffra");
        let exported = export(&root, &session, &work, 42, &output).unwrap();
        let manifest = read_manifest(Path::new(&exported.path));
        assert_eq!(manifest["exportedAtMs"], 42);
        assert_eq!(exported.asset_count, 0);
        let (imported, imported_work) = import(&root, Path::new(&exported.path)).unwrap();
        assert_eq!(imported.session_id, session.session_id);
        assert_eq!(imported_work, work);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn export_drops_the_linked_score_file_and_keeps_its_body() {
        let root = std::env::temp_dir().join(format!("riffra-project-score-{}", now_ms()));
        fs::create_dir_all(&root).unwrap();
        let mut session = CreativeSession::new(now_ms());
        session.score_source = Some(riffra_core::ScoreSource {
            file_name: "score.yaml".into(),
            yaml: "meta: {title: Exported}".into(),
            path: Some("C:/music/song/score.yaml".into()),
            bindings: std::collections::BTreeMap::from([(
                "lead".into(),
                "C:/music/song/lead.json".into(),
            )]),
            production_inputs: Default::default(),
        });
        let output = package_path(&root, "score.riffra");

        let exported = export_session(&root, &session, 7, &output).unwrap();
        let restored = import_session(&root, Path::new(&exported.path)).unwrap();

        let source = restored.score_source.unwrap();
        assert_eq!(source.file_name, "score.yaml");
        assert_eq!(&*source.yaml, "meta: {title: Exported}");
        assert_eq!(source.path, None);
        assert!(source.bindings.is_empty());
        assert_eq!(
            session.score_source.unwrap().path.as_deref(),
            Some("C:/music/song/score.yaml")
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn import_rejects_a_packaged_asset_path_outside_the_project() {
        let root = std::env::temp_dir().join(format!("riffra-project-traversal-{}", now_ms()));
        fs::create_dir_all(&root).unwrap();
        let session = CreativeSession::new(now_ms());
        let manifest_path = package_path(&root, "traversal.riffra");
        let mut manifest = serde_json::json!({
            "exportedAtMs": 42,
            "assets": []
        });
        manifest["assets"] = serde_json::json!([{
            "assetId": mint_asset_id(),
            "name": "outside",
            "assetKind": "audio",
            "provenance": null,
            "packagePath": "../outside.wav",
            "state": "collected"
        }]);
        write_manifest_package(&manifest_path, &manifest, &session);

        let error = import_session(&root, &manifest_path).unwrap_err();
        assert!(error.contains("safe relative path"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn import_rejects_duplicate_and_unreferenced_manifest_assets() {
        // Arrange
        let root = std::env::temp_dir().join(format!("riffra-project-assets-{}", now_ms()));
        fs::create_dir_all(&root).unwrap();
        let session = CreativeSession::new(now_ms());
        let asset = serde_json::json!({
            "assetId": mint_asset_id(),
            "name": "outside",
            "assetKind": "audio",
            "provenance": null,
            "packagePath": "assets/outside.wav",
            "state": "collected"
        });
        let duplicate = package_path(&root, "duplicate.riffra");
        write_manifest_package(
            &duplicate,
            &serde_json::json!({
                "exportedAtMs": 42,
                "assets": [asset.clone(), asset.clone()]
            }),
            &session,
        );
        let unreferenced = package_path(&root, "unreferenced.riffra");
        write_manifest_package(
            &unreferenced,
            &serde_json::json!({
                "exportedAtMs": 42,
                "assets": [asset]
            }),
            &session,
        );

        // Act
        let duplicate_error = import_session(&root, &duplicate).unwrap_err();
        let unreferenced_error = import_session(&root, &unreferenced).unwrap_err();

        // Assert
        assert!(
            duplicate_error.contains("duplicate AssetId"),
            "{duplicate_error}"
        );
        assert!(
            unreferenced_error.contains("do not match the Assets referenced by the session"),
            "{unreferenced_error}"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn import_requires_the_required_manifest_fields() {
        let root = std::env::temp_dir().join(format!("riffra-project-manifest-{}", now_ms()));
        fs::create_dir_all(&root).unwrap();
        let session = CreativeSession::new(now_ms());
        let package = package_path(&root, "manifest.riffra");
        write_manifest_package(
            &package,
            &serde_json::json!({
                "exportedAtMs": 42
            }),
            &session,
        );
        let error = import_session(&root, &package).unwrap_err();
        assert!(error.contains("missing field `assets`"));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn export_import_preserves_clip_asset_reference_and_content() {
        let root = std::env::temp_dir().join(format!("riffra-project-roundtrip-{}", now_ms()));
        fs::create_dir_all(&root).unwrap();
        let content = (0..(2 * 1024 * 1024 + 17))
            .map(|index| (index % 251) as u8)
            .collect::<Vec<_>>();
        let asset_id = register(&root, "take.wav", &content);
        let session = session_with_clip(&root, asset_id.clone());
        let output = package_path(&root, "roundtrip.riffra");
        let exported = export_session(&root, &session, 7, &output).unwrap();
        assert_eq!(exported.asset_count, 1);
        let asset_fields = read_manifest(&output)["assets"][0]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            asset_fields,
            [
                "assetId",
                "assetKind",
                "name",
                "packagePath",
                "provenance",
                "state"
            ]
            .into_iter()
            .map(String::from)
            .collect()
        );

        let original_location = asset::resolve_content_location(&root, &asset_id)
            .unwrap()
            .unwrap();
        fs::remove_file(original_location).unwrap();

        // Restore content while retaining the canonical AssetId.
        let restored = import_session(&root, Path::new(&exported.path)).unwrap();
        assert_eq!(restored.arrangement.audio_clips[0].asset_id, asset_id);
        let location = asset::resolve_content_location(&root, &asset_id)
            .unwrap()
            .unwrap();
        assert_eq!(fs::read(&location).unwrap(), content);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn import_reuses_same_id_when_existing_content_matches() {
        let source_root =
            std::env::temp_dir().join(format!("riffra-project-reuse-source-{}", now_ms()));
        let target_root =
            std::env::temp_dir().join(format!("riffra-project-reuse-target-{}", now_ms()));
        fs::create_dir_all(&source_root).unwrap();
        fs::create_dir_all(&target_root).unwrap();
        let content = b"same production content";
        let source = source_root.join("take.wav");
        fs::write(&source, content).unwrap();
        let asset_id = asset::register(
            &source_root,
            AssetKind::Audio,
            "Take",
            &source.to_string_lossy(),
            None,
        )
        .unwrap();
        let package = source_root.join("reuse.riffra");
        export_session(
            &source_root,
            &session_with_clip(&source_root, asset_id.clone()),
            17,
            &package,
        )
        .unwrap();

        let existing = target_root.join("existing.wav");
        fs::write(&existing, content).unwrap();
        asset::register_with_id(
            &target_root,
            &asset_id,
            AssetKind::Audio,
            "Existing take",
            &existing.to_string_lossy(),
            None,
        )
        .unwrap();

        import_session(&target_root, &package).unwrap();
        let restored = asset::load(&target_root, &asset_id).unwrap().unwrap();
        assert_eq!(restored.content_location, existing.to_string_lossy());
        assert_eq!(fs::read(existing).unwrap(), content);

        let _ = fs::remove_dir_all(source_root);
        let _ = fs::remove_dir_all(target_root);
    }

    #[test]
    fn export_import_preserves_midi_extension_and_content_format() {
        let root = std::env::temp_dir().join(format!("riffra-project-midi-roundtrip-{}", now_ms()));
        fs::create_dir_all(&root).unwrap();
        let midi_bytes = {
            let track = [
                0x00, 0x90, 60, 100, 0x83, 0x60, 0x80, 60, 0x00, 0x00, 0xff, 0x2f, 0x00,
            ];
            let mut bytes = Vec::new();
            bytes.extend_from_slice(b"MThd");
            bytes.extend_from_slice(&[0, 0, 0, 6, 0, 0, 0, 1, 0x01, 0xe0]);
            bytes.extend_from_slice(b"MTrk");
            bytes.extend_from_slice(&(track.len() as u32).to_be_bytes());
            bytes.extend_from_slice(&track);
            bytes
        };
        let source = root.join("bass.mid");
        fs::write(&source, &midi_bytes).unwrap();
        let asset_id = asset::register(
            &root,
            AssetKind::Midi,
            "bass",
            &source.to_string_lossy(),
            None,
        )
        .unwrap();
        let session = session_with_midi_clip(asset_id.clone());
        let output = package_path(&root, "midi.riffra");
        let exported = export_session(&root, &session, 11, &output).unwrap();
        let manifest = read_manifest(Path::new(&exported.path));
        assert_eq!(manifest["assets"][0]["packagePath"], "assets/1-bass.mid");

        fs::remove_file(
            asset::resolve_content_location(&root, &asset_id)
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        let restored = import_session(&root, Path::new(&exported.path)).unwrap();
        assert_eq!(
            restored.arrangement.midi_clips[0].asset_id,
            Some(asset_id.clone())
        );

        let restored_asset = asset::load(&root, &asset_id).unwrap().unwrap();
        assert_eq!(restored_asset.kind, AssetKind::Midi);
        assert!(restored_asset.content_location.ends_with(".mid"));
        let restored_bytes = fs::read(&restored_asset.content_location).unwrap();
        assert_eq!(restored_bytes, midi_bytes);
        let (_, notes, events) = parse_smf(&restored_bytes, None).unwrap();
        assert_eq!(notes.len(), 1);
        assert!(events.is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn import_refuses_to_overwrite_same_id_with_different_content() {
        let root = std::env::temp_dir().join(format!("riffra-project-conflict-{}", now_ms()));
        fs::create_dir_all(&root).unwrap();
        let asset_id = register(&root, "take.wav", b"original");
        let session = session_with_clip(&root, asset_id.clone());
        let output = package_path(&root, "conflict.riffra");
        let exported = export_session(&root, &session, 9, &output).unwrap();

        // Replace the canonical content with different bytes under the same id.
        let location = asset::resolve_content_location(&root, &asset_id)
            .unwrap()
            .unwrap();
        fs::write(&location, b"different").unwrap();

        let result = import_session(&root, Path::new(&exported.path));
        assert!(
            result.is_err(),
            "conflicting content must not be overwritten"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn import_restores_missing_asset_metadata_without_source_content() {
        let source_root =
            std::env::temp_dir().join(format!("riffra-project-missing-source-{}", now_ms()));
        let target_root =
            std::env::temp_dir().join(format!("riffra-project-missing-target-{}", now_ms()));
        fs::create_dir_all(&source_root).unwrap();
        fs::create_dir_all(&target_root).unwrap();
        let source = source_root.join("take.wav");
        fs::write(&source, b"source").unwrap();
        let asset_id = asset::register(
            &source_root,
            AssetKind::Audio,
            "Original take",
            &source.to_string_lossy(),
            Some(riffra_core::Provenance::imported()),
        )
        .unwrap();
        let session = session_with_clip(&source_root, asset_id.clone());
        let package = source_root.join("missing.riffra");
        fs::remove_file(source).unwrap();
        export_session(&source_root, &session, 13, &package).unwrap();

        let imported = import_session(&target_root, &package).unwrap();
        assert_eq!(imported.arrangement.audio_clips[0].asset_id, asset_id);
        let restored = asset::load(&target_root, &asset_id).unwrap().unwrap();
        assert_eq!(restored.name, "Original take");
        assert!(
            !Path::new(&restored.content_location).exists(),
            "unexpected missing Asset file: {}",
            restored.content_location
        );
        asset::validate_new_references(&target_root, &CreativeSession::new(0), &imported).unwrap();

        let _ = fs::remove_dir_all(source_root);
        let _ = fs::remove_dir_all(target_root);
    }

    #[test]
    fn export_import_round_trips_user_instrument_snapshots() {
        let root = std::env::temp_dir().join(format!("riffra-project-instrument-{}", now_ms()));
        fs::create_dir_all(&root).unwrap();
        let snapshot_id = Uuid::now_v7().to_string();
        let instrument_id = format!("user:{}", Uuid::now_v7());
        let snapshot_root = root.join("project-instruments").join(&snapshot_id);
        fs::create_dir_all(snapshot_root.join("samples")).unwrap();
        fs::write(snapshot_root.join("definition.json"), r#"{"version":1}"#).unwrap();
        fs::write(snapshot_root.join("samples/attack.wav"), b"sample").unwrap();

        let mut session = CreativeSession::new(now_ms());
        let mut track = Track::instrument(track_id("instrument"), "Instrument".into());
        track.instrument = Some(
            TrackInstrument::user_snapshot(
                device_id("device:instrument"),
                "User Piano".into(),
                instrument_id,
                snapshot_id.clone(),
                r#"{"version":1}"#.into(),
            )
            .unwrap(),
        );
        session.arrangement.tracks.push(track);
        let package = root.join("snapshot.riffra");
        export_session(&root, &session, 42, &package).unwrap();

        let manifest = read_manifest(&package);
        assert_eq!(
            manifest["instrumentSnapshots"][0]["snapshotId"],
            snapshot_id
        );
        let file = fs::File::open(&package).unwrap();
        let mut archive = ZipArchive::new(file).unwrap();
        assert!(
            archive
                .by_name(&format!(
                    "instrument-snapshots/{snapshot_id}/definition.json"
                ))
                .is_ok()
        );
        assert!(
            archive
                .by_name(&format!(
                    "instrument-snapshots/{snapshot_id}/samples/attack.wav"
                ))
                .is_ok()
        );

        fs::remove_dir_all(&snapshot_root).unwrap();
        let imported = import_session(&root, &package).unwrap();
        assert_eq!(
            imported.arrangement.tracks[0]
                .instrument
                .as_ref()
                .unwrap()
                .user_snapshot_ids()
                .map(|(_, snapshot)| snapshot),
            Some(snapshot_id.as_str())
        );
        assert_eq!(
            fs::read(
                root.join("project-instruments")
                    .join(&snapshot_id)
                    .join("samples/attack.wav")
            )
            .unwrap(),
            b"sample"
        );

        fs::create_dir_all(
            root.join("project-instruments")
                .join(&snapshot_id)
                .join("unused"),
        )
        .unwrap();
        let imported_again = import_session(&root, &package).unwrap();
        assert_eq!(
            imported_again.arrangement.tracks[0]
                .instrument
                .as_ref()
                .unwrap()
                .user_snapshot_ids()
                .map(|(_, snapshot)| snapshot),
            Some(snapshot_id.as_str())
        );

        fs::write(
            root.join("project-instruments")
                .join(&snapshot_id)
                .join("samples/attack.wav"),
            b"changed",
        )
        .unwrap();
        let error = import_session(&root, &package).unwrap_err();
        assert!(error.contains("already exists with different content"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn import_rejects_snapshot_references_missing_from_the_package() {
        let root =
            std::env::temp_dir().join(format!("riffra-project-snapshot-reference-{}", now_ms()));
        fs::create_dir_all(&root).unwrap();
        let snapshot_id = Uuid::now_v7().to_string();
        let mut session = CreativeSession::new(now_ms());
        let mut track = Track::instrument(track_id("instrument"), "Instrument".into());
        track.instrument = Some(
            TrackInstrument::user_snapshot(
                device_id("device:instrument"),
                "User Piano".into(),
                format!("user:{}", Uuid::now_v7()),
                snapshot_id,
                r#"{"version":1}"#.into(),
            )
            .unwrap(),
        );
        session.arrangement.tracks.push(track);
        let package = root.join("missing-snapshot.riffra");
        write_manifest_package(
            &package,
            &serde_json::json!({
                "exportedAtMs": 42,
                "assets": [],
                "instrumentSnapshots": []
            }),
            &session,
        );

        let error = import_session(&root, &package).unwrap_err();
        assert!(error.contains("do not match the snapshots referenced by the session"));
        let _ = fs::remove_dir_all(root);
    }
    #[test]
    fn export_and_import_include_take_only_assets() {
        use riffra_core::{
            RecordingPassRecord, RecordingSessionRecord, RecordingSessionTrackSlot,
            RecordingTakeRecord, TakeAudioSource,
        };
        let source_root =
            std::env::temp_dir().join(format!("riffra-project-take-source-{}", now_ms()));
        let target_root =
            std::env::temp_dir().join(format!("riffra-project-take-target-{}", now_ms()));
        fs::create_dir_all(&source_root).unwrap();
        fs::create_dir_all(&target_root).unwrap();
        let content = b"take-only production content";
        let take_path = source_root.join("take-only.wav");
        fs::write(&take_path, content).unwrap();
        let asset_id = asset::register(
            &source_root,
            AssetKind::Audio,
            "Take Only",
            &take_path.to_string_lossy(),
            None,
        )
        .unwrap();
        let mut session = CreativeSession::new(now_ms());
        let audio_track_id = track_id("main");
        session
            .arrangement
            .tracks
            .push(Track::audio(audio_track_id.clone(), "Main".into()));
        let take_id: riffra_core::TakeId = "take:1".try_into().unwrap();
        let recording_id: riffra_core::RecordingSessionId = "recording:1".try_into().unwrap();
        let clip = AudioClip {
            recording_take_id: Some(take_id.clone()),
            ..AudioClip::full_source(
                clip_id("clip:1"),
                "Take".into(),
                audio_track_id.clone(),
                asset_id.clone(),
                TimelineTick(0),
                48_000,
                4_800,
            )
        };
        session.arrangement.audio_clips.push(clip.clone());
        session
            .arrangement
            .recording_sessions
            .push(RecordingSessionRecord {
                id: recording_id.clone(),
                start_tick: TimelineTick(0),
                track_slots: vec![RecordingSessionTrackSlot {
                    track_id: audio_track_id.clone(),
                    active_take_id: take_id.clone(),
                    timeline_clip_id: clip.id.clone(),
                }],
                pass_ids: vec!["pass:1".into()],
            });
        session
            .arrangement
            .recording_passes
            .push(RecordingPassRecord {
                id: "pass:1".into(),
                session_id: recording_id.clone(),
                ordinal: 1,
                start_tick: TimelineTick(0),
                duration_ticks: 960,
                partial_start: false,
                partial_end: false,
                track_take_ids: vec![take_id.clone()],
            });
        session.arrangement.takes.push(RecordingTakeRecord {
            id: take_id,
            session_id: recording_id,
            pass_id: "pass:1".into(),
            track_id: audio_track_id,
            start_tick: TimelineTick(0),
            duration_ticks: 960,
            source_start_sample: 0,
            source_end_sample: 4_800,
            raw_audio: Some(TakeAudioSource {
                asset_id: asset_id.clone(),
                source_start_sample: 0,
                source_end_sample: 4_800,
                tail_end_sample: 4_800,
                sample_rate: 48_000,
            }),
            processed_audio: None,
            midi_asset_id: None,
        });
        let package = source_root.join("take-only.riffra");

        let exported = export_session(&source_root, &session, 19, &package).unwrap();
        let manifest = read_manifest(Path::new(&exported.path));
        assert_eq!(manifest["assets"].as_array().unwrap().len(), 1);
        assert_eq!(manifest["assets"][0]["assetId"], asset_id.as_str());

        let imported = import_session(&target_root, Path::new(&exported.path)).unwrap();
        assert_eq!(imported.arrangement.takes.len(), 1);
        let restored = asset::load(&target_root, &asset_id).unwrap().unwrap();
        assert_eq!(fs::read(&restored.content_location).unwrap(), content);
        let _ = fs::remove_dir_all(source_root);
        let _ = fs::remove_dir_all(target_root);
    }
}
