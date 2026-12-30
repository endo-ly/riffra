use super::fnv1a;
use riffra_api::output::{PluginEntry, PluginRole, PluginScanState, ScanReport};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredCatalog {
    plugins: Vec<StoredPlugin>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredPlugin {
    name: String,
    path: PathBuf,
    scan_state: String,
    role: Option<PluginRole>,
}

pub fn save(data_root: &Path, report: &ScanReport) -> io::Result<()> {
    let path = data_root.join("plugins/catalog.json");
    write_atomically(
        &path,
        &serde_json::to_vec(report)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
    )?;
    remember_catalog(&path, Some(Arc::new(report.clone())));
    Ok(())
}

/// The catalog file as it was last read.
#[derive(Default)]
struct CachedCatalog {
    /// Modification time and length of the file the cached report came from.
    modified: Option<(SystemTime, u64)>,
    report: Option<Arc<ScanReport>>,
}

fn catalog_cache() -> &'static Mutex<HashMap<PathBuf, CachedCatalog>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedCatalog>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn catalog_stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let metadata = fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

fn remember_catalog(path: &Path, report: Option<Arc<ScanReport>>) {
    let cached = CachedCatalog {
        modified: catalog_stamp(path),
        report,
    };
    catalog_cache()
        .lock()
        .expect("plugin catalog cache lock was poisoned")
        .insert(path.to_path_buf(), cached);
}

/// Reads the catalog report, parsing the file again only when it changed.
fn cached_report(data_root: &Path) -> io::Result<Option<Arc<ScanReport>>> {
    let path = data_root.join("plugins/catalog.json");
    let modified = catalog_stamp(&path);
    let cached = catalog_cache()
        .lock()
        .expect("plugin catalog cache lock was poisoned")
        .get(&path)
        .filter(|cached| cached.modified == modified)
        .map(|cached| cached.report.clone());
    if let Some(report) = cached {
        return Ok(report);
    }
    let report = match fs::read(&path) {
        Ok(payload) => Some(Arc::new(
            serde_json::from_slice::<ScanReport>(&payload)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    remember_catalog(&path, report.clone());
    Ok(report)
}

/// Replaces `path` with `payload` through a temporary file in the same directory.
fn write_atomically(path: &Path, payload: &[u8]) -> io::Result<()> {
    let directory = path.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "plugin catalog path has no folder",
        )
    })?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "plugin catalog path has no name",
            )
        })?;
    fs::create_dir_all(directory)?;
    let temporary = directory.join(format!(".{name}-{}.tmp", std::process::id()));
    {
        let mut file = File::create(&temporary)?;
        file.write_all(payload)?;
        file.sync_all()?;
    }
    if let Err(error) = fs::rename(&temporary, path) {
        if path.exists() {
            fs::remove_file(path)?;
            fs::rename(&temporary, path)?;
        } else {
            return Err(error);
        }
    }
    Ok(())
}

/// Loads the previously stored catalog entries without touching the VST3
/// filesystem or constructing a plugin instance.
///
/// # Errors
///
/// Returns an error when the catalog cannot be read or decoded. A missing
/// catalog is represented by an empty entry list.
pub fn load(data_root: &Path) -> io::Result<Vec<PluginEntry>> {
    Ok(cached_report(data_root)?
        .as_deref()
        .map_or_else(Vec::new, |report| report.plugins.clone()))
}

/// Returns the paths of the catalog plugins marked as singing from their own score.
///
/// # Errors
///
/// Returns an error when the catalog cannot be read or decoded.
pub fn own_score_paths(data_root: &Path) -> io::Result<Vec<String>> {
    Ok(cached_report(data_root)?
        .as_deref()
        .map_or_else(Vec::new, |report| {
            report
                .plugins
                .iter()
                .filter(|entry| entry.plays_own_score)
                .map(|entry| entry.path.clone())
                .collect()
        }))
}

fn read_report(data_root: &Path) -> io::Result<Option<ScanReport>> {
    Ok(cached_report(data_root)?.map(|report| (*report).clone()))
}

/// Version of the stored fingerprint layout; another version is treated as no cache at all.
const FINGERPRINTS_VERSION: u32 = 1;

/// Most entries a single bundle fingerprint reads before the bundle is left uncached.
const MAX_FINGERPRINT_ENTRIES: usize = 8192;

#[derive(Deserialize, Serialize)]
struct StoredFingerprints {
    version: u32,
    fingerprints: BTreeMap<String, String>,
}

/// Fingerprints the content of every discovered plugin, keyed by catalog path.
///
/// A plugin whose content cannot be read is left out, so its cached validation result is
/// never reused.
pub fn fingerprints(report: &ScanReport) -> BTreeMap<String, String> {
    let mut by_path = BTreeMap::new();
    for plugin in &report.plugins {
        if by_path.contains_key(&plugin.path) {
            continue;
        }
        if let Some(fingerprint) = fingerprint(Path::new(&plugin.path)) {
            by_path.insert(plugin.path.clone(), fingerprint);
        }
    }
    by_path
}

/// Fingerprints one plugin entry: a file by its size and modification time, a directory bundle
/// by every entry it holds.
fn fingerprint(path: &Path) -> Option<String> {
    let metadata = fs::metadata(path).ok()?;
    let material = if metadata.is_dir() {
        bundle_material(path)?
    } else {
        let mut material = Vec::new();
        material.extend_from_slice(&metadata.len().to_le_bytes());
        material.extend_from_slice(&modified_nanos(&metadata)?.to_le_bytes());
        material
    };
    Some(format!("{:016x}", fnv1a(&material)))
}

/// Collects the material of a bundle tree in a deterministic order.
///
/// Symbolic links are not followed; their target string is part of the material instead. The
/// walk keeps an explicit stack because a bundle can nest arbitrarily deep.
fn bundle_material(bundle: &Path) -> Option<Vec<u8>> {
    let mut material = Vec::new();
    let mut stack = vec![(bundle.to_path_buf(), PathBuf::new())];
    let mut entries = 0usize;
    while let Some((directory, relative)) = stack.pop() {
        let mut children = fs::read_dir(&directory)
            .ok()?
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        children.sort_by_key(fs::DirEntry::file_name);
        for child in children {
            entries += 1;
            if entries > MAX_FINGERPRINT_ENTRIES {
                return None;
            }
            let path = child.path();
            let relative_path = relative.join(child.file_name());
            let file_type = child.file_type().ok()?;
            let metadata = fs::symlink_metadata(&path).ok()?;
            let link_target = if file_type.is_symlink() {
                fs::read_link(&path).ok()
            } else {
                None
            };
            push_entry_material(
                &mut material,
                &relative_path,
                &file_type,
                &metadata,
                link_target.as_deref(),
            )?;
            if file_type.is_dir() {
                stack.push((path, relative_path));
            }
        }
    }
    Some(material)
}

/// Appends the length-prefixed identity of one bundle entry, so no two trees share a material.
fn push_entry_material(
    material: &mut Vec<u8>,
    relative: &Path,
    file_type: &fs::FileType,
    metadata: &fs::Metadata,
    link_target: Option<&Path>,
) -> Option<()> {
    push_bytes(material, relative.to_string_lossy().as_bytes());
    material.push(entry_kind(file_type));
    material.extend_from_slice(&metadata.len().to_le_bytes());
    material.extend_from_slice(&modified_nanos(metadata)?.to_le_bytes());
    if let Some(target) = link_target {
        push_bytes(material, target.to_string_lossy().as_bytes());
    }
    Some(())
}

fn push_bytes(material: &mut Vec<u8>, bytes: &[u8]) {
    material.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    material.extend_from_slice(bytes);
}

/// Byte tag telling the several kinds of entry a bundle can hold apart.
fn entry_kind(file_type: &fs::FileType) -> u8 {
    if file_type.is_symlink() {
        b'l'
    } else if file_type.is_dir() {
        b'd'
    } else if file_type.is_file() {
        b'f'
    } else {
        b'?'
    }
}

fn modified_nanos(metadata: &fs::Metadata) -> Option<u128> {
    let modified = metadata.modified().ok()?;
    Some(
        modified
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
    )
}

fn fingerprints_path(data_root: &Path) -> PathBuf {
    data_root.join("plugins/catalog-fingerprints.json")
}

/// Saves the content fingerprints of the scanned plugins, replacing the previous set.
///
/// # Errors
///
/// Returns an error when the fingerprint file cannot be written.
pub fn save_fingerprints(
    data_root: &Path,
    fingerprints: &BTreeMap<String, String>,
) -> io::Result<()> {
    write_atomically(
        &fingerprints_path(data_root),
        &serde_json::to_vec(&StoredFingerprints {
            version: FINGERPRINTS_VERSION,
            fingerprints: fingerprints.clone(),
        })
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
    )
}

/// Reads the stored fingerprints. An absent, unreadable, or stale file yields an empty set, so
/// the scan revalidates every plugin instead of trusting content it cannot compare.
fn load_fingerprints(data_root: &Path) -> BTreeMap<String, String> {
    let path = fingerprints_path(data_root);
    let payload = match fs::read(&path) {
        Ok(payload) => payload,
        Err(error) => {
            tracing::warn!(
                path = %path.display(),
                %error,
                "plugin content fingerprints are unavailable; every plugin is revalidated"
            );
            return BTreeMap::new();
        }
    };
    match serde_json::from_slice::<StoredFingerprints>(&payload) {
        Ok(stored) if stored.version == FINGERPRINTS_VERSION => stored.fingerprints,
        Ok(stored) => {
            tracing::warn!(
                path = %path.display(),
                version = stored.version,
                "plugin content fingerprints use an unknown version; every plugin is revalidated"
            );
            BTreeMap::new()
        }
        Err(error) => {
            tracing::warn!(
                path = %path.display(),
                %error,
                "plugin content fingerprints are unreadable; every plugin is revalidated"
            );
            BTreeMap::new()
        }
    }
}

/// Reuses successful validation results for plugins whose discovered path, filesystem timestamp,
/// and content fingerprint are unchanged. Discovery still runs on every explicit scan, while the
/// expensive isolated instance load is reserved for new or changed bundles and for plugins that
/// did not validate, whose failure may have been temporary.
pub fn reuse_cached_scan_results(
    data_root: &Path,
    report: &mut ScanReport,
    fingerprints: &BTreeMap<String, String>,
) {
    let catalog_path = data_root.join("plugins/catalog.json");
    let Ok(payload) = fs::read(catalog_path) else {
        return;
    };
    let Ok(cached) = serde_json::from_slice::<ScanReport>(&payload) else {
        return;
    };
    let stored_fingerprints = load_fingerprints(data_root);

    for plugin in &mut report.plugins {
        let content_unchanged = matches!(
            (stored_fingerprints.get(&plugin.path), fingerprints.get(&plugin.path)),
            (Some(stored), Some(current)) if stored == current
        );
        if !content_unchanged {
            continue;
        }
        let Some(previous) = cached.plugins.iter().find(|candidate| {
            candidate.path == plugin.path
                && plugin.modified_at_ms.is_some()
                && candidate.modified_at_ms == plugin.modified_at_ms
                && candidate.scan_state == PluginScanState::Validated
                && candidate.identifier.is_some()
                && candidate.role.is_some()
        }) else {
            continue;
        };
        plugin.name = previous.name.clone();
        plugin.vendor = previous.vendor.clone();
        plugin.version = previous.version.clone();
        plugin.identifier = previous.identifier.clone();
        plugin.role = previous.role;
        plugin.scan_state = previous.scan_state;
    }
}

/// Longest warm-up the audio engine accepts for a render.
const MAX_REALTIME_WARM_UP_SECONDS: f64 = 60.0;

/// Keeps each plugin's marks (real-time synthesis, own score) across scans. A plugin class the
/// stored catalog already lists keeps its marks; a newly found one starts unmarked.
///
/// # Errors
///
/// Returns an error when the stored catalog cannot be read or decoded.
pub fn carry_marks(data_root: &Path, report: &mut ScanReport) -> Result<(), String> {
    let stored =
        load(data_root).map_err(|error| format!("plugin catalog could not be read: {error}"))?;
    for plugin in &mut report.plugins {
        let previous = stored
            .iter()
            .find(|entry| entry.path == plugin.path && entry.identifier == plugin.identifier);
        plugin.realtime_warm_up_seconds = previous.and_then(|entry| entry.realtime_warm_up_seconds);
        plugin.plays_own_score = previous.is_some_and(|entry| entry.plays_own_score);
    }
    Ok(())
}

/// Marks the catalog plugin `id` as synthesizing in wall-clock time with `warm_up_seconds` of
/// warm-up, or as rendering as fast as possible with `None`, and returns the updated entry.
///
/// # Errors
///
/// Returns an error when the catalog cannot be read or saved, no entry has `id`, or the warm-up
/// is outside 0 to 60 seconds.
pub fn set_realtime(
    data_root: &Path,
    id: &str,
    warm_up_seconds: Option<f64>,
) -> Result<PluginEntry, String> {
    if warm_up_seconds
        .is_some_and(|seconds| !(0.0..=MAX_REALTIME_WARM_UP_SECONDS).contains(&seconds))
    {
        return Err(format!(
            "warm-up must be between 0 and {MAX_REALTIME_WARM_UP_SECONDS} seconds"
        ));
    }
    update_entry(data_root, id, |entry| {
        entry.realtime_warm_up_seconds = warm_up_seconds;
    })
}

/// Marks the catalog plugin `id` as singing from the score in its own state, so Tracks hosting
/// it send it no MIDI clip notes, or clears the mark, and returns the updated entry.
///
/// # Errors
///
/// Returns an error when the catalog cannot be read or saved, or no entry has `id`.
pub fn set_own_score(
    data_root: &Path,
    id: &str,
    plays_own_score: bool,
) -> Result<PluginEntry, String> {
    update_entry(data_root, id, |entry| {
        entry.plays_own_score = plays_own_score
    })
}

fn update_entry(
    data_root: &Path,
    id: &str,
    change: impl FnOnce(&mut PluginEntry),
) -> Result<PluginEntry, String> {
    let mut report = read_report(data_root)
        .map_err(|error| format!("plugin catalog could not be read: {error}"))?
        .ok_or_else(|| {
            "this DataRoot has no plugin catalog; run `riffra --attach plugin scan` first"
                .to_owned()
        })?;
    let mut matching = report.plugins.iter_mut().filter(|entry| entry.id == id);
    let entry = matching
        .next()
        .ok_or_else(|| format!("plugin ID is not registered: {id}"))?;
    if matching.next().is_some() {
        return Err(format!("plugin ID is ambiguous: {id}"));
    }
    change(entry);
    let updated = entry.clone();
    save(data_root, &report)
        .map_err(|error| format!("plugin catalog could not be saved: {error}"))?;
    Ok(updated)
}

/// Resolves a VST3 the current catalog validated, with its name, path, and role.
pub fn validated_catalog_plugin(
    data_root: &Path,
    requested_path: &Path,
) -> Result<(String, PathBuf, PluginRole), String> {
    let catalog_path = data_root.join("plugins/catalog.json");
    let payload = fs::read(&catalog_path).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            format!(
                "this DataRoot has no plugin catalog: {}; run `riffra --attach plugin scan` before adding VST3 plugins",
                catalog_path.display()
            )
        } else {
            format!(
                "validated plugin catalog could not be read at {}: {error}",
                catalog_path.display()
            )
        }
    })?;
    let catalog = serde_json::from_slice::<StoredCatalog>(&payload)
        .map_err(|error| format!("Validated plugin catalog is invalid: {error}"))?;
    let requested = requested_path
        .canonicalize()
        .map_err(|error| format!("Requested VST3 path is unavailable: {error}"))?;
    let matching = catalog.plugins.into_iter().find(|plugin| {
        plugin
            .path
            .canonicalize()
            .is_ok_and(|catalog_path| catalog_path == requested)
    });
    let plugin = matching.ok_or_else(|| {
        format!(
            "The requested VST3 is not present in the current plugin catalog: {}",
            requested_path.display()
        )
    })?;
    if plugin.scan_state != "validated" {
        return Err(format!(
            "The requested VST3 is not validated (state: {}): {}",
            plugin.scan_state,
            requested_path.display()
        ));
    }
    let role = plugin.role.ok_or_else(|| {
        format!(
            "The requested VST3 has no validated role. Scan VST3 plugins before adding it: {}",
            requested_path.display()
        )
    })?;
    Ok((plugin.name, plugin.path, role))
}

pub fn validated_plugin(
    data_root: &Path,
    requested_path: &Path,
    expected_role: PluginRole,
) -> Result<(String, PathBuf, Option<String>), String> {
    let (name, path, role) = validated_catalog_plugin(data_root, requested_path)?;
    if role != expected_role {
        return Err(format!(
            "The requested VST3 has role {role:?}, but this device requires {expected_role:?}: {}",
            requested_path.display()
        ));
    }
    let identifier = selected_plugin_identifier(data_root, &path)?;
    Ok((name, path, identifier))
}

/// Resolves a validated plugin path and, when selected by catalog ID, its
/// component identifier.
pub fn validated_plugin_with_identifier(
    data_root: &Path,
    requested_path: &Path,
    expected_role: PluginRole,
    identifier: Option<&str>,
) -> Result<(String, PathBuf, Option<String>), String> {
    let Some(identifier) = identifier else {
        return validated_plugin(data_root, requested_path, expected_role);
    };
    let entries =
        load(data_root).map_err(|error| format!("could not read plugin catalog: {error}"))?;
    let requested = requested_path
        .canonicalize()
        .map_err(|error| format!("Requested VST3 path is unavailable: {error}"))?;
    let entry = entries
        .into_iter()
        .find(|entry| {
            entry.scan_state == PluginScanState::Validated
                && entry.role == Some(expected_role)
                && entry.identifier.as_deref() == Some(identifier)
                && Path::new(&entry.path)
                    .canonicalize()
                    .is_ok_and(|path| path == requested)
        })
        .ok_or_else(|| {
            format!(
                "The requested VST3 component is not validated for {expected_role:?}: {identifier} ({})",
                requested_path.display()
            )
        })?;
    Ok((
        entry.name,
        PathBuf::from(&entry.path),
        Some(identifier.to_owned()),
    ))
}

/// Returns the catalog component identifier when exactly one validated class
/// is installed at `path`; an absent or ambiguous catalog yields `None`.
pub fn plugin_identifier_if_unique(data_root: &Path, path: &str) -> Option<String> {
    let entries = load(data_root).ok()?;
    let matches: Vec<_> = entries
        .into_iter()
        .filter(|entry| {
            entry.scan_state == PluginScanState::Validated && same_plugin_path(&entry.path, path)
        })
        .collect();
    (matches.len() == 1)
        .then(|| matches[0].identifier.clone())
        .flatten()
}

fn selected_plugin_identifier(data_root: &Path, path: &Path) -> Result<Option<String>, String> {
    let entries =
        load(data_root).map_err(|error| format!("could not read plugin catalog: {error}"))?;
    let matches: Vec<_> = entries
        .into_iter()
        .filter(|entry| {
            entry.scan_state == PluginScanState::Validated
                && same_plugin_path(&entry.path, &path.to_string_lossy())
        })
        .collect();
    if matches.len() != 1 {
        return Err(format!(
            "multiple plugin classes share {}; select one by catalog plugin ID",
            path.display()
        ));
    }
    Ok(matches[0].identifier.clone())
}

/// Resolves exactly one path or catalog ID, validating IDs in the current catalog.
///
/// # Errors
/// Returns an error for ambiguous selection, missing IDs, duplicate IDs, or invalid plugins.
pub fn selected_plugin_path(
    data_root: &Path,
    path: Option<&str>,
    id: Option<&str>,
    expected_role: PluginRole,
) -> Result<PathBuf, String> {
    match (path, id) {
        (Some(path), None) if !path.trim().is_empty() => Ok(PathBuf::from(path)),
        (None, Some(id)) if !id.trim().is_empty() => {
            let entries = load(data_root).map_err(|error| error.to_string())?;
            let mut matching = entries.iter().filter(|entry| entry.id == id);
            let entry = matching
                .next()
                .ok_or_else(|| format!("plugin ID is not registered: {id}"))?;
            if matching.next().is_some() {
                return Err(format!("plugin ID is ambiguous: {id}"));
            }
            validated_entry(entry, expected_role)
        }
        _ => Err("select exactly one of pluginPath or pluginId".into()),
    }
}

/// Resolves one plugin selection to its display name, canonical path, and
/// catalog component identifier.
pub fn selected_plugin(
    data_root: &Path,
    path: Option<&str>,
    id: Option<&str>,
    expected_role: PluginRole,
) -> Result<(String, PathBuf, Option<String>), String> {
    match (path, id) {
        (Some(path), None) if !path.trim().is_empty() => {
            let requested = Path::new(path);
            validated_plugin(data_root, requested, expected_role)
        }
        (None, Some(id)) if !id.trim().is_empty() => {
            let entries = load(data_root).map_err(|error| error.to_string())?;
            let mut matching = entries.iter().filter(|entry| entry.id == id);
            let entry = matching
                .next()
                .ok_or_else(|| format!("plugin ID is not registered: {id}"))?;
            if matching.next().is_some() {
                return Err(format!("plugin ID is ambiguous: {id}"));
            }
            let path = validated_entry(entry, expected_role)?;
            Ok((entry.name.clone(), path, entry.identifier.clone()))
        }
        _ => Err("select exactly one of pluginPath or pluginId".into()),
    }
}

fn validated_entry(entry: &PluginEntry, expected_role: PluginRole) -> Result<PathBuf, String> {
    if entry.scan_state != PluginScanState::Validated || entry.role != Some(expected_role) {
        return Err(format!(
            "plugin is not validated for {expected_role:?}: {} (state: {:?}, role: {:?})",
            entry.path, entry.scan_state, entry.role
        ));
    }
    let path = PathBuf::from(&entry.path);
    path.canonicalize()
        .map_err(|error| format!("plugin path is unavailable: {}: {error}", path.display()))?;
    Ok(path)
}

/// Resolves the one validated catalog entry installed at a path.
///
/// A VST3 bundle can expose several classes. A path alone cannot identify one,
/// so this returns an error when the catalog contains more than one validated
/// class at the same location.
pub fn same_plugin_path(first: &str, second: &str) -> bool {
    first == second
        || Path::new(first)
            .canonicalize()
            .ok()
            .zip(Path::new(second).canonicalize().ok())
            .is_some_and(|(first, second)| first == second)
}

/// Returns the catalog entry corresponding to one plugin path and component identifier.
///
/// A plugin with an identifier matches only the entry with that identifier at
/// the path. A plugin without one matches only when exactly one entry exists
/// at the path.
pub fn catalog_entry_for_plugin<'a>(
    entries: &'a [PluginEntry],
    path: &str,
    identifier: Option<&str>,
) -> Option<&'a PluginEntry> {
    let mut on_path = entries
        .iter()
        .filter(|entry| same_plugin_path(&entry.path, path));
    if let Some(identifier) = identifier {
        on_path.find(|entry| entry.identifier.as_deref() == Some(identifier))
    } else {
        let first = on_path.next()?;
        on_path.next().is_none().then_some(first)
    }
}

pub fn validated_entry_at_path(data_root: &Path, path: &str) -> Result<PluginEntry, String> {
    let entries =
        load(data_root).map_err(|error| format!("could not read plugin catalog: {error}"))?;
    let mut matching = entries.into_iter().filter(|entry| {
        entry.scan_state == PluginScanState::Validated && same_plugin_path(&entry.path, path)
    });
    let entry = matching
        .next()
        .ok_or_else(|| format!("plugin is not validated in the current catalog: {path}"))?;
    if matching.next().is_some() {
        return Err(format!(
            "multiple plugin classes share {path}; the catalog cannot select one for a state snapshot"
        ));
    }
    Ok(entry)
}

pub fn selected_named_plugin(
    data_root: &Path,
    name: &str,
    identifier: Option<&str>,
    expected_role: PluginRole,
) -> Result<PluginEntry, String> {
    let entries =
        load(data_root).map_err(|error| format!("could not read plugin catalog: {error}"))?;
    let candidates: Vec<_> = entries
        .iter()
        .filter(|entry| {
            entry.name == name
                && identifier.is_none_or(|id| entry.identifier.as_deref() == Some(id))
        })
        .collect();
    let valid: Vec<_> = candidates
        .iter()
        .filter(|entry| validated_entry(entry, expected_role).is_ok())
        .collect();
    if valid.len() == 1 {
        let selected = valid[0];
        let selected_path = Path::new(&selected.path)
            .canonicalize()
            .map_err(|error| error.to_string())?;
        if entries.iter().any(|entry| {
            entry.identifier != selected.identifier
                && Path::new(&entry.path)
                    .canonicalize()
                    .is_ok_and(|path| path == selected_path)
        }) {
            return Err(format!(
                "multiple plugin classes share {}; the host cannot select a class within this VST3",
                selected.path
            ));
        }
        return Ok((*selected).clone());
    }
    let listed = if candidates.is_empty() {
        entries
            .iter()
            .filter(|entry| entry.name == name)
            .collect::<Vec<_>>()
    } else {
        candidates.clone()
    };
    let descriptions = listed
        .iter()
        .map(|entry| {
            format!(
                "{} ({}, {}, {:?}, {:?})",
                entry.name,
                entry.identifier.as_deref().unwrap_or("no identifier"),
                entry.path,
                entry.role,
                entry.scan_state
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    if valid.is_empty() {
        let identifier =
            identifier.map_or_else(String::new, |id| format!(" with identifier {id:?}"));
        let candidates = if listed.is_empty() {
            String::new()
        } else {
            format!("; candidates: {descriptions}")
        };
        return Err(format!(
            "no validated {expected_role:?} plugin matches {name:?}{identifier}; scan plugins and check installed paths{candidates}"
        ));
    }
    Err(format!(
        "plugin name {name:?} is ambiguous; specify identifier; candidates: {descriptions}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_api::output::{PluginEntry, PluginFormat, PluginRole, PluginScanState, ScanReport};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEST_DIRECTORY: AtomicU64 = AtomicU64::new(1);

    fn test_root() -> PathBuf {
        std::env::temp_dir().join(format!(
            "riffra-catalog-{}-{}",
            std::process::id(),
            NEXT_TEST_DIRECTORY.fetch_add(1, Ordering::Relaxed)
        ))
    }

    #[test]
    fn replaces_catalog_atomically() {
        let root = test_root();
        let mut report = ScanReport {
            root: "C:\\VST3".into(),
            started_at_ms: 1,
            finished_at_ms: 2,
            plugins: vec![PluginEntry {
                id: "vst3-test".into(),
                name: "Test".into(),
                vendor: None,
                version: None,
                identifier: None,
                format: PluginFormat::Vst3,
                role: Some(PluginRole::Effect),
                path: "C:\\VST3\\Test.vst3".into(),
                bundle: true,
                modified_at_ms: None,
                scan_state: PluginScanState::Validated,
                realtime_warm_up_seconds: None,
                plays_own_score: false,
            }],
            issues: vec![],
        };
        save(&root, &report).unwrap();
        report.plugins[0].name = "Updated".into();
        save(&root, &report).unwrap();

        let payload = fs::read_to_string(root.join("plugins/catalog.json")).unwrap();
        assert!(payload.contains("Updated"));
        assert!(!payload.contains(".catalog-"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn scans_keep_marks_and_leave_new_plugins_unmarked() {
        // Arrange
        let root = test_root();
        let entry = |id: &str, name: &str| PluginEntry {
            id: id.into(),
            name: name.into(),
            vendor: None,
            version: None,
            identifier: Some(format!("VST3-{name}")),
            format: PluginFormat::Vst3,
            role: Some(PluginRole::Instrument),
            path: format!("/VST3/{id}.vst3"),
            bundle: true,
            modified_at_ms: None,
            scan_state: PluginScanState::Validated,
            realtime_warm_up_seconds: None,
            plays_own_score: false,
        };
        let synthv = "Synthesizer V Studio 2 Plugin";
        let report = |plugins| ScanReport {
            root: "/VST3".into(),
            started_at_ms: 1,
            finished_at_ms: 2,
            plugins,
            issues: vec![],
        };
        save(
            &root,
            &report(vec![entry("vocal", "Vocal"), entry("synthv-a", synthv)]),
        )
        .unwrap();
        let rejected = set_realtime(&root, "vocal", Some(61.0));
        set_realtime(&root, "vocal", Some(12.0)).unwrap();
        set_own_score(&root, "synthv-a", true).unwrap();
        let mut rescanned = report(vec![
            entry("vocal", "Vocal"),
            entry("synthv-a", synthv),
            entry("synthv-b", synthv),
        ]);

        // Act
        carry_marks(&root, &mut rescanned).unwrap();

        // Assert
        assert!(rejected.unwrap_err().contains("between 0 and 60"));
        let warm_ups: Vec<_> = rescanned
            .plugins
            .iter()
            .map(|plugin| plugin.realtime_warm_up_seconds)
            .collect();
        assert_eq!(warm_ups, [Some(12.0), None, None]);
        let own_scores: Vec<_> = rescanned
            .plugins
            .iter()
            .map(|plugin| plugin.plays_own_score)
            .collect();
        assert_eq!(own_scores, [false, true, false]);
        fs::write(root.join("plugins/catalog.json"), b"not a catalog").unwrap();
        let error = carry_marks(&root, &mut rescanned).unwrap_err();
        assert!(error.contains("plugin catalog could not be read"));
        assert_eq!(rescanned.plugins[0].realtime_warm_up_seconds, Some(12.0));
        assert!(rescanned.plugins[1].plays_own_score);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn loads_and_resolves_only_validated_catalog_entries() {
        let root = test_root();
        let plugin_path = root.join("VST3/Amp.vst3");
        fs::create_dir_all(&plugin_path).unwrap();
        let error = validated_plugin(&root, &plugin_path, PluginRole::Effect).unwrap_err();
        assert!(error.contains("DataRoot has no plugin catalog"));
        assert!(error.contains("riffra --attach plugin scan"));
        assert!(error.contains(&root.join("plugins/catalog.json").display().to_string()));
        let report = ScanReport {
            root: root.to_string_lossy().into_owned(),
            started_at_ms: 1,
            finished_at_ms: 2,
            plugins: vec![PluginEntry {
                id: "vst3-amp".into(),
                name: "Amp".into(),
                vendor: Some("Vendor".into()),
                version: Some("1.0".into()),
                identifier: None,
                format: PluginFormat::Vst3,
                role: Some(PluginRole::Effect),
                path: plugin_path.to_string_lossy().into_owned(),
                bundle: true,
                modified_at_ms: None,
                scan_state: PluginScanState::Validated,
                realtime_warm_up_seconds: None,
                plays_own_score: false,
            }],
            issues: vec![],
        };
        save(&root, &report).unwrap();

        let plugins = load(&root).unwrap();
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0].id, report.plugins[0].id);
        assert_eq!(plugins[0].scan_state, PluginScanState::Validated);
        let (name, resolved_path, identifier) =
            validated_plugin(&root, &plugin_path, PluginRole::Effect).unwrap();
        assert_eq!(name, "Amp");
        assert_eq!(resolved_path, plugin_path);
        assert_eq!(identifier, None);

        assert_eq!(
            selected_plugin_path(&root, None, Some("vst3-amp"), PluginRole::Effect).unwrap(),
            plugin_path
        );
        assert!(selected_plugin_path(&root, None, Some("missing"), PluginRole::Effect).is_err());
        assert!(
            selected_plugin_path(&root, None, Some("vst3-amp"), PluginRole::Instrument).is_err()
        );
        let mut duplicate = report.clone();
        duplicate.plugins.push(duplicate.plugins[0].clone());
        save(&root, &duplicate).unwrap();
        assert!(
            selected_plugin_path(&root, None, Some("vst3-amp"), PluginRole::Effect)
                .unwrap_err()
                .contains("ambiguous")
        );
        save(&root, &report).unwrap();

        let mut classes = report.clone();
        classes.plugins[0].identifier = Some("class-a".into());
        let mut second = classes.plugins[0].clone();
        second.id = "vst3-amp-second".into();
        second.identifier = Some("class-b".into());
        classes.plugins.push(second.clone());
        save(&root, &classes).unwrap();
        assert_eq!(
            validated_plugin_with_identifier(
                &root,
                &plugin_path,
                PluginRole::Effect,
                Some("class-a"),
            )
            .unwrap(),
            ("Amp".into(), plugin_path.clone(), Some("class-a".into()))
        );
        assert!(
            validated_plugin_with_identifier(
                &root,
                &plugin_path,
                PluginRole::Effect,
                Some("missing-class"),
            )
            .is_err()
        );
        assert!(
            selected_named_plugin(&root, "Amp", None, PluginRole::Effect)
                .unwrap_err()
                .contains("ambiguous")
        );
        assert!(
            selected_named_plugin(&root, "Amp", Some("class-b"), PluginRole::Effect)
                .unwrap_err()
                .contains("cannot select a class")
        );
        let second_path = root.join("VST3/Amp2.vst3");
        fs::create_dir_all(&second_path).unwrap();
        second.path = second_path.to_string_lossy().into_owned();
        classes.plugins[1] = second;
        save(&root, &classes).unwrap();
        assert_eq!(
            selected_named_plugin(&root, "Amp", Some("class-b"), PluginRole::Effect)
                .unwrap()
                .id,
            "vst3-amp-second"
        );
        assert!(
            selected_named_plugin(&root, "Amp", Some("class-b"), PluginRole::Instrument).is_err()
        );
        let error = selected_named_plugin(&root, "Amp", Some("missing-class"), PluginRole::Effect)
            .unwrap_err();
        assert!(error.contains("Amp2.vst3"), "{error}");
        assert!(error.contains("class-a"), "{error}");
        save(&root, &report).unwrap();

        let error = validated_plugin(&root, &plugin_path, PluginRole::Instrument).unwrap_err();
        assert!(error.contains("role Effect"));

        let mut quarantined = report;
        quarantined.plugins[0].scan_state = PluginScanState::Quarantined;
        save(&root, &quarantined).unwrap();
        let error = validated_plugin(&root, &plugin_path, PluginRole::Effect).unwrap_err();
        assert!(error.contains("not validated"));
        assert!(selected_plugin_path(&root, None, Some("vst3-amp"), PluginRole::Effect).is_err());
        quarantined.plugins[0].scan_state = PluginScanState::Validated;
        save(&root, &quarantined).unwrap();
        fs::remove_dir_all(&plugin_path).unwrap();
        assert!(selected_plugin_path(&root, None, Some("vst3-amp"), PluginRole::Effect).is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn does_not_reuse_successful_cache_entries_without_a_role() {
        let root = test_root();
        let plugin_path = root.join("VST3/Amp.vst3");
        fs::create_dir_all(&plugin_path).unwrap();
        let cached = ScanReport {
            root: root.to_string_lossy().into_owned(),
            started_at_ms: 1,
            finished_at_ms: 2,
            plugins: vec![PluginEntry {
                id: "vst3-amp".into(),
                name: "Amp (old catalog)".into(),
                vendor: Some("Vendor".into()),
                version: Some("1.0".into()),
                identifier: None,
                format: PluginFormat::Vst3,
                role: None,
                path: plugin_path.to_string_lossy().into_owned(),
                bundle: true,
                modified_at_ms: Some(1),
                scan_state: PluginScanState::Validated,
                realtime_warm_up_seconds: None,
                plays_own_score: false,
            }],
            issues: vec![],
        };
        let mut old_catalog = serde_json::to_value(cached.clone()).unwrap();
        old_catalog["plugins"][0]
            .as_object_mut()
            .unwrap()
            .remove("role");
        let catalog_path = root.join("plugins/catalog.json");
        fs::create_dir_all(catalog_path.parent().unwrap()).unwrap();
        fs::write(&catalog_path, serde_json::to_vec(&old_catalog).unwrap()).unwrap();
        let error = validated_plugin(&root, &plugin_path, PluginRole::Instrument).unwrap_err();
        assert!(error.contains("no validated role"));

        let mut discovered = cached;
        discovered.plugins[0].name = "Amp".into();
        discovered.plugins[0].vendor = None;
        discovered.plugins[0].version = None;
        discovered.plugins[0].role = None;
        discovered.plugins[0].scan_state = PluginScanState::Discovered;
        let fingerprints = fingerprints(&discovered);
        save_fingerprints(&root, &fingerprints).unwrap();
        reuse_cached_scan_results(&root, &mut discovered, &fingerprints);

        assert_eq!(discovered.plugins[0].name, "Amp");
        assert_eq!(
            discovered.plugins[0].scan_state,
            PluginScanState::Discovered
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn reuses_unchanged_validation_results() {
        let root = test_root();
        let plugin_path = root.join("VST3/Amp.vst3");
        fs::create_dir_all(&plugin_path).unwrap();
        let cached = ScanReport {
            root: root.to_string_lossy().into_owned(),
            started_at_ms: 1,
            finished_at_ms: 2,
            plugins: vec![PluginEntry {
                id: "vst3-amp".into(),
                name: "Amp (validated)".into(),
                vendor: Some("Vendor".into()),
                version: Some("1.0".into()),
                identifier: Some("VST3-Amp-1234".into()),
                format: PluginFormat::Vst3,
                role: Some(PluginRole::Instrument),
                path: plugin_path.to_string_lossy().into_owned(),
                bundle: true,
                modified_at_ms: Some(1),
                scan_state: PluginScanState::Validated,
                realtime_warm_up_seconds: None,
                plays_own_score: false,
            }],
            issues: vec![],
        };
        save(&root, &cached).unwrap();
        let stored = fingerprints(&cached);
        save_fingerprints(&root, &stored).unwrap();

        let mut discovered = cached.clone();
        discovered.plugins[0].name = "Amp".into();
        discovered.plugins[0].vendor = None;
        discovered.plugins[0].version = None;
        discovered.plugins[0].identifier = None;
        discovered.plugins[0].scan_state = PluginScanState::Discovered;
        assert_eq!(fingerprints(&discovered), stored);
        reuse_cached_scan_results(&root, &mut discovered, &stored);

        assert_eq!(discovered.plugins[0].name, "Amp (validated)");
        assert_eq!(
            discovered.plugins[0].identifier.as_deref(),
            Some("VST3-Amp-1234")
        );
        assert_eq!(discovered.plugins[0].scan_state, PluginScanState::Validated);

        let mut without_identifier = cached.clone();
        without_identifier.plugins[0].identifier = None;
        let mut quarantined = cached;
        quarantined.plugins[0].scan_state = PluginScanState::Quarantined;
        for unusable in [without_identifier, quarantined] {
            save(&root, &unusable).unwrap();
            discovered.plugins[0].scan_state = PluginScanState::Discovered;
            discovered.plugins[0].identifier = None;
            reuse_cached_scan_results(&root, &mut discovered, &stored);
            assert_eq!(
                discovered.plugins[0].scan_state,
                PluginScanState::Discovered
            );
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn does_not_reuse_a_bundle_whose_content_changed() {
        // Arrange
        let root = test_root();
        let binary = root.join("VST3/Amp.vst3/Contents/Amp.bin");
        fs::create_dir_all(binary.parent().unwrap()).unwrap();
        fs::write(&binary, b"first build").unwrap();
        let mut cached = crate::plugins::discover(&root);
        cached.plugins[0].name = "Amp (validated)".into();
        cached.plugins[0].identifier = Some("VST3-Amp-1234".into());
        cached.plugins[0].role = Some(PluginRole::Instrument);
        cached.plugins[0].scan_state = PluginScanState::Validated;
        save(&root, &cached).unwrap();
        let stored = fingerprints(&cached);
        save_fingerprints(&root, &stored).unwrap();

        // Act
        fs::write(&binary, b"second build with other content").unwrap();
        let mut discovered = crate::plugins::discover(&root);
        // A bundle keeps its own timestamp when only its contents change.
        discovered.plugins[0].modified_at_ms = cached.plugins[0].modified_at_ms;
        let current = fingerprints(&discovered);
        reuse_cached_scan_results(&root, &mut discovered, &current);

        // Assert
        assert_ne!(current, stored);
        assert_eq!(discovered.plugins[0].name, "Amp");
        assert_eq!(discovered.plugins[0].identifier, None);
        assert_eq!(
            discovered.plugins[0].scan_state,
            PluginScanState::Discovered
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn does_not_reuse_results_without_content_fingerprints() {
        // Arrange
        let root = test_root();
        fs::create_dir_all(root.join("VST3/Amp.vst3")).unwrap();
        let mut cached = crate::plugins::discover(&root);
        cached.plugins[0].name = "Amp (validated)".into();
        cached.plugins[0].identifier = Some("VST3-Amp-1234".into());
        cached.plugins[0].role = Some(PluginRole::Instrument);
        cached.plugins[0].scan_state = PluginScanState::Validated;
        save(&root, &cached).unwrap();
        let mut discovered = crate::plugins::discover(&root);
        let current = fingerprints(&discovered);

        // Act
        reuse_cached_scan_results(&root, &mut discovered, &current);

        // Assert
        assert_eq!(
            discovered.plugins[0].scan_state,
            PluginScanState::Discovered
        );

        // A damaged fingerprint file invalidates the cache the same way as a missing one.
        fs::write(root.join("plugins/catalog-fingerprints.json"), b"[]").unwrap();
        reuse_cached_scan_results(&root, &mut discovered, &current);
        assert_eq!(
            discovered.plugins[0].scan_state,
            PluginScanState::Discovered
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn saving_the_catalog_keeps_content_fingerprints() {
        // Arrange
        let root = test_root();
        fs::create_dir_all(root.join("VST3/Amp.vst3")).unwrap();
        let mut report = crate::plugins::discover(&root);
        report.plugins[0].role = Some(PluginRole::Effect);
        report.plugins[0].scan_state = PluginScanState::Validated;
        save(&root, &report).unwrap();
        let stored = fingerprints(&report);
        save_fingerprints(&root, &stored).unwrap();

        // Act
        set_own_score(&root, &report.plugins[0].id, true).unwrap();

        // Assert
        assert_eq!(load_fingerprints(&root), stored);
        let _ = fs::remove_dir_all(root);
    }
}
