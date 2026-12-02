//! Content-addressed storage for VST3 plugin state.
//!
//! A Session document names each plugin state by its SHA-256 and the bytes
//! live in `plugin-state/` beside it. Inline state makes every save rewrite
//! the megabytes a sampler holds, and every generation and Undo entry carry
//! them.

use riffra_core::CreativeSession;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

const REFERENCE_PREFIX: &str = "sha256:";
const HASH_HEX_CHARS: usize = 64;

/// The plugin state blobs of one Project.
pub(crate) struct PluginStateStore {
    directory: PathBuf,
}

impl PluginStateStore {
    pub(crate) fn new(project_dir: &Path) -> Self {
        Self {
            directory: project_dir.join("plugin-state"),
        }
    }

    /// Replaces every inline state with a reference to its blob.
    pub(crate) fn externalize(&self, session: &mut CreativeSession) -> io::Result<()> {
        let mut failure = None;
        session.for_each_plugin_mut(|plugin| {
            let Some(state) = plugin.state_data.as_deref() else {
                return;
            };
            if state.starts_with(REFERENCE_PREFIX) {
                return;
            }
            if failure.is_some() {
                return;
            }
            match self.store(state) {
                Ok(reference) => plugin.state_data = Some(reference.into()),
                Err(error) => failure = Some(error),
            }
        });
        failure.map_or(Ok(()), Err)
    }

    /// Replaces every reference with the blob it names. Inline states written
    /// before this layout stay as they are.
    pub(crate) fn hydrate(&self, session: &mut CreativeSession) -> io::Result<()> {
        let mut failure = None;
        session.for_each_plugin_mut(|plugin| {
            let Some(state) = plugin.state_data.as_deref() else {
                return;
            };
            let Some(hash) = state.strip_prefix(REFERENCE_PREFIX) else {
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
        failure.map_or(Ok(()), Err)
    }

    /// Removes the blobs no Session file refers to. `documents` are the
    /// active document and the retained generations.
    pub(crate) fn remove_unreferenced(&self, documents: &[PathBuf]) -> io::Result<()> {
        let directories = match fs::read_dir(&self.directory) {
            Ok(directories) => directories,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        let mut referenced = BTreeSet::new();
        for document in documents {
            match fs::read(document) {
                Ok(payload) => collect_references(&payload, &mut referenced),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        for entry in directories {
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

    fn store(&self, state: &str) -> io::Result<String> {
        let hash = Sha256::digest(state.as_bytes())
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
            file.write_all(state.as_bytes())?;
            file.sync_all()?;
            match fs::rename(&temporary, &path) {
                Ok(()) => {}
                // Another save stored the same state first.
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
                "plugin state reference is malformed",
            ));
        }
        let path = self.directory.join(format!("{hash}.bin"));
        fs::read_to_string(&path).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!(
                    "plugin state {} is missing from the Project ({}): {error}",
                    hash,
                    path.display()
                ),
            )
        })
    }
}

/// Collects every state reference written in a Session document.
fn collect_references(payload: &[u8], into: &mut BTreeSet<String>) {
    let prefix = REFERENCE_PREFIX.as_bytes();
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
            into.insert(hash.to_owned());
        }
        index = start;
    }
}
