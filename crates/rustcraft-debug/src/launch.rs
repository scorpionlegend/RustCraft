//! Run configurations for the debugger (`.rustcraft/launch.toml`).
//!
//! A configuration names what to debug: the program, its arguments, the
//! working directory and extra environment variables. Without a file the
//! debugger falls back to the project's package binary.

use std::{collections::BTreeMap, path::Path};

use serde::{Deserialize, Serialize};

/// One named debug configuration.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LaunchConfiguration {
    pub name: String,
    /// Program to debug; relative paths are resolved against the project
    /// root. Defaults to the package binary.
    #[serde(default)]
    pub program: Option<String>,
    /// Command-line arguments passed to the program.
    #[serde(default)]
    pub args: Vec<String>,
    /// Working directory, relative to the project root.
    #[serde(default)]
    pub cwd: Option<String>,
    /// Extra environment variables.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

/// The parsed `launch.toml` file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LaunchFile {
    #[serde(default, rename = "configuration")]
    pub configurations: Vec<LaunchConfiguration>,
}

impl LaunchFile {
    /// Load configurations from `path`; a missing file is an empty list.
    pub fn load(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = std::fs::read_to_string(path)
            .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
        toml::from_str(&raw).map_err(|err| format!("invalid {}: {err}", path.display()))
    }

    /// Find a configuration by name.
    pub fn get(&self, name: &str) -> Option<&LaunchConfiguration> {
        self.configurations
            .iter()
            .find(|configuration| configuration.name == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let file = LaunchFile::load(&dir.path().join("launch.toml")).unwrap();
        assert!(file.configurations.is_empty());
    }

    #[test]
    fn parses_named_configurations() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("launch.toml");
        std::fs::write(
            &path,
            r#"
[[configuration]]
name = "server"
args = ["--port", "8080"]
env = { RUST_LOG = "debug" }

[[configuration]]
name = "tests"
program = "target/debug/demo-tests"
cwd = "sub"
"#,
        )
        .unwrap();
        let file = LaunchFile::load(&path).unwrap();
        assert_eq!(file.configurations.len(), 2);

        let server = file.get("server").unwrap();
        assert_eq!(server.args, vec!["--port", "8080"]);
        assert_eq!(server.env["RUST_LOG"], "debug");
        assert_eq!(server.program, None);

        let tests = file.get("tests").unwrap();
        assert_eq!(tests.program.as_deref(), Some("target/debug/demo-tests"));
        assert_eq!(tests.cwd.as_deref(), Some("sub"));
        assert!(file.get("missing").is_none());
    }

    #[test]
    fn invalid_toml_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("launch.toml");
        std::fs::write(&path, "not toml [").unwrap();
        assert!(LaunchFile::load(&path).is_err());
    }
}
