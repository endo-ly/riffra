use riffra_api::output::{
    AudioMeasurements, RenderDeleteResult, RenderExportResult, RenderFileStatus,
    RenderHistoryEntry, RenderKind,
};
use riffra_api::params::{CaptureTarget, LevelSource};
use riffra_core::{AssetId, CreativeSession, TrackId};
use riffra_host::LibraryDb;
use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
};

/// File name of the manifest that describes a Render beside its WAVs.
pub(super) const MANIFEST: &str = "render.json";

/// The files a managed Render owns, read from its `render.json`.
///
/// Only the ownership facts are part of the stored contract. Measurements are
/// kept as raw JSON because they follow the measurement schema of the Riffra
/// that wrote them; a Render stays listable, exportable, and deletable when
/// that schema has since changed.
enum StoredRender {
    Timeline(StoredTimeline),
    Stems(StoredStems),
    Capture(StoredCaptures),
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredCaptures {
    project_id: String,
    created_at_ms: Option<u64>,
    sample_rate: u32,
    frames: u64,
    captures: Vec<StoredCapture>,
    #[serde(default)]
    gain_reductions: Vec<StoredGainReduction>,
    #[serde(default)]
    musical_range: Option<StoredMusicalRange>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredMusicalRange {
    timebase: riffra_core::ProjectTimebase,
    start_tick: u64,
    end_tick: u64,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredCapture {
    target: serde_json::Value,
    name: String,
    asset_id: AssetId,
    path: String,
    #[serde(default)]
    measurements: Option<serde_json::Value>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredGainReduction {
    path: String,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredTimeline {
    asset_id: AssetId,
    path: String,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    created_at_ms: Option<u64>,
    track_id: Option<TrackId>,
    sample_rate: u32,
    duration_ms: u64,
    #[serde(default)]
    frames: Option<u64>,
    #[serde(default)]
    measurements: Option<serde_json::Value>,
    #[serde(default)]
    range_kind: Option<String>,
    #[serde(default)]
    section_name: Option<String>,
    #[serde(default)]
    section_occurrence: Option<u32>,
    #[serde(default)]
    musical_range: Option<StoredMusicalRange>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredStems {
    project_id: String,
    #[serde(default)]
    created_at_ms: Option<u64>,
    sample_rate: u32,
    frames: u64,
    #[serde(default)]
    range_kind: Option<String>,
    #[serde(default)]
    section_name: Option<String>,
    #[serde(default)]
    section_occurrence: Option<u32>,
    stems: Vec<StoredStem>,
    #[serde(default)]
    musical_range: Option<StoredMusicalRange>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredStem {
    track_id: TrackId,
    track_name: String,
    asset_id: AssetId,
    path: String,
    #[serde(default)]
    measurements: Option<serde_json::Value>,
    /// Present only in stems saved with their Track mix state.
    #[serde(default)]
    gain_db: Option<f64>,
    #[serde(default)]
    output_bus_id: Option<String>,
}

fn read_render_manifest(path: &Path) -> Result<StoredRender, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("render manifest could not be inspected: {error}"))?;
    if !metadata.file_type().is_file() {
        return Err("render manifest is not a regular file".into());
    }
    let bytes =
        fs::read(path).map_err(|error| format!("render manifest could not be read: {error}"))?;
    let invalid = |error: serde_json::Error| format!("render manifest is invalid: {error}");
    let manifest: serde_json::Value = serde_json::from_slice(&bytes).map_err(invalid)?;
    if manifest.get("captures").is_some() {
        serde_json::from_value(manifest)
            .map(StoredRender::Capture)
            .map_err(invalid)
    } else if manifest.get("stems").is_some() {
        serde_json::from_value(manifest)
            .map(StoredRender::Stems)
            .map_err(invalid)
    } else {
        serde_json::from_value(manifest)
            .map(StoredRender::Timeline)
            .map_err(invalid)
    }
}

/// Decodes the measurements stored with each file of one Render.
///
/// # Errors
/// Returns a diagnostic when any stored measurement is absent or does not
/// match the current measurement schema.
fn stored_measurements(
    stored: Vec<Option<serde_json::Value>>,
) -> Result<Vec<AudioMeasurements>, String> {
    stored
        .into_iter()
        .map(|value| {
            let value = value.ok_or("render was saved without measurements")?;
            serde_json::from_value(value).map_err(|error| {
                format!("render measurements do not match the current measurement format: {error}")
            })
        })
        .collect()
}

/// Copies the completed files from a managed Render directory to a new location.
///
/// # Errors
/// Returns an error when the Render is invalid, the destination is unavailable,
/// or a destination file already exists.
pub(crate) fn export_render(
    data_root: &Path,
    render_id: &str,
    output_path: &str,
) -> Result<RenderExportResult, String> {
    let source_directory = managed_render_directory(data_root, render_id)?;
    let manifest_path = source_directory.join(MANIFEST);
    let (sources, source_path, destination) = match read_render_manifest(&manifest_path)? {
        StoredRender::Timeline(render) => {
            let destination = validate_output_file_path(output_path)?;
            let source = managed_file(&source_directory, &render.path)?;
            (
                vec![(source.clone(), destination.clone())],
                source,
                destination,
            )
        }
        StoredRender::Stems(render) => {
            let destination_directory = validate_output_directory(output_path)?;
            let files = render
                .stems
                .iter()
                .map(|stem| managed_file(&source_directory, &stem.path))
                .collect::<Result<Vec<_>, _>>()?;
            (
                external_copies(&source_directory, files, &destination_directory)?,
                source_directory,
                destination_directory,
            )
        }
        StoredRender::Capture(render) => {
            let destination_directory = validate_output_directory(output_path)?;
            let files = render
                .captures
                .iter()
                .map(|capture| &capture.path)
                .chain(
                    render
                        .gain_reductions
                        .iter()
                        .map(|reduction| &reduction.path),
                )
                .map(|path| managed_file(&source_directory, path))
                .collect::<Result<Vec<_>, _>>()?;
            (
                external_copies(&source_directory, files, &destination_directory)?,
                source_directory,
                destination_directory,
            )
        }
    };
    copy_files_no_clobber(&sources)?;
    Ok(RenderExportResult {
        render_id: render_id.to_owned(),
        source_path: source_path.to_string_lossy().into_owned(),
        output_path: destination.to_string_lossy().into_owned(),
        file_count: sources.len(),
    })
}

/// Resolves a file listed in a Render manifest and requires it to still exist.
fn managed_file(directory: &Path, stored_path: &str) -> Result<PathBuf, String> {
    let source = managed_render_file(directory, stored_path)?;
    if !source.is_file() {
        return Err(format!("render file is missing: {}", source.display()));
    }
    Ok(source)
}

pub(crate) fn resolve_measurement_sources(
    data_root: &Path,
    render_id: &str,
) -> Result<Vec<crate::analysis::MeasurementSource>, String> {
    let directory = managed_render_directory(data_root, render_id)?;
    let manifest = read_render_manifest(&directory.join(MANIFEST))?;
    match manifest {
        StoredRender::Timeline(render) => Ok(vec![crate::analysis::MeasurementSource {
            path: managed_render_file(&directory, &render.path)?,
            track_id: render.track_id,
            track_name: None,
        }]),
        StoredRender::Stems(render) => render
            .stems
            .into_iter()
            .map(|stem| {
                Ok(crate::analysis::MeasurementSource {
                    path: managed_render_file(&directory, &stem.path)?,
                    track_id: Some(stem.track_id),
                    track_name: Some(stem.track_name),
                })
            })
            .collect(),
        StoredRender::Capture(render) => render
            .captures
            .into_iter()
            .map(|capture| {
                Ok(crate::analysis::MeasurementSource {
                    path: managed_render_file(&directory, &capture.path)?,
                    track_id: match serde_json::from_value(capture.target)
                        .map_err(|error| format!("capture target is invalid: {error}"))?
                    {
                        CaptureTarget::Track { id } => Some(id),
                        CaptureTarget::TrackSource { .. }
                        | CaptureTarget::Bus { .. }
                        | CaptureTarget::Master
                        | CaptureTarget::EffectInput { .. }
                        | CaptureTarget::EffectOutput { .. } => None,
                    },
                    track_name: Some(capture.name),
                })
            })
            .collect(),
    }
}

/// The audio and mix state a stems Render offers to a remix.
pub(crate) struct RemixSource {
    pub(crate) start_tick: u64,
    pub(crate) end_tick: u64,
    pub(crate) range_kind: String,
    pub(crate) sample_rate: u32,
    pub(crate) frames: u64,
    pub(crate) stems: Vec<RemixStem>,
}

pub(crate) struct RemixStem {
    pub(crate) track_id: TrackId,
    pub(crate) asset_id: AssetId,
    pub(crate) output_bus_id: Option<String>,
}

/// Reads a stems Render for a remix.
///
/// # Errors
/// Returns an error when the Render is not a stems Render or was saved without the musical
/// range or the Track mix state that a remix needs.
pub(crate) fn resolve_remix_source(
    data_root: &Path,
    render_id: &str,
) -> Result<RemixSource, String> {
    let directory = managed_render_directory(data_root, render_id)?;
    let StoredRender::Stems(render) = read_render_manifest(&directory.join(MANIFEST))? else {
        return Err(format!("render {render_id} is not a stems render"));
    };
    let outdated = || {
        format!("render {render_id} was saved without what a remix needs; render the stems again")
    };
    let range = render.musical_range.ok_or_else(outdated)?;
    let stems = render
        .stems
        .into_iter()
        .map(|stem| {
            stem.gain_db.ok_or_else(outdated)?;
            Ok(RemixStem {
                track_id: stem.track_id,
                asset_id: stem.asset_id,
                output_bus_id: stem.output_bus_id,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(RemixSource {
        start_tick: range.start_tick,
        end_tick: range.end_tick,
        range_kind: render.range_kind.ok_or_else(outdated)?,
        sample_rate: render.sample_rate,
        frames: render.frames,
        stems,
    })
}

pub(crate) struct LevelsRender {
    pub(crate) timebase: riffra_core::ProjectTimebase,
    pub(crate) start_tick: u64,
    pub(crate) end_tick: u64,
    pub(crate) sample_rate: u32,
    pub(crate) frames: u64,
    pub(crate) sources: Vec<(LevelSource, PathBuf)>,
}

pub(crate) fn resolve_levels_render(
    data_root: &Path,
    render_id: &str,
) -> Result<LevelsRender, String> {
    let directory = managed_render_directory(data_root, render_id)?;
    let manifest = read_render_manifest(&directory.join(MANIFEST))?;
    let (range, sample_rate, frames, sources) = match manifest {
        StoredRender::Timeline(render) => (
            render.musical_range,
            render.sample_rate,
            render.frames,
            vec![(
                LevelSource::Mixdown {
                    rendered_track_id: render.track_id,
                },
                render.path,
            )],
        ),
        StoredRender::Stems(render) => (
            render.musical_range,
            render.sample_rate,
            Some(render.frames),
            render
                .stems
                .into_iter()
                .map(|stem| (LevelSource::Track { id: stem.track_id }, stem.path))
                .collect(),
        ),
        StoredRender::Capture(render) => {
            let sources = render
                .captures
                .into_iter()
                .map(|capture| {
                    let target: CaptureTarget = serde_json::from_value(capture.target)
                        .map_err(|error| format!("capture target is invalid: {error}"))?;
                    Ok((LevelSource::from(target), capture.path))
                })
                .collect::<Result<Vec<_>, String>>()?;
            (
                render.musical_range,
                render.sample_rate,
                Some(render.frames),
                sources,
            )
        }
    };
    let range =
        range.ok_or("render has no saved timebase; musical coordinates cannot be reconstructed")?;
    range
        .timebase
        .validate()
        .map_err(|error| format!("render timebase is invalid: {error}"))?;
    if range.end_tick <= range.start_tick || sample_rate == 0 || sources.is_empty() {
        return Err("render musical range or audio metadata is invalid".into());
    }
    let frames = frames.ok_or("render has no saved frame count")?;
    let mut identities = std::collections::HashSet::new();
    if sources.iter().any(|(source, _)| {
        let invalid = match source {
            LevelSource::Track { id } | LevelSource::TrackSource { id } => {
                id.as_str().trim().is_empty()
            }
            LevelSource::Bus { id } => id.trim().is_empty(),
            LevelSource::Mixdown { rendered_track_id } => rendered_track_id
                .as_ref()
                .is_some_and(|id| id.as_str().trim().is_empty()),
            LevelSource::EffectInput { device_id } | LevelSource::EffectOutput { device_id } => {
                device_id.as_str().trim().is_empty()
            }
            LevelSource::Master => false,
        };
        invalid || !identities.insert(source)
    }) {
        return Err("render contains invalid or duplicate source identities".into());
    }
    let sources = sources
        .into_iter()
        .map(|(source, path)| Ok((source, managed_render_file(&directory, &path)?)))
        .collect::<Result<Vec<_>, String>>()?;
    Ok(LevelsRender {
        timebase: range.timebase,
        start_tick: range.start_tick,
        end_tick: range.end_tick,
        sample_rate,
        frames,
        sources,
    })
}

pub(crate) fn list_renders(db: &LibraryDb) -> Result<Vec<RenderHistoryEntry>, String> {
    let data_root = db.data_root();
    let Some(root) = render_store_root(data_root)? else {
        return Ok(Vec::new());
    };
    let entries =
        fs::read_dir(&root).map_err(|error| format!("render store could not be read: {error}"))?;
    let mut renders = Vec::new();
    for entry in entries {
        let entry =
            entry.map_err(|error| format!("render store entry could not be read: {error}"))?;
        let file_type = entry
            .file_type()
            .map_err(|error| format!("render store entry type could not be read: {error}"))?;
        let render_id = entry.file_name().to_string_lossy().into_owned();
        if !render_id.starts_with("render-") {
            continue;
        }
        if file_type.is_symlink() {
            renders.push(damaged_render_history_entry(
                &render_id,
                "render directory cannot be a symbolic link",
            ));
            continue;
        }
        if !file_type.is_dir() {
            continue;
        }
        renders.push(read_render_history_entry(db, &entry.path(), &render_id));
    }
    renders.sort_by(|left, right| {
        right
            .created_at_ms
            .cmp(&left.created_at_ms)
            .then_with(|| right.render_id.cmp(&left.render_id))
    });
    Ok(renders)
}

fn damaged_render_history_entry(render_id: &str, diagnostic: &str) -> RenderHistoryEntry {
    RenderHistoryEntry {
        render_id: render_id.to_owned(),
        kind: RenderKind::Unknown,
        range_kind: None,
        section_name: None,
        section_occurrence: None,
        project_id: None,
        created_at_ms: render_timestamp(render_id),
        files: Vec::new(),
        file_count: 0,
        file_size_bytes: None,
        sample_rate: None,
        duration_ms: None,
        measurements: Vec::new(),
        diagnostics: vec![diagnostic.to_owned()],
    }
}

fn read_render_history_entry(
    db: &LibraryDb,
    directory: &Path,
    render_id: &str,
) -> RenderHistoryEntry {
    let manifest_path = directory.join(MANIFEST);
    let parse = read_render_manifest(&manifest_path);
    let mut entry = RenderHistoryEntry {
        render_id: render_id.to_owned(),
        kind: RenderKind::Unknown,
        range_kind: None,
        section_name: None,
        section_occurrence: None,
        project_id: None,
        created_at_ms: render_timestamp(render_id),
        files: Vec::new(),
        file_count: 0,
        file_size_bytes: None,
        sample_rate: None,
        duration_ms: None,
        measurements: Vec::new(),
        diagnostics: Vec::new(),
    };
    let manifest = match parse {
        Ok(manifest) => manifest,
        Err(error) => {
            entry.diagnostics.push(error);
            return entry;
        }
    };
    let (
        kind,
        range_kind,
        section_name,
        section_occurrence,
        project_id,
        created_at_ms,
        sample_rate,
        duration_ms,
        measurements,
        file_assets,
    ) = match manifest {
        StoredRender::Timeline(render) => (
            RenderKind::Timeline,
            render.range_kind,
            render.section_name,
            render.section_occurrence,
            render.project_id,
            render.created_at_ms,
            Some(render.sample_rate),
            Some(render.duration_ms),
            vec![render.measurements],
            vec![(render.path, render.asset_id)],
        ),
        StoredRender::Stems(render) => {
            let duration_ms = (render.sample_rate != 0).then(|| {
                (u128::from(render.frames) * 1_000 / u128::from(render.sample_rate))
                    .min(u128::from(u64::MAX)) as u64
            });
            let (measurements, file_assets): (Vec<_>, Vec<_>) = render
                .stems
                .into_iter()
                .map(|stem| (stem.measurements, (stem.path, stem.asset_id)))
                .unzip();
            (
                RenderKind::Stems,
                render.range_kind,
                render.section_name,
                render.section_occurrence,
                Some(render.project_id),
                render.created_at_ms,
                Some(render.sample_rate),
                duration_ms,
                measurements,
                file_assets,
            )
        }
        StoredRender::Capture(render) => {
            let duration_ms = (render.sample_rate != 0).then(|| {
                (u128::from(render.frames) * 1_000 / u128::from(render.sample_rate))
                    .min(u128::from(u64::MAX)) as u64
            });
            entry.diagnostics.extend(
                render
                    .gain_reductions
                    .iter()
                    .filter_map(|reduction| managed_file(directory, &reduction.path).err()),
            );
            let (measurements, file_assets): (Vec<_>, Vec<_>) = render
                .captures
                .into_iter()
                .map(|capture| (capture.measurements, (capture.path, capture.asset_id)))
                .unzip();
            (
                RenderKind::Capture,
                None,
                None,
                None,
                Some(render.project_id),
                render.created_at_ms,
                Some(render.sample_rate),
                duration_ms,
                measurements,
                file_assets,
            )
        }
    };
    entry.kind = kind;
    entry.range_kind = range_kind;
    entry.section_name = section_name;
    entry.section_occurrence = section_occurrence;
    entry.project_id = project_id;
    entry.created_at_ms = created_at_ms.or(entry.created_at_ms);
    entry.sample_rate = sample_rate;
    entry.duration_ms = duration_ms;
    match stored_measurements(measurements) {
        Ok(measurements) => entry.measurements = measurements,
        Err(diagnostic) => entry.diagnostics.push(diagnostic),
    }
    for (stored_path, asset_id) in file_assets {
        entry.files.push(render_file_status(
            db,
            directory,
            &stored_path,
            asset_id,
            &mut entry.diagnostics,
        ));
    }
    entry.file_count = entry.files.len();
    entry.file_size_bytes = entry.files.iter().try_fold(0_u64, |total, file| {
        total.checked_add(file.file_size_bytes?)
    });
    entry
}

fn render_file_status(
    db: &LibraryDb,
    directory: &Path,
    stored_path: &str,
    asset_id: AssetId,
    diagnostics: &mut Vec<String>,
) -> RenderFileStatus {
    let resolved = managed_render_file(directory, stored_path);
    if let Err(error) = &resolved {
        diagnostics.push(error.clone());
    }
    let path = resolved
        .as_ref()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| stored_path.to_owned());
    let file_exists = resolved.as_ref().is_ok_and(|path| path.is_file());
    let file_size_bytes = resolved
        .as_ref()
        .ok()
        .and_then(|path| fs::metadata(path).ok())
        .map(|metadata| metadata.len());
    let asset_registered = match riffra_host::load(db, &asset_id) {
        Ok(asset) => asset.is_some_and(|asset| {
            asset.kind == riffra_core::AssetKind::Audio && asset.content_location == stored_path
        }),
        Err(error) => {
            diagnostics.push(error);
            false
        }
    };
    if !asset_registered {
        diagnostics.push(format!(
            "Asset registration does not match render file {stored_path} ({asset_id})"
        ));
    }
    RenderFileStatus {
        path,
        asset_id: Some(asset_id),
        file_exists,
        asset_registered,
        file_size_bytes,
    }
}

fn render_timestamp(render_id: &str) -> Option<u64> {
    render_id
        .strip_prefix("render-")?
        .split_once('-')?
        .0
        .parse()
        .ok()
}

pub(crate) fn delete_render(
    db: &LibraryDb,
    project_store: &riffra_host::ProjectStore,
    active_project_id: &str,
    active_session: &CreativeSession,
    active_jobs: impl FnOnce(&str) -> Result<Vec<String>, String>,
    render_id: &str,
) -> Result<RenderDeleteResult, String> {
    let data_root = db.data_root();
    let active_jobs = active_jobs(render_id)?;
    if !active_jobs.is_empty() {
        return Err(format!(
            "render deletion is blocked by active jobs: {}",
            active_jobs.join(", ")
        ));
    }
    let _ = render_store_root(data_root)?;
    let directory = render_directory_path(data_root, render_id)?;
    if let Some(result) = finish_interrupted_render_deletion(db, render_id)? {
        return Ok(result);
    }
    if !directory.is_dir() {
        return Err(format!("render is not registered: {render_id}"));
    }
    let manifest_path = directory.join(MANIFEST);
    let manifest = read_render_manifest(&manifest_path)?;
    let OwnedFiles {
        assets: file_assets,
        data,
    } = manifest_files(manifest);
    let files = verify_owned_render_directory(db, &directory, &manifest_path, &file_assets, &data)?;
    let asset_ids = file_assets
        .iter()
        .map(|(id, _)| id.clone())
        .collect::<Vec<_>>();
    if asset_ids
        .iter()
        .map(AssetId::as_str)
        .collect::<BTreeSet<_>>()
        .len()
        != asset_ids.len()
    {
        return Err("render manifest contains a duplicate Asset ID".into());
    }
    let asset_set = asset_ids
        .iter()
        .map(|id| id.as_str())
        .collect::<BTreeSet<_>>();
    if let Some(reference) = session_asset_reference(active_session, &asset_set) {
        return Err(format!(
            "render deletion is blocked by current project {active_project_id} {reference}"
        ));
    }
    let projects = project_store
        .list()
        .map_err(|error| format!("project references could not be inspected: {error}"))?;
    for project in projects {
        if project.project_id == active_project_id {
            continue;
        }
        if let Some(error) = project.error {
            return Err(format!(
                "render deletion is unsafe because project {} cannot be checked: {error}",
                project.project_id
            ));
        }
        let store = project_store
            .project_files(&project.project_id)
            .map_err(|error| {
                format!(
                    "project {} could not be opened: {error}",
                    project.project_id
                )
            })?;
        let head = store.head_session().map_err(|error| {
            format!(
                "render deletion is unsafe because the current revision of project {} cannot be checked: {error}",
                project.project_id
            )
        })?;
        if let Some(reference) = session_asset_reference(&head, &asset_set) {
            return Err(format!(
                "render deletion is blocked by project {} {reference}",
                project.project_id
            ));
        }
    }
    for (reference, asset_id) in riffra_host::recording::referenced_asset_ids(db)? {
        if asset_set.contains(asset_id.as_str()) {
            return Err(format!(
                "render deletion is blocked by {reference} ({asset_id})"
            ));
        }
    }
    if let Some((dependent, source)) = riffra_host::render_asset_dependents(db, &asset_ids)?
        .into_iter()
        .next()
    {
        return Err(format!(
            "render deletion is blocked by Asset {dependent}, which depends on {source}"
        ));
    }
    let render_root = directory
        .parent()
        .expect("managed render directory has a parent");
    let nonce = riffra_core::new_instance_id();
    let tombstone = render_root.join(format!(".deleting-{render_id}-{nonce}"));
    let marker_path = render_root.join(format!(".deleting-{render_id}-{nonce}.json"));
    let marker = RenderDeletionMarker {
        render_id: render_id.to_owned(),
        asset_ids,
        deleted_file_count: files.len(),
    };
    write_deletion_marker(&marker_path, &marker)?;
    fs::rename(&directory, &tombstone).map_err(|error| {
        let _ = fs::remove_file(&marker_path);
        format!("render directory could not be moved to its deletion area: {error}")
    })?;
    if let Err(error) = riffra_host::remove_render_assets(db, &file_assets) {
        return match fs::rename(&tombstone, &directory) {
            Ok(()) => {
                let _ = fs::remove_file(&marker_path);
                Err(error)
            }
            Err(restore_error) => Err(format!(
                "{error}; render files remain at {} and could not be restored to {}: {restore_error}",
                tombstone.display(),
                directory.display()
            )),
        };
    }
    fs::remove_dir_all(&tombstone).map_err(|error| {
        format!(
            "render Assets were removed, but render files remain at {} for retry: {error}",
            tombstone.display()
        )
    })?;
    fs::remove_file(&marker_path).map_err(|error| {
        format!(
            "render files and Assets were removed, but deletion marker remains at {}: {error}",
            marker_path.display()
        )
    })?;
    Ok(RenderDeleteResult {
        render_id: render_id.to_owned(),
        deleted_file_count: files.len(),
    })
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RenderDeletionMarker {
    pub(super) render_id: String,
    pub(super) asset_ids: Vec<AssetId>,
    pub(super) deleted_file_count: usize,
}

fn render_directory_path(data_root: &Path, render_id: &str) -> Result<PathBuf, String> {
    let relative = Path::new(render_id);
    if relative.components().count() != 1
        || relative.file_name().is_none_or(|name| name != render_id)
        || !render_id.starts_with("render-")
    {
        return Err("render id must be a managed render directory name".into());
    }
    Ok(data_root.join("renders").join(relative))
}

fn render_store_root(data_root: &Path) -> Result<Option<PathBuf>, String> {
    let root = data_root.join("renders");
    match fs::symlink_metadata(&root) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err("render store cannot be a symbolic link".into())
        }
        Ok(metadata) if metadata.is_dir() => Ok(Some(root)),
        Ok(_) => Err("render store is not a directory".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("render store could not be inspected: {error}")),
    }
}

/// Files a Render manifest lists beside itself.
struct OwnedFiles {
    /// WAVs and the Asset registered for each.
    assets: Vec<(AssetId, String)>,
    /// Files without an Asset registration.
    data: Vec<String>,
}

fn manifest_files(manifest: StoredRender) -> OwnedFiles {
    match manifest {
        StoredRender::Timeline(render) => OwnedFiles {
            assets: vec![(render.asset_id, render.path)],
            data: Vec::new(),
        },
        StoredRender::Stems(render) => OwnedFiles {
            assets: render
                .stems
                .into_iter()
                .map(|stem| (stem.asset_id, stem.path))
                .collect(),
            data: Vec::new(),
        },
        StoredRender::Capture(render) => OwnedFiles {
            assets: render
                .captures
                .into_iter()
                .map(|capture| (capture.asset_id, capture.path))
                .collect(),
            data: render
                .gain_reductions
                .into_iter()
                .map(|reduction| reduction.path)
                .collect(),
        },
    }
}

fn verify_owned_render_directory(
    db: &LibraryDb,
    directory: &Path,
    manifest_path: &Path,
    file_assets: &[(AssetId, String)],
    data: &[String],
) -> Result<Vec<PathBuf>, String> {
    if fs::symlink_metadata(directory)
        .map_err(|error| format!("render directory could not be inspected: {error}"))?
        .file_type()
        .is_symlink()
    {
        return Err("render directory cannot be a symbolic link".into());
    }
    let render_root = directory
        .parent()
        .ok_or_else(|| "managed render directory has no parent".to_string())?
        .canonicalize()
        .map_err(|error| format!("render store could not be resolved: {error}"))?;
    let canonical_directory = directory
        .canonicalize()
        .map_err(|error| format!("render directory could not be resolved: {error}"))?;
    if canonical_directory.parent() != Some(render_root.as_path()) {
        return Err("render directory is outside the managed Render store".into());
    }
    let mut expected = BTreeSet::new();
    expected.insert(
        manifest_path
            .canonicalize()
            .map_err(|error| format!("render manifest could not be resolved: {error}"))?,
    );
    let mut files = Vec::with_capacity(file_assets.len() + data.len() + 1);
    for (id, stored_path) in file_assets {
        let path = managed_file(directory, stored_path)?;
        let asset = riffra_host::load(db, id)?
            .ok_or_else(|| format!("render Asset is not registered: {id}"))?;
        if asset.kind != riffra_core::AssetKind::Audio || asset.content_location != *stored_path {
            return Err(format!(
                "render Asset {id} does not match {}",
                path.display()
            ));
        }
        expected.insert(path.clone());
        files.push(path);
    }
    for stored_path in data {
        let path = managed_file(directory, stored_path)?;
        expected.insert(path.clone());
        files.push(path);
    }
    let locations = file_assets
        .iter()
        .map(|(_, path)| path.clone())
        .collect::<Vec<_>>();
    let owners = riffra_host::render_asset_location_owners(db, &locations)?;
    if owners.len() != file_assets.len()
        || owners.iter().any(|(id, path)| {
            !file_assets
                .iter()
                .any(|(expected_id, expected_path)| expected_id == id && expected_path == path)
        })
    {
        return Err("render files have Asset registrations outside their manifest".into());
    }
    for entry in fs::read_dir(directory)
        .map_err(|error| format!("render directory could not be inspected: {error}"))?
    {
        let entry =
            entry.map_err(|error| format!("render file could not be inspected: {error}"))?;
        let file_type = entry
            .file_type()
            .map_err(|error| format!("render file type could not be inspected: {error}"))?;
        if file_type.is_symlink() || !file_type.is_file() {
            return Err(format!(
                "render directory contains an unmanaged entry: {}",
                entry.path().display()
            ));
        }
        let path = entry
            .path()
            .canonicalize()
            .map_err(|error| format!("render file could not be resolved: {error}"))?;
        if !expected.remove(&path) {
            return Err(format!(
                "render directory contains an unmanaged file: {}",
                path.display()
            ));
        }
    }
    if !expected.is_empty() {
        return Err("render manifest does not match the files in its directory".into());
    }
    files.push(manifest_path.to_path_buf());
    Ok(files)
}

fn session_asset_reference(
    session: &CreativeSession,
    asset_ids: &BTreeSet<&str>,
) -> Option<String> {
    for clip in &session.arrangement.audio_clips {
        if asset_ids.contains(clip.asset_id.as_str()) {
            return Some(format!("audio Clip {} references a Render Asset", clip.id));
        }
    }
    for clip in &session.arrangement.midi_clips {
        if clip
            .asset_id
            .as_ref()
            .is_some_and(|id| asset_ids.contains(id.as_str()))
        {
            return Some(format!("MIDI Clip {} references a Render Asset", clip.id));
        }
    }
    for take in &session.arrangement.takes {
        for (label, id) in [
            (
                "raw audio",
                take.raw_audio.as_ref().map(|source| &source.asset_id),
            ),
            (
                "processed audio",
                take.processed_audio.as_ref().map(|source| &source.asset_id),
            ),
            ("MIDI", take.midi_asset_id.as_ref()),
        ] {
            if id.is_some_and(|id| asset_ids.contains(id.as_str())) {
                return Some(format!(
                    "recording Take {} {label} references a Render Asset",
                    take.id
                ));
            }
        }
    }
    None
}

pub(super) fn write_deletion_marker(
    path: &Path,
    marker: &RenderDeletionMarker,
) -> Result<(), String> {
    let payload = serde_json::to_vec(marker)
        .map_err(|error| format!("render deletion marker could not be encoded: {error}"))?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| format!("render deletion marker could not be created: {error}"))?;
    use std::io::Write;
    if let Err(error) = file.write_all(&payload).and_then(|()| file.sync_all()) {
        let _ = fs::remove_file(path);
        return Err(format!(
            "render deletion marker could not be saved: {error}"
        ));
    }
    Ok(())
}

fn finish_interrupted_render_deletion(
    db: &LibraryDb,
    render_id: &str,
) -> Result<Option<RenderDeleteResult>, String> {
    let data_root = db.data_root();
    let render_root = data_root.join("renders");
    if !render_root.is_dir() {
        return Ok(None);
    }
    let prefix = format!(".deleting-{render_id}-");
    let mut markers = Vec::new();
    for entry in fs::read_dir(&render_root)
        .map_err(|error| format!("render deletion areas could not be read: {error}"))?
    {
        let entry =
            entry.map_err(|error| format!("render deletion entry could not be read: {error}"))?;
        let path = entry.path();
        if path.file_name().is_some_and(|name| {
            name.to_string_lossy().starts_with(&prefix)
                && path
                    .extension()
                    .is_some_and(|extension| extension == "json")
        }) {
            markers.push(path);
        }
    }
    markers.sort();
    if markers.is_empty() {
        return Ok(None);
    }
    let original = render_root.join(render_id);
    let mut deleted_file_count = 0;
    for marker_path in markers {
        let marker: RenderDeletionMarker = serde_json::from_slice(
            &fs::read(&marker_path)
                .map_err(|error| format!("render deletion marker could not be read: {error}"))?,
        )
        .map_err(|error| format!("render deletion marker is invalid: {error}"))?;
        if marker.render_id != render_id || marker.asset_ids.is_empty() {
            return Err(format!("render deletion marker does not match {render_id}"));
        }
        let tombstone_name = marker_path
            .file_stem()
            .ok_or_else(|| "render deletion marker has no file name".to_string())?;
        let tombstone = render_root.join(tombstone_name);
        let registered = riffra_host::registered_render_asset_count(db, &marker.asset_ids)?;
        if !tombstone.exists() && original.is_dir() && registered == marker.asset_ids.len() {
            fs::remove_file(&marker_path).map_err(|error| {
                format!("stale render deletion marker could not be removed: {error}")
            })?;
            continue;
        }
        if !tombstone.exists() && original.exists() {
            return Err(format!(
                "interrupted render deletion has inconsistent files and Asset registrations for {render_id}"
            ));
        }
        if tombstone.exists() && original.exists() {
            return Err(format!(
                "interrupted render deletion has both original and temporary directories for {render_id}"
            ));
        }
        if tombstone.is_dir() && registered == marker.asset_ids.len() {
            fs::rename(&tombstone, &original).map_err(|error| {
                format!("interrupted render deletion could not be restored: {error}")
            })?;
            fs::remove_file(&marker_path)
                .map_err(|error| format!("render deletion marker could not be removed: {error}"))?;
            return Err(format!(
                "interrupted render deletion was restored to {}; retry render delete",
                original.display()
            ));
        }
        if registered != 0 {
            return Err(format!(
                "interrupted render deletion has inconsistent Asset registrations for {render_id}"
            ));
        }
        if tombstone.exists() {
            if fs::symlink_metadata(&tombstone)
                .map_err(|error| format!("render deletion area could not be inspected: {error}"))?
                .file_type()
                .is_symlink()
                || !tombstone.is_dir()
            {
                return Err(format!(
                    "render deletion area is not a managed directory: {}",
                    tombstone.display()
                ));
            }
            fs::remove_dir_all(&tombstone).map_err(|error| {
                format!(
                    "render Asset registrations were removed, but files remain at {}: {error}",
                    tombstone.display()
                )
            })?;
            deleted_file_count = marker.deleted_file_count;
        } else if !original.exists() {
            deleted_file_count = marker.deleted_file_count;
        }
        fs::remove_file(&marker_path).map_err(|error| {
            format!(
                "render deletion marker could not be removed from {}: {error}",
                marker_path.display()
            )
        })?;
    }
    if deleted_file_count > 0 || !original.exists() {
        Ok(Some(RenderDeleteResult {
            render_id: render_id.to_owned(),
            deleted_file_count,
        }))
    } else {
        Ok(None)
    }
}

fn managed_render_directory(data_root: &Path, render_id: &str) -> Result<PathBuf, String> {
    let renders =
        render_store_root(data_root)?.ok_or_else(|| "render store does not exist".to_string())?;
    let relative = Path::new(render_id);
    if relative.components().count() != 1
        || relative.file_name().is_none_or(|name| name != render_id)
        || !render_id.starts_with("render-")
    {
        return Err("render id must be a managed render directory name".into());
    }
    let directory = renders.join(relative);
    if !directory.is_dir() {
        return Err(format!("render is not registered: {render_id}"));
    }
    if fs::symlink_metadata(&directory)
        .map_err(|error| format!("render directory could not be inspected: {error}"))?
        .file_type()
        .is_symlink()
    {
        return Err("render directory cannot be a symbolic link".into());
    }
    let canonical_root = renders
        .canonicalize()
        .map_err(|error| format!("render store could not be resolved: {error}"))?;
    let canonical_directory = directory
        .canonicalize()
        .map_err(|error| format!("render directory could not be resolved: {error}"))?;
    if canonical_directory.parent() != Some(canonical_root.as_path()) {
        return Err("render directory is outside the managed Render store".into());
    }
    Ok(directory)
}

fn managed_render_file(directory: &Path, stored_path: &str) -> Result<PathBuf, String> {
    let path = Path::new(stored_path);
    if !path.is_absolute() {
        return Err(format!(
            "render manifest contains a non-absolute path: {stored_path}"
        ));
    }
    let root = directory
        .canonicalize()
        .map_err(|error| format!("render directory could not be resolved: {error}"))?;
    let source = path
        .canonicalize()
        .map_err(|error| format!("render file could not be resolved: {error}"))?;
    if !source.starts_with(&root) {
        return Err(format!(
            "render manifest points outside its directory: {stored_path}"
        ));
    }
    Ok(source)
}

pub(super) fn validate_output_file_path(path: &str) -> Result<PathBuf, String> {
    let path = validate_output_path(Path::new(path))?;
    if path
        .extension()
        .is_none_or(|extension| !extension.eq_ignore_ascii_case("wav"))
    {
        return Err(format!(
            "render output path must have a .wav extension: {}",
            path.display()
        ));
    }
    ensure_output_absent(&path)?;
    Ok(path)
}

/// Fails before rendering when an external copy destination already exists.
pub(super) fn ensure_output_absent(path: &Path) -> Result<(), String> {
    if path.exists() {
        return Err(format!("render output already exists: {}", path.display()));
    }
    Ok(())
}

/// Resolves an external copy directory; missing directories are created when the copy runs.
pub(super) fn validate_output_directory(path: &str) -> Result<PathBuf, String> {
    let path = validate_output_path(Path::new(path))?;
    if path.exists() && !path.is_dir() {
        return Err(format!(
            "render output path is not a directory: {}",
            path.display()
        ));
    }
    Ok(path)
}

fn validate_output_path(path: &Path) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err(format!(
            "render output path must be absolute: {}",
            path.display()
        ));
    }
    let file_name = path
        .file_name()
        .filter(|name| !name.is_empty())
        .ok_or_else(|| format!("render output path has no file name: {}", path.display()))?;
    let parent = path
        .parent()
        .ok_or_else(|| format!("render output path has no parent: {}", path.display()))?;
    Ok(resolve_output_directory(parent)?.join(file_name))
}

/// Canonicalizes the deepest existing ancestor and appends the missing components.
fn resolve_output_directory(path: &Path) -> Result<PathBuf, String> {
    match path.canonicalize() {
        Ok(resolved) if resolved.is_dir() => Ok(resolved),
        Ok(_) => Err(format!(
            "render output parent is not a directory: {}",
            path.display()
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let name = path.file_name().ok_or_else(|| {
                format!("render output path has no file name: {}", path.display())
            })?;
            let parent = path
                .parent()
                .ok_or_else(|| format!("render output path has no parent: {}", path.display()))?;
            Ok(resolve_output_directory(parent)?.join(name))
        }
        Err(error) => Err(format!(
            "render output directory could not be resolved: {error}"
        )),
    }
}

/// Pairs the rendered files and the Render manifest with their copies in `external`.
pub(super) fn external_copies(
    directory: &Path,
    files: impl IntoIterator<Item = PathBuf>,
    external: &Path,
) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    files
        .into_iter()
        .chain([directory.join(MANIFEST)])
        .map(|source| {
            let name = source
                .file_name()
                .ok_or_else(|| format!("render file has no file name: {}", source.display()))?
                .to_os_string();
            Ok((source, external.join(name)))
        })
        .collect()
}

pub(super) fn copy_files_no_clobber(copies: &[(PathBuf, PathBuf)]) -> Result<(), String> {
    let mut created_files = Vec::with_capacity(copies.len());
    let result = (|| {
        for (source, destination) in copies {
            let parent = destination.parent().ok_or_else(|| {
                format!(
                    "render output path has no parent: {}",
                    destination.display()
                )
            })?;
            fs::create_dir_all(parent).map_err(|error| {
                format!(
                    "render output directory could not be created at {}: {error}",
                    parent.display()
                )
            })?;
            let mut source_file = fs::File::open(source).map_err(|error| {
                format!(
                    "render source could not be opened at {}: {error}",
                    source.display()
                )
            })?;
            let mut temporary = TemporaryRenderExport::create(parent).map_err(|error| {
                format!(
                    "render output could not be prepared in {}: {error}",
                    parent.display()
                )
            })?;
            io::copy(&mut source_file, temporary.file_mut()).map_err(|error| {
                format!(
                    "render output could not be copied to {}: {error}",
                    destination.display()
                )
            })?;
            temporary.file_mut().sync_all().map_err(|error| {
                format!(
                    "render output could not be flushed at {}: {error}",
                    destination.display()
                )
            })?;
            temporary.publish(destination).map_err(|error| {
                if error.kind() == io::ErrorKind::AlreadyExists {
                    format!("render output already exists: {}", destination.display())
                } else {
                    format!(
                        "render output could not be finalized at {}: {error}",
                        destination.display()
                    )
                }
            })?;
            created_files.push(destination.clone());
        }
        Ok(())
    })();
    if result.is_err() {
        for path in &created_files {
            if let Err(error) = fs::remove_file(path)
                && path.exists()
            {
                tracing::error!(%error, path = %path.display(), "render export cleanup failed");
            }
        }
    }
    result
}

struct TemporaryRenderExport {
    path: PathBuf,
    file: Option<fs::File>,
    published: bool,
}

impl TemporaryRenderExport {
    fn create(parent: &Path) -> io::Result<Self> {
        loop {
            let path = parent.join(format!(
                ".riffra-render-export-{}.tmp",
                uuid::Uuid::now_v7()
            ));
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(file) => {
                    return Ok(Self {
                        path,
                        file: Some(file),
                        published: false,
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
    }

    fn file_mut(&mut self) -> &mut fs::File {
        self.file.as_mut().expect("temporary export file is open")
    }

    fn publish(mut self, destination: &Path) -> io::Result<()> {
        drop(self.file.take());
        riffra_host::rename_without_replace(&self.path, destination)?;
        self.published = true;
        Ok(())
    }
}

impl Drop for TemporaryRenderExport {
    fn drop(&mut self) {
        if !self.published
            && let Err(error) = fs::remove_file(&self.path)
            && error.kind() != io::ErrorKind::NotFound
        {
            tracing::error!(%error, path = %self.path.display(), "render export temporary file cleanup failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::tests::{create_managed_render, session_with_clips, wav};

    #[test]
    fn render_history_lists_integrity_and_clean_removes_only_managed_files() {
        let root = std::env::temp_dir().join(format!(
            "riffra-render-clean-{}",
            riffra_core::new_instance_id()
        ));
        let output = root.join("exports").join("mix.wav");
        fs::create_dir_all(output.parent().unwrap()).unwrap();
        let render = create_managed_render(&root, &session_with_clips(), 31);
        let render_id = Path::new(&render.path)
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let manifest_path = Path::new(&render.path).parent().unwrap().join(MANIFEST);
        let original = fs::read(&manifest_path).unwrap();
        let dispatcher = crate::Dispatcher::open(
            root.clone(),
            crate::test_support::prepare_built_in_resource_root(&root),
            root.clone(),
        )
        .unwrap();
        drop(dispatcher);
        assert_eq!(fs::read(&manifest_path).unwrap(), original);
        let sources = resolve_measurement_sources(&root, &render_id).unwrap();
        assert_eq!(fs::read(&manifest_path).unwrap(), original);
        assert_eq!(
            sources[0].path,
            Path::new(&render.path).canonicalize().unwrap()
        );
        export_render(&root, &render_id, output.to_str().unwrap()).unwrap();

        let listed = list_renders(&LibraryDb::open(&root).unwrap()).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].render_id, render_id);
        assert_eq!(listed[0].kind, RenderKind::Timeline);
        assert_eq!(listed[0].created_at_ms, Some(31));
        assert_eq!(listed[0].file_count, 1);
        assert!(listed[0].file_size_bytes.unwrap() > 0);
        assert!(listed[0].files[0].file_exists);
        assert!(listed[0].files[0].asset_registered);
        assert!(listed[0].diagnostics.is_empty());
        assert_eq!(listed[0].measurements.len(), 1);

        let mut earlier_format: serde_json::Value = serde_json::from_slice(&original).unwrap();
        earlier_format["measurements"]
            .as_object_mut()
            .unwrap()
            .remove("sections");
        fs::write(&manifest_path, serde_json::to_vec(&earlier_format).unwrap()).unwrap();
        let listed = list_renders(&LibraryDb::open(&root).unwrap()).unwrap();
        assert_eq!(listed[0].kind, RenderKind::Timeline);
        assert!(listed[0].files[0].asset_registered);
        assert!(listed[0].measurements.is_empty());
        assert_eq!(listed[0].diagnostics.len(), 1);
        assert!(listed[0].diagnostics[0].contains("measurement format"));

        let jobs = crate::jobs::JobRegistry::default();
        let (analysis_id, _) = jobs.start_analysis_measure(Some(render_id.clone()));
        let _ = jobs.start_analysis_measure(None);
        let _ = jobs.start_analysis_measure(Some("render-unrelated".into()));
        let store = riffra_host::ProjectStore::new(LibraryDb::open(&root).unwrap());
        let project = store.initialize().unwrap();
        for phase in 0..3 {
            if phase == 1 {
                jobs.set_running(&analysis_id, "measuring");
            }
            if phase == 2 {
                jobs.cancel(&analysis_id).unwrap();
            }
            let error = delete_render(
                &LibraryDb::open(&root).unwrap(),
                &store,
                &project.project_id,
                &CreativeSession::new(1),
                |render_id| jobs.render_deletion_blockers(render_id),
                &render_id,
            )
            .unwrap_err();
            assert!(error.contains(&analysis_id));
            assert!(Path::new(&render.path).is_file());
        }
        jobs.mark_cancelled(&analysis_id);
        let malformed_directory = root.join("renders").join("render-32-damaged");
        fs::create_dir(&malformed_directory).unwrap();
        fs::write(malformed_directory.join(MANIFEST), b"not a render manifest").unwrap();
        let listed = list_renders(&LibraryDb::open(&root).unwrap()).unwrap();
        let damaged = listed
            .iter()
            .find(|item| item.render_id == "render-32-damaged")
            .unwrap();
        assert_eq!(damaged.kind, RenderKind::Unknown);
        assert_eq!(damaged.created_at_ms, Some(32));
        assert_eq!(damaged.diagnostics.len(), 1);
        assert_eq!(
            fs::read(malformed_directory.join(MANIFEST)).unwrap(),
            b"not a render manifest"
        );

        fs::remove_dir_all(malformed_directory).unwrap();

        drop(project);
        drop(store);
        let deletion_project = riffra_host::ProjectStore::new(LibraryDb::open(&root).unwrap())
            .initialize()
            .unwrap();
        let deleted = delete_render(
            &LibraryDb::open(&root).unwrap(),
            &riffra_host::ProjectStore::new(LibraryDb::open(&root).unwrap()),
            &deletion_project.project_id,
            &deletion_project.loaded.head,
            |render_id| jobs.render_deletion_blockers(render_id),
            &render_id,
        )
        .unwrap();
        assert_eq!(deleted.deleted_file_count, 2);
        assert!(!Path::new(&render.path).exists());
        assert!(output.is_file());
        assert!(
            riffra_host::load(&LibraryDb::open(&root).unwrap(), &render.asset_id)
                .unwrap()
                .is_none()
        );
        assert!(
            list_renders(&LibraryDb::open(&root).unwrap())
                .unwrap()
                .is_empty()
        );
        drop(deletion_project);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn render_clean_is_blocked_only_by_the_current_revision_of_each_project() {
        // Arrange
        let root = std::env::temp_dir().join(format!(
            "riffra-render-referenced-{}",
            riffra_core::new_instance_id()
        ));
        let render = create_managed_render(&root, &session_with_clips(), 41);
        let render_id = Path::new(&render.path)
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let store = riffra_host::ProjectStore::new(LibraryDb::open(&root).unwrap());
        let project = store.initialize().unwrap();
        let jobs = crate::jobs::JobRegistry::default();
        let mut referenced = session_with_clips();
        referenced
            .arrangement
            .tracks
            .push(riffra_core::Track::audio(
                "audio".try_into().unwrap(),
                "Audio".into(),
            ));
        referenced
            .arrangement
            .audio_clips
            .push(riffra_core::AudioClip::full_source(
                "clip:audio".try_into().unwrap(),
                "Audio Clip".into(),
                "audio".try_into().unwrap(),
                render.asset_id.clone(),
                riffra_core::TimelineTick(0),
                48_000,
                128,
            ));
        let active_jobs = crate::jobs::JobRegistry::default();
        let _ = active_jobs.start(riffra_api::output::JobKind::Render);
        let active_job_error = delete_render(
            &LibraryDb::open(&root).unwrap(),
            &store,
            &project.project_id,
            &CreativeSession::new(41),
            |render_id| active_jobs.render_deletion_blockers(render_id),
            &render_id,
        )
        .unwrap_err();
        assert!(active_job_error.contains("active jobs"));
        let current_error = delete_render(
            &LibraryDb::open(&root).unwrap(),
            &store,
            &project.project_id,
            &referenced,
            |render_id| jobs.render_deletion_blockers(render_id),
            &render_id,
        )
        .unwrap_err();
        assert!(current_error.contains("current project"));
        assert!(current_error.contains("Clip clip"));
        use riffra_core::ProjectStorage as _;
        let other = store
            .create_from_session(
                &referenced,
                &riffra_core::WorkState::for_song(&referenced),
                &riffra_core::CommitSource::new(riffra_core::Origin::Agent, "project.create"),
            )
            .unwrap();
        let other_error = delete_render(
            &LibraryDb::open(&root).unwrap(),
            &store,
            &project.project_id,
            &CreativeSession::new(42),
            |render_id| jobs.render_deletion_blockers(render_id),
            &render_id,
        )
        .unwrap_err();
        assert!(other_error.contains(&other.project_id));
        assert!(other_error.contains("Clip clip"));
        assert!(Path::new(&render.path).is_file());

        // Act: the other project moves on, so only its earlier revision refers to the render.
        let other_files = store.project_files(&other.project_id).unwrap();
        let emptied = CreativeSession::new(43);
        let mut index = other_files.load().unwrap().index;
        let next = riffra_core::RevisionMeta {
            number: index.next_number,
            ..index.head().clone()
        };
        other_files.write_revision(&next, &emptied).unwrap();
        index.entries.push(next);
        index.cursor += 1;
        index.next_number += 1;
        other_files.write_history(&index).unwrap();
        let deleted = delete_render(
            &LibraryDb::open(&root).unwrap(),
            &store,
            &project.project_id,
            &CreativeSession::new(42),
            |render_id| jobs.render_deletion_blockers(render_id),
            &render_id,
        );

        // Assert
        assert!(deleted.is_ok(), "{deleted:?}");
        assert!(!Path::new(&render.path).exists());
        drop(other_files);
        drop(project);
        drop(store);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn render_clean_rejects_recording_and_provenance_references() {
        let root = std::env::temp_dir().join(format!(
            "riffra-render-dependent-{}",
            riffra_core::new_instance_id()
        ));
        let render = create_managed_render(&root, &session_with_clips(), 51);
        let render_id = Path::new(&render.path)
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let store = riffra_host::ProjectStore::new(LibraryDb::open(&root).unwrap());
        let project = store.initialize().unwrap();
        let jobs = crate::jobs::JobRegistry::default();
        let child_path = root.join("derived.wav");
        fs::write(&child_path, wav(48_000, 128)).unwrap();
        let child_id = riffra_host::register_derived(
            &LibraryDb::open(&root).unwrap(),
            std::slice::from_ref(&render.asset_id),
            riffra_core::AssetKind::Audio,
            "Derived Render",
            &child_path.to_string_lossy(),
            riffra_core::ProvenanceOperation::Processed,
            serde_json::Map::new(),
        )
        .unwrap();
        let dependency_error = delete_render(
            &LibraryDb::open(&root).unwrap(),
            &store,
            &project.project_id,
            &CreativeSession::new(52),
            |render_id| jobs.render_deletion_blockers(render_id),
            &render_id,
        )
        .unwrap_err();
        assert!(dependency_error.contains(&child_id.to_string()));

        let capture_directory = root.join("recordings").join("inbox").join("take-1");
        fs::create_dir_all(&capture_directory).unwrap();
        let mut capture = riffra_api::output::RecordingCapture::start("capture:1", "session-1", 1);
        capture.raw_audio_asset_id = Some(render.asset_id.clone());
        fs::write(
            capture_directory.join("manifest.json"),
            serde_json::to_vec(&serde_json::json!({ "capture": capture })).unwrap(),
        )
        .unwrap();
        let recording_error = delete_render(
            &LibraryDb::open(&root).unwrap(),
            &store,
            &project.project_id,
            &CreativeSession::new(52),
            |render_id| jobs.render_deletion_blockers(render_id),
            &render_id,
        )
        .unwrap_err();
        assert!(recording_error.contains("recording"));
        assert!(recording_error.contains("raw audio"));
        assert!(Path::new(&render.path).is_file());
        assert!(
            riffra_host::load(&LibraryDb::open(&root).unwrap(), &render.asset_id)
                .unwrap()
                .is_some()
        );
        drop(project);
        drop(store);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn render_clean_recovers_interrupted_file_and_asset_removal() {
        let root = std::env::temp_dir().join(format!(
            "riffra-render-clean-retry-{}",
            riffra_core::new_instance_id()
        ));
        let store = riffra_host::ProjectStore::new(LibraryDb::open(&root).unwrap());
        let project = store.initialize().unwrap();
        let session = CreativeSession::new(61);
        let jobs = crate::jobs::JobRegistry::default();
        let render = create_managed_render(&root, &session_with_clips(), 61);
        let directory = Path::new(&render.path).parent().unwrap().to_path_buf();
        let render_id = directory
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let render_root = directory.parent().unwrap();
        let marker_name = format!(".deleting-{render_id}-interrupted");
        let tombstone = render_root.join(&marker_name);
        let marker_path = render_root.join(format!("{marker_name}.json"));
        let marker = RenderDeletionMarker {
            render_id: render_id.clone(),
            asset_ids: vec![render.asset_id.clone()],
            deleted_file_count: 2,
        };

        fs::rename(&directory, &tombstone).unwrap();
        write_deletion_marker(&marker_path, &marker).unwrap();
        let restored = delete_render(
            &LibraryDb::open(&root).unwrap(),
            &store,
            &project.project_id,
            &session,
            |render_id| jobs.render_deletion_blockers(render_id),
            &render_id,
        )
        .unwrap_err();
        assert!(restored.contains("was restored"));
        assert!(directory.is_dir());
        assert!(
            riffra_host::load(&LibraryDb::open(&root).unwrap(), &render.asset_id)
                .unwrap()
                .is_some()
        );
        delete_render(
            &LibraryDb::open(&root).unwrap(),
            &store,
            &project.project_id,
            &session,
            |render_id| jobs.render_deletion_blockers(render_id),
            &render_id,
        )
        .unwrap();

        let second_render = create_managed_render(&root, &session_with_clips(), 62);
        let second_directory = Path::new(&second_render.path)
            .parent()
            .unwrap()
            .to_path_buf();
        let second_id = second_directory
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let second_tombstone_name = format!(".deleting-{second_id}-committed");
        let second_tombstone = second_directory
            .parent()
            .unwrap()
            .join(&second_tombstone_name);
        let second_marker_path = second_directory
            .parent()
            .unwrap()
            .join(format!("{second_tombstone_name}.json"));
        fs::rename(&second_directory, &second_tombstone).unwrap();
        write_deletion_marker(
            &second_marker_path,
            &RenderDeletionMarker {
                render_id: second_id.clone(),
                asset_ids: vec![second_render.asset_id.clone()],
                deleted_file_count: 2,
            },
        )
        .unwrap();
        riffra_host::remove_render_assets(
            &LibraryDb::open(&root).unwrap(),
            &[(second_render.asset_id.clone(), second_render.path.clone())],
        )
        .unwrap();
        let completed = delete_render(
            &LibraryDb::open(&root).unwrap(),
            &store,
            &project.project_id,
            &session,
            |render_id| jobs.render_deletion_blockers(render_id),
            &second_id,
        )
        .unwrap();
        assert_eq!(completed.deleted_file_count, 2);
        assert!(!second_tombstone.exists());
        assert!(!second_marker_path.exists());
        drop(project);
        drop(store);
        fs::remove_dir_all(root).unwrap();
    }
}
