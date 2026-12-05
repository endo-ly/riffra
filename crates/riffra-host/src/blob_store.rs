//! Content-addressed storage for the large values a revision refers to.
//!
//! A revision document names each VST3 plugin state and each Score body by
//! its SHA-256, and the bytes live in `blobs/` beside it. Inline values would
//! make every revision carry the megabytes a sampler holds.

use riffra_core::CreativeSession;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

const REFERENCE_PREFIX: &str = "sha256:";
const HASH_HEX_CHARS: usize = 64;

/// The blobs of one Project.
pub(crate) struct BlobStore {
    directory: PathBuf,
}

impl BlobStore {
    pub(crate) fn new(project_dir: &Path) -> Self {
        Self {
            directory: project_dir.join("blobs"),
        }
    }

    /// Returns a copy of `session` whose plugin states and Score body are
    /// references to the blobs that now hold them.
    pub(crate) fn externalize(&self, session: &CreativeSession) -> io::Result<CreativeSession> {
        let mut session = session.clone();
        let mut failure = None;
        session.for_each_plugin_mut(|plugin| {
            let Some(state) = plugin.state_data.as_deref() else {
                return;
            };
            if failure.is_some() {
                return;
            }
            match self.store(state.as_bytes()) {
                Ok(reference) => plugin.state_data = Some(reference.into()),
                Err(error) => failure = Some(error),
            }
        });
        if let Some(error) = failure {
            return Err(error);
        }
        if let Some(source) = session.score_source.as_mut() {
            source.yaml = Arc::from(self.store(source.yaml.as_bytes())?);
        }
        Ok(session)
    }

    /// Replaces every reference in `session` with the blob it names.
    pub(crate) fn hydrate(&self, session: &mut CreativeSession) -> io::Result<()> {
        let mut failure = None;
        session.for_each_plugin_mut(|plugin| {
            let Some(hash) = plugin
                .state_data
                .as_deref()
                .and_then(|state| state.strip_prefix(REFERENCE_PREFIX))
            else {
                return;
            };
            if failure.is_some() {
                return;
            }
            match self.read(hash) {
                Ok(stored) => plugin.state_data = Some(stored.into()),
                Err(error) => failure = Some(error),
            }
        });
        if let Some(error) = failure {
            return Err(error);
        }
        if let Some(source) = session.score_source.as_mut()
            && let Some(hash) = source.yaml.strip_prefix(REFERENCE_PREFIX)
        {
            source.yaml = Arc::from(self.read(hash)?);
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
            }
        }
        Ok(())
    }

    fn store(&self, bytes: &[u8]) -> io::Result<String> {
        let hash = Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let path = self.directory.join(format!("{hash}.bin"));
        if !path.is_file() {
            fs::create_dir_all(&self.directory)?;
            let temporary = self
                .directory
                .join(format!(".{hash}-{}.tmp", std::process::id()));
            let mut file = fs::File::create(&temporary)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            match fs::rename(&temporary, &path) {
                Ok(()) => {}
                // Another save stored the same blob first.
                Err(_) if path.is_file() => {
                    let _ = fs::remove_file(&temporary);
                }
                Err(error) => return Err(error),
            }
        }
        Ok(format!("{REFERENCE_PREFIX}{hash}"))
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

/// Collects every blob reference written in a revision document.
pub(crate) fn blob_references(payload: &[u8]) -> BTreeSet<String> {
    let prefix = REFERENCE_PREFIX.as_bytes();
    let mut references = BTreeSet::new();
    let mut index = 0;
    while index + prefix.len() < payload.len() {
        let Some(offset) = payload[index..]
            .windows(prefix.len())
            .position(|window| window == prefix)
        else {
            break;
        };
        let start = index + offset + prefix.len();
        let end = start + HASH_HEX_CHARS;
        if end <= payload.len()
            && let Ok(hash) = std::str::from_utf8(&payload[start..end])
            && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            references.insert(hash.to_owned());
        }
        index = start;
    }
    references
}
