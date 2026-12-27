use std::ffi::OsString;
use std::path::{Path, PathBuf};

const BUILT_IN_INSTRUMENTS_ROOT_ENV: &str = "RIFFRA_BUILTIN_INSTRUMENTS_ROOT";
const COMPANION_ROOT_ENV: &str = "RIFFRA_COMPANION_ROOT";
const SHOWCASE_RESOURCES_ROOT_ENV: &str = "RIFFRA_SHOWCASE_RESOURCES_ROOT";

/// Resolves the built-in instrument resources installed beside the `riffra`
/// executable.
pub fn built_in_instruments_root() -> Result<PathBuf, String> {
    resource_root(BUILT_IN_INSTRUMENTS_ROOT_ENV, &["instruments", "builtin"])
}

/// Resolves the Showcase renderer resources installed beside the `riffra`
/// executable.
pub fn showcase_resources_root() -> Result<PathBuf, String> {
    resource_root(SHOWCASE_RESOURCES_ROOT_ENV, &["showcase"])
}

/// Resolves the Companion web files installed beside the `riffra` executable.
pub fn companion_root() -> Result<PathBuf, String> {
    resource_root(COMPANION_ROOT_ENV, &["companion"])
}

fn resource_root(env_name: &str, relative: &[&str]) -> Result<PathBuf, String> {
    let executable = std::env::current_exe()
        .map_err(|error| format!("riffra executable path could not be resolved: {error}"))?;
    resource_root_from(std::env::var_os(env_name), env_name, &executable, relative)
}

fn resource_root_from(
    override_root: Option<OsString>,
    env_name: &str,
    executable: &Path,
    relative: &[&str],
) -> Result<PathBuf, String> {
    if let Some(root) = override_root {
        if root.is_empty() {
            return Err(format!("{env_name} must not be empty"));
        }
        return Ok(PathBuf::from(root));
    }
    let directory = executable
        .parent()
        .ok_or_else(|| "riffra executable has no parent directory".to_string())?;
    Ok(relative
        .iter()
        .fold(directory.join("riffra-resources"), |root, part| {
            root.join(part)
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn showcase_root_defaults_beside_the_executable() {
        // Arrange
        let executable = Path::new("install").join("riffra.exe");

        // Act
        let root = resource_root_from(None, "ENV", &executable, &["showcase"]).unwrap();

        // Assert
        assert_eq!(
            root,
            Path::new("install")
                .join("riffra-resources")
                .join("showcase")
        );
    }

    #[test]
    fn override_replaces_the_default_and_must_not_be_empty() {
        // Arrange
        let executable = Path::new("install").join("riffra.exe");

        // Act
        let overridden = resource_root_from(
            Some(OsString::from("custom")),
            "ENV",
            &executable,
            &["showcase"],
        );
        let empty = resource_root_from(Some(OsString::new()), "ENV", &executable, &["showcase"]);

        // Assert
        assert_eq!(overridden.unwrap(), PathBuf::from("custom"));
        assert_eq!(empty.unwrap_err(), "ENV must not be empty");
    }
}
