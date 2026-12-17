use std::path::{Path, PathBuf};

/// Explicit native executable paths required by a live Host.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeBinaries {
    /// Isolated native engine executable selected by mode argument.
    pub engine: PathBuf,
    /// Bundled Sonalloy CLI used by instrument authoring commands.
    pub sonalloy: PathBuf,
}

impl RuntimeBinaries {
    /// Creates explicit binary paths.
    pub fn new(engine: PathBuf, sonalloy: PathBuf) -> Self {
        Self { engine, sonalloy }
    }

    /// Resolves the runtime executables beside a distribution binary.
    pub fn beside(executable: &Path) -> Result<Self, String> {
        let directory = executable
            .parent()
            .ok_or_else(|| "runtime executable has no parent directory".to_string())?;
        let engine = std::env::var_os("RIFFRA_ENGINE_BINARY")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                directory.join(format!("riffra-engine{}", std::env::consts::EXE_SUFFIX))
            });
        Ok(Self::new(
            engine,
            directory.join(format!("sonalloy{}", std::env::consts::EXE_SUFFIX)),
        ))
    }

    /// Resolves native executables beside the current process.
    pub fn beside_current_executable() -> Result<Self, String> {
        std::env::current_exe()
            .map_err(|error| format!("current executable could not be resolved: {error}"))
            .and_then(|path| Self::beside(&path))
    }
}
