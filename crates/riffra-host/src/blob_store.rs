//! Content-addressed storage for the large values a revision refers to.
//!
//! A revision document names each VST3 plugin state and each Score body by
//! its SHA-256, and the bytes live in `blobs/` beside it. Inline values would
//! make every revision carry the megabytes a sampler holds.

use riffra_core::CreativeSession;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

const HASH_HEX_CHARS: usize = 64;

/// How one blob-owning Session field is stored in a revision document.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "storage", rename_all = "camelCase", deny_unknown_fields)]
enum StoredBlob {
    Inline { value: String },
    Ref { sha256: String },
}

/// One value's hash, kept beside the value that owns its address.
#[derive(Debug)]
struct HashedValue {
    value: Arc<str>,
    hash: String,
}

/// What one Project's blob store already holds, shared by the clones of that
/// Project.
#[derive(Clone, Debug, Default)]
pub(crate) struct BlobCache {
    stored: Arc<Mutex<HashSet<String>>>,
    /// Hashes of the values a live Session still holds, so an unchanged plugin
    /// state or Score body is hashed once instead of on every revision.
    hashes: Arc<Mutex<HashMap<usize, HashedValue>>>,
}

impl BlobCache {
    /// Returns the hash of `value`, which stays hashed by identity for as long
    /// as a Session holds it.
    fn hash(&self, value: &Arc<str>) -> io::Result<String> {
        let key = value.as_ptr() as usize;
        let mut hashes = self
            .hashes
            .lock()
            .map_err(|_| io::Error::other("blob hash cache lock was poisoned"))?;
        if let Some(known) = hashes.get(&key)
            && Arc::ptr_eq(&known.value, value)
        {
            return Ok(known.hash.clone());
        }
        let hash = sha256_hex(value.as_bytes());
        hashes.retain(|_, known| Arc::strong_count(&known.value) > 1);
        hashes.insert(
            key,
            HashedValue {
                value: Arc::clone(value),
                hash: hash.clone(),
            },
        );
        Ok(hash)
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The blobs of one Project.
pub(crate) struct BlobStore {
    directory: PathBuf,
    cache: BlobCache,
}

impl BlobStore {
    pub(crate) fn new(project_dir: &Path, cache: BlobCache) -> Self {
        Self {
            directory: project_dir.join("blobs"),
            cache,
        }
    }

    /// Returns the JSON of `session` with every plugin state and Score body
    /// replaced by a reference to the blob that now holds it, together with
    /// the hashes it refers to.
    pub(crate) fn externalize(
        &self,
        session: &CreativeSession,
    ) -> io::Result<(Value, BTreeSet<String>)> {
        let mut values = Vec::new();
        let mut scoped = session.clone();
        scoped.for_each_plugin_mut(|plugin| {
            if let Some(state) = &plugin.state_data {
                values.push(Arc::clone(state));
            }
        });
        if let Some(source) = &scoped.score_source {
            values.push(Arc::clone(&source.yaml));
        }
        let mut hashes: HashMap<&str, String> = HashMap::new();
        for value in &values {
            if !hashes.contains_key(value.as_ref()) {
                let hash = self.cache.hash(value)?;
                hashes.insert(value.as_ref(), hash);
            }
        }
        let mut value = serde_json::to_value(session).map_err(io::Error::other)?;
        let mut blobs = BTreeSet::new();
        self.externalize_value(&mut value, &hashes, &mut blobs)?;
        Ok((value, blobs))
    }

    fn externalize_value(
        &self,
        value: &mut Value,
        hashes: &HashMap<&str, String>,
        blobs: &mut BTreeSet<String>,
    ) -> io::Result<()> {
        match value {
            Value::Object(fields) => {
                for (key, field) in fields {
                    if matches!(key.as_str(), "stateData" | "yaml") {
                        let stored = match field {
                            Value::String(text) => {
                                let hash = match hashes.get(text.as_str()) {
                                    Some(hash) => hash.clone(),
                                    None => sha256_hex(text.as_bytes()),
                                };
                                Some(self.store_hashed(text, hash)?)
                            }
                            _ => None,
                        };
                        if let Some(hash) = stored {
                            blobs.insert(hash.clone());
                            *field = serde_json::to_value(StoredBlob::Ref { sha256: hash })
                                .map_err(io::Error::other)?;
                            continue;
                        }
                    }
                    self.externalize_value(field, hashes, blobs)?;
                }
            }
            Value::Array(items) => {
                for item in items {
                    self.externalize_value(item, hashes, blobs)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Replaces every blob reference in `session` with the value it names.
    pub(crate) fn hydrate(&self, session: Value) -> io::Result<CreativeSession> {
        let mut session = session;
        self.hydrate_value(&mut session, true)?;
        serde_json::from_value(session)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    /// Replaces every blob reference in `session` without reading its bytes,
    /// so revision metadata can be derived even when a blob is missing.
    pub(crate) fn hydrate_metadata(&self, session: Value) -> io::Result<CreativeSession> {
        let mut session = session;
        self.hydrate_value(&mut session, false)?;
        serde_json::from_value(session)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    fn hydrate_value(&self, value: &mut Value, read: bool) -> io::Result<()> {
        match value {
            Value::Object(fields) => {
                for (key, field) in fields {
                    if matches!(key.as_str(), "stateData" | "yaml") {
                        match field {
                            Value::String(_) => continue,
                            Value::Object(_) => {
                                let stored = std::mem::replace(field, Value::Null);
                                let blob: StoredBlob =
                                    serde_json::from_value(stored).map_err(|error| {
                                        io::Error::new(
                                            io::ErrorKind::InvalidData,
                                            format!("stored blob is invalid: {error}"),
                                        )
                                    })?;
                                let text = match blob {
                                    StoredBlob::Inline { value } => value,
                                    StoredBlob::Ref { sha256 } if read => self.read(&sha256)?,
                                    StoredBlob::Ref { .. } => String::new(),
                                };
                                *field = Value::String(text);
                                continue;
                            }
                            _ => {
                                return Err(io::Error::new(
                                    io::ErrorKind::InvalidData,
                                    "stored blob must be an object or string",
                                ));
                            }
                        }
                    }
                    self.hydrate_value(field, read)?;
                }
            }
            Value::Array(items) => {
                for item in items {
                    self.hydrate_value(item, read)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Removes the blobs that are not in `referenced`, and the leftovers of
    /// interrupted stores.
    pub(crate) fn remove_unreferenced(&self, referenced: &BTreeSet<String>) -> io::Result<()> {
        let entries = match fs::read_dir(&self.directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        let mut stored = self
            .cache
            .stored
            .lock()
            .map_err(|_| io::Error::other("blob store cache lock was poisoned"))?;
        for entry in entries {
            let entry = entry?;
            let file_name = entry.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            // Blobs are named by hash; a dotfile is a store interrupted
            // before its rename.
            if name.starts_with('.') {
                fs::remove_file(entry.path())?;
            } else if let Some(hash) = name.strip_suffix(".bin")
                && !referenced.contains(hash)
            {
                fs::remove_file(entry.path())?;
                stored.remove(hash);
            }
        }
        Ok(())
    }

    fn store_hashed(&self, value: &str, hash: String) -> io::Result<String> {
        let path = self.directory.join(format!("{hash}.bin"));
        let mut stored = self
            .cache
            .stored
            .lock()
            .map_err(|_| io::Error::other("blob store cache lock was poisoned"))?;
        if stored.contains(&hash) && path.is_file() {
            return Ok(hash);
        }
        stored.remove(&hash);
        if !path.is_file() {
            crate::atomic_io::write_atomic(&path, value.as_bytes())?;
        }
        stored.insert(hash.clone());
        Ok(hash)
    }

    fn read(&self, hash: &str) -> io::Result<String> {
        if hash.len() != HASH_HEX_CHARS || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "blob reference is malformed",
            ));
        }
        let path = self.directory.join(format!("{hash}.bin"));
        fs::read_to_string(&path).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!(
                    "blob {hash} is missing from the Project ({}): {error}",
                    path.display()
                ),
            )
        })
    }
}

/// Collects every blob reference written in a stored session document.
pub(crate) fn blob_references(session: &Value) -> BTreeSet<String> {
    let mut references = BTreeSet::new();
    collect_blob_references(session, &mut references);
    references
}

fn collect_blob_references(value: &Value, references: &mut BTreeSet<String>) {
    match value {
        Value::Object(fields) => {
            for (key, field) in fields {
                if matches!(key.as_str(), "stateData" | "yaml")
                    && let Value::Object(_) = field
                {
                    if let Ok(StoredBlob::Ref { sha256 }) =
                        serde_json::from_value::<StoredBlob>(field.clone())
                    {
                        references.insert(sha256);
                    }
                    continue;
                }
                collect_blob_references(field, references);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_blob_references(item, references);
            }
        }
        _ => {}
    }
}
