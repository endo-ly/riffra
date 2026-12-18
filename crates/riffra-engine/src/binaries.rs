use std::ffi::OsString;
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
        let engine = resolve_engine(
            std::env::var_os("RIFFRA_ENGINE_BINARY"),
            directory,
            "RIFFRA_ENGINE_BINARY",
        )?;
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

fn resolve_engine(
    configured: Option<OsString>,
    directory: &Path,
    env_name: &str,
) -> Result<PathBuf, String> {
    if let Some(configured) = configured {
        if configured.is_empty() {
            return Err(format!("{env_name} must not be empty"));
        }
        return Ok(PathBuf::from(configured));
    }
    Ok(directory.join(format!("riffra-engine{}", std::env::consts::EXE_SUFFIX)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_override_replaces_the_default_and_rejects_empty_value() {
        // Arrange
        let directory = Path::new("install");

        // Act / Assert
        assert_eq!(
            resolve_engine(Some(OsString::from("custom/engine")), directory, "ENV").unwrap(),
            PathBuf::from("custom/engine")
        );
        let empty = resolve_engine(Some(OsString::new()), directory, "ENV").unwrap_err();
        assert_eq!(empty, "ENV must not be empty");
        assert_eq!(
            resolve_engine(None, directory, "ENV").unwrap(),
            directory.join(format!("riffra-engine{}", std::env::consts::EXE_SUFFIX))
        );
    }
}
