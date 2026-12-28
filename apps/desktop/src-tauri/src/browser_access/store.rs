//! What browser access keeps on this computer between runs.

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::io;
use std::path::PathBuf;

const DEFAULT_PORT: u16 = 8447;
const PORT_FILE: &str = "browser-access-port.json";
const RESUME_FILE: &str = "browser-access-resume.json";

#[derive(Deserialize, Serialize)]
struct PortSetting {
    port: u16,
}

/// Left behind by the version that installs an update for the version it
/// installs.
#[derive(Deserialize, Serialize)]
struct ResumeRecord {
    version: String,
}

pub(super) struct BrowserAccessStore {
    directory: PathBuf,
}

impl BrowserAccessStore {
    pub(super) fn new(directory: PathBuf) -> Self {
        Self { directory }
    }

    /// Returns the saved port, or the default when none is usable.
    pub(super) fn port(&self) -> u16 {
        match self.read::<PortSetting>(PORT_FILE) {
            Ok(Some(PortSetting { port })) if port != 0 => port,
            Ok(None) => DEFAULT_PORT,
            Ok(Some(_)) => {
                tracing::warn!("saved browser access port is 0; using the default");
                DEFAULT_PORT
            }
            Err(error) => {
                tracing::warn!(%error, "browser access port could not be read; using the default");
                DEFAULT_PORT
            }
        }
    }

    pub(super) fn save_port(&self, port: u16) -> io::Result<()> {
        self.write(PORT_FILE, &PortSetting { port })
    }

    pub(super) fn save_resume(&self, version: &str) -> io::Result<()> {
        self.write(
            RESUME_FILE,
            &ResumeRecord {
                version: version.to_owned(),
            },
        )
    }

    /// Removes the resume record and returns whether it was left for this
    /// version.
    pub(super) fn take_resume(&self) -> io::Result<bool> {
        let record = self.read::<ResumeRecord>(RESUME_FILE);
        if !matches!(record, Ok(None)) {
            std::fs::remove_file(self.directory.join(RESUME_FILE))?;
        }
        Ok(record?.is_some_and(|record| record.version == env!("CARGO_PKG_VERSION")))
    }

    fn read<T: DeserializeOwned>(&self, file: &str) -> io::Result<Option<T>> {
        match std::fs::read(self.directory.join(file)) {
            Ok(content) => Ok(Some(serde_json::from_slice(&content)?)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn write<T: Serialize>(&self, file: &str, value: &T) -> io::Result<()> {
        std::fs::create_dir_all(&self.directory)?;
        std::fs::write(self.directory.join(file), serde_json::to_vec(value)?)
    }
}
