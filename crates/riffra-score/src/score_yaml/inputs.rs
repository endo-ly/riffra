//! The files a Score build reads, identified by their content.

use riffra_host::FileStamp;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

/// The content of one file.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Fingerprint {
    bytes: u64,
    digest: [u8; 32],
}

impl Fingerprint {
    fn of(content: &[u8]) -> Self {
        Self {
            bytes: content.len() as u64,
            digest: Sha256::digest(content).into(),
        }
    }
}

pub(super) fn fingerprint(path: &Path) -> io::Result<Fingerprint> {
    fingerprint_file(&mut File::open(path)?)
}

fn fingerprint_file(file: &mut File) -> io::Result<Fingerprint> {
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    let mut bytes = 0_u64;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        bytes += read as u64;
        hasher.update(&buffer[..read]);
    }
    Ok(Fingerprint {
        bytes,
        digest: hasher.finalize().into(),
    })
}

/// One file as it was last read.
#[derive(Clone, Debug, Default)]
struct InputFile {
    /// Absent when the file could not be read.
    content: Option<Fingerprint>,
    /// Lets the content stand for the file until the file is written again.
    stamp: Option<FileStamp>,
}

impl InputFile {
    fn read(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        Ok(Self {
            stamp: FileStamp::settled(&file)?,
            content: Some(fingerprint_file(&mut file)?),
        })
    }

    /// Reads the file unless its stamp shows that nothing wrote it since.
    fn observe(&self, path: &Path) -> io::Result<Self> {
        if let Some(stamp) = self.stamp
            && FileStamp::settled(&File::open(path)?)? == Some(stamp)
        {
            return Ok(self.clone());
        }
        Self::read(path)
    }
}

/// The files a Score was built from and the content they had.
#[derive(Clone, Debug, Default)]
pub struct ScoreInputs {
    files: BTreeMap<PathBuf, InputFile>,
}

impl ScoreInputs {
    /// Records the current content of a file and returns its canonical path.
    ///
    /// A file reached through a link is recorded at both ends. One that cannot
    /// be read is recorded as unreadable, so that its appearance is a change.
    pub(super) fn record(&mut self, path: &Path) -> io::Result<PathBuf> {
        let recorded = std::fs::canonicalize(path).and_then(|canonical| {
            let file = match self.files.get(&canonical) {
                Some(file) => file.clone(),
                None => InputFile::read(&canonical)?,
            };
            Ok((canonical, file))
        });
        let (canonical, file) = match recorded {
            Ok(recorded) => recorded,
            Err(error) => {
                self.files.insert(path.to_path_buf(), InputFile::default());
                return Err(error);
            }
        };
        self.files.insert(canonical.clone(), file.clone());
        self.files.insert(path.to_path_buf(), file);
        Ok(canonical)
    }

    /// Reads a recorded file.
    ///
    /// A file that no longer holds its recorded content becomes unreadable
    /// here, so that no later observation takes the build for up to date.
    pub(super) fn read(&mut self, path: &Path) -> io::Result<Vec<u8>> {
        let content = std::fs::read(path)?;
        if self.content(path) != Some(&Fingerprint::of(&content)) {
            self.files.insert(path.to_path_buf(), InputFile::default());
        }
        Ok(content)
    }

    /// Returns the recorded content of a file.
    pub(super) fn content(&self, path: &Path) -> Option<&Fingerprint> {
        self.files.get(path)?.content.as_ref()
    }

    /// Returns the paths of the recorded files.
    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.files.keys().map(PathBuf::as_path)
    }

    /// Returns what the files at `paths` hold now.
    ///
    /// Files these inputs already know are read again only if they were written.
    pub fn observe<'a>(&self, paths: impl IntoIterator<Item = &'a Path>) -> Self {
        let unknown = InputFile::default();
        let files = paths
            .into_iter()
            .map(|path| {
                let known = self.files.get(path).unwrap_or(&unknown);
                let file = known.observe(path).unwrap_or_else(|error| {
                    if error.kind() != io::ErrorKind::NotFound {
                        tracing::warn!(%error, path = %path.display(), "Score input could not be read");
                    }
                    InputFile::default()
                });
                (path.to_path_buf(), file)
            })
            .collect();
        Self { files }
    }

    /// Whether `observed` holds every file of these inputs with the same content.
    pub fn unchanged_in(&self, observed: &Self) -> bool {
        self.files.iter().all(|(path, file)| {
            observed
                .files
                .get(path)
                .is_some_and(|now| now.content == file.content)
        })
    }

    /// Whether the file at `path` could be read.
    pub fn is_readable(&self, path: &Path) -> bool {
        self.content(path).is_some()
    }

    /// Whether the file at `path` holds exactly `text`.
    pub fn holds_text(&self, path: &Path, text: &str) -> bool {
        self.content(path) == Some(&Fingerprint::of(text.as_bytes()))
    }

    /// Adds the files of `other`, whose content wins for files both hold.
    pub fn extend(&mut self, other: Self) {
        self.files.extend(other.files);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rewrite_is_seen_even_when_it_keeps_the_size_and_modification_time() {
        // Arrange
        let root =
            std::env::temp_dir().join(format!("riffra-score-inputs-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&root).unwrap();
        let state = root.join("state.json");
        std::fs::write(&state, "one").unwrap();
        let modified = std::fs::metadata(&state).unwrap().modified().unwrap();
        let mut recorded = ScoreInputs::default();
        recorded.record(&state).unwrap();
        let untouched = recorded.observe(recorded.paths());

        // Act
        std::fs::write(&state, "two").unwrap();
        File::options()
            .write(true)
            .open(&state)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        let rewritten = recorded.observe(recorded.paths());
        std::fs::remove_file(&state).unwrap();
        let removed = recorded.observe(recorded.paths());

        // Assert
        assert!(recorded.unchanged_in(&untouched));
        assert!(!recorded.unchanged_in(&rewritten));
        assert!(!recorded.unchanged_in(&removed));
        assert!(rewritten.holds_text(&state, "two"));
        assert!(!removed.is_readable(&state));
        let _ = std::fs::remove_dir_all(root);
    }
}
