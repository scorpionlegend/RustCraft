//! Rust toolchain detection through rustup.
//!
//! The IDE displays the active toolchain in the status bar and lets users pick
//! stable / beta / nightly per project (via `rust-toolchain.toml`) or globally.

use std::path::{Path, PathBuf};
use std::process::Command;

/// A release channel of a toolchain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolchainChannel {
    Stable,
    Beta,
    Nightly,
    Custom,
}

impl ToolchainChannel {
    pub fn parse(name: &str) -> Self {
        if name.starts_with("nightly") {
            ToolchainChannel::Nightly
        } else if name.starts_with("beta") {
            ToolchainChannel::Beta
        } else if name.starts_with("stable") {
            ToolchainChannel::Stable
        } else {
            ToolchainChannel::Custom
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ToolchainChannel::Stable => "stable",
            ToolchainChannel::Beta => "beta",
            ToolchainChannel::Nightly => "nightly",
            ToolchainChannel::Custom => "custom",
        }
    }
}

/// One installed toolchain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toolchain {
    /// Full rustup name, e.g. `stable-x86_64-pc-windows-msvc`.
    pub name: String,
    pub channel: ToolchainChannel,
    /// Whether rustup marks it as the default.
    pub is_default: bool,
}

/// Detection result shown by the IDE.
#[derive(Clone, Debug, Default)]
pub struct ToolchainReport {
    /// Toolchain active in the current directory (respects rust-toolchain.toml).
    pub active: Option<String>,
    /// Installed toolchains.
    pub installed: Vec<Toolchain>,
    /// Installed targets for the active toolchain.
    pub targets: Vec<String>,
}

/// Parse `rustup toolchain list` output.
pub fn parse_toolchain_list(output: &str) -> Vec<Toolchain> {
    output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| {
            let is_default = line.contains("(default)");
            let name = line
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .to_string();
            let channel = ToolchainChannel::parse(&name);
            Toolchain {
                name,
                channel,
                is_default,
            }
        })
        .collect()
}

/// Parse `rustup show active-toolchain` output, e.g.
/// `stable-x86_64-pc-windows-msvc (default)`.
pub fn parse_active_toolchain(output: &str) -> Option<String> {
    output
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().next())
        .map(str::to_string)
}

/// Detect toolchains by invoking rustup. Returns defaults on failure so the
/// IDE still opens on machines without rustup.
pub fn detect(project_dir: Option<&Path>) -> ToolchainReport {
    let run = |args: &[&str]| -> Option<String> {
        let mut cmd = Command::new("rustup");
        cmd.args(args);
        if let Some(dir) = project_dir {
            cmd.current_dir(dir);
        }
        cmd.output().ok().map(|out| {
            String::from_utf8_lossy(&out.stdout).into_owned()
        })
    };

    let installed = run(&["toolchain", "list"])
        .map(|out| parse_toolchain_list(&out))
        .unwrap_or_default();
    let active = run(&["show", "active-toolchain"]).and_then(|out| parse_active_toolchain(&out));
    let targets = run(&["target", "list", "--installed"])
        .map(|out| {
            out.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    ToolchainReport {
        active,
        installed,
        targets,
    }
}

/// Errors from toolchain management.
#[derive(Debug, thiserror::Error)]
pub enum ToolchainError {
    #[error("rustup failed: {0}")]
    CommandFailed(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    TomlDeserialize(#[from] toml::de::Error),
    #[error(transparent)]
    TomlSerialize(#[from] toml::ser::Error),
    #[error("unexpected configuration structure in {0}")]
    InvalidConfig(String),
}

fn run_rustup(dir: Option<&Path>, args: &[&str]) -> Result<String, ToolchainError> {
    let mut command = Command::new("rustup");
    command.args(args);
    if let Some(dir) = dir {
        command.current_dir(dir);
    }
    let output = command.output()?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if output.status.success() {
        Ok(if stdout.trim().is_empty() { stderr } else { stdout })
    } else {
        Err(ToolchainError::CommandFailed(
            if stderr.trim().is_empty() {
                stdout.trim().to_string()
            } else {
                stderr.trim().to_string()
            },
        ))
    }
}

/// Install a toolchain channel (`stable`, `beta`, `nightly` or a version).
pub fn install_toolchain(channel: &str) -> Result<String, ToolchainError> {
    run_rustup(None, &["toolchain", "install", channel])
}

/// Make a toolchain the rustup default.
pub fn set_default_toolchain(name: &str) -> Result<String, ToolchainError> {
    run_rustup(None, &["default", name])
}

/// Add a compilation target to a toolchain (the default toolchain when None).
pub fn add_target(target: &str, toolchain: Option<&str>) -> Result<String, ToolchainError> {
    match toolchain {
        Some(name) => run_rustup(None, &["target", "add", target, "--toolchain", name]),
        None => run_rustup(None, &["target", "add", target]),
    }
}

/// Remove a compilation target from a toolchain.
pub fn remove_target(target: &str, toolchain: Option<&str>) -> Result<String, ToolchainError> {
    match toolchain {
        Some(name) => run_rustup(None, &["target", "remove", target, "--toolchain", name]),
        None => run_rustup(None, &["target", "remove", target]),
    }
}

/// All targets rustup knows about for a toolchain, with install state.
pub fn available_targets(
    toolchain: Option<&str>,
) -> Result<Vec<(String, bool)>, ToolchainError> {
    let output = match toolchain {
        Some(name) => run_rustup(None, &["target", "list", "--toolchain", name])?,
        None => run_rustup(None, &["target", "list"])?,
    };
    Ok(output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| match line.strip_suffix(" (installed)") {
            Some(target) => (target.to_string(), true),
            None => (line.to_string(), false),
        })
        .collect())
}

/// Pin a toolchain channel for a project by updating `rust-toolchain.toml`.
///
/// Existing keys (components, targets, profile) are preserved.
pub fn pin_project_toolchain(
    project_root: &Path,
    channel: &str,
) -> Result<PathBuf, ToolchainError> {
    let path = project_root.join("rust-toolchain.toml");
    let mut value: toml::Value = if path.exists() {
        toml::from_str(&std::fs::read_to_string(&path)?)?
    } else {
        toml::Value::Table(Default::default())
    };
    let table = value
        .as_table_mut()
        .ok_or_else(|| ToolchainError::InvalidConfig(path.display().to_string()))?;
    let toolchain = table
        .entry("toolchain")
        .or_insert_with(|| toml::Value::Table(Default::default()));
    let toolchain = toolchain
        .as_table_mut()
        .ok_or_else(|| ToolchainError::InvalidConfig(path.display().to_string()))?;
    toolchain.insert("channel".into(), toml::Value::String(channel.to_string()));
    std::fs::write(&path, toml::to_string_pretty(&value)?)?;
    Ok(path)
}

/// Set (or clear) the build target for a project in `.cargo/config.toml`.
///
/// Existing Cargo configuration is preserved.
pub fn set_project_target(
    project_root: &Path,
    target: Option<&str>,
) -> Result<PathBuf, ToolchainError> {
    let dir = project_root.join(".cargo");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("config.toml");
    let mut value: toml::Value = if path.exists() {
        toml::from_str(&std::fs::read_to_string(&path)?)?
    } else {
        toml::Value::Table(Default::default())
    };
    let table = value
        .as_table_mut()
        .ok_or_else(|| ToolchainError::InvalidConfig(path.display().to_string()))?;
    let build = table
        .entry("build")
        .or_insert_with(|| toml::Value::Table(Default::default()));
    let build = build
        .as_table_mut()
        .ok_or_else(|| ToolchainError::InvalidConfig(path.display().to_string()))?;
    match target {
        Some(target) if !target.trim().is_empty() => {
            build.insert("target".into(), toml::Value::String(target.trim().to_string()));
        }
        _ => {
            build.remove("target");
        }
    }
    std::fs::write(&path, toml::to_string_pretty(&value)?)?;
    Ok(path)
}

/// The build target configured for a project, if any.
pub fn project_target(project_root: &Path) -> Option<String> {
    let path = project_root.join(".cargo").join("config.toml");
    let raw = std::fs::read_to_string(path).ok()?;
    let value: toml::Value = toml::from_str(&raw).ok()?;
    value
        .get("build")?
        .get("target")?
        .as_str()
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_toolchain_list() {
        let output = "stable-x86_64-pc-windows-msvc (default)\n\
                      nightly-x86_64-pc-windows-msvc\n\
                      1.80.0-x86_64-pc-windows-msvc\n";
        let toolchains = parse_toolchain_list(output);
        assert_eq!(toolchains.len(), 3);
        assert_eq!(toolchains[0].channel, ToolchainChannel::Stable);
        assert!(toolchains[0].is_default);
        assert_eq!(toolchains[1].channel, ToolchainChannel::Nightly);
        assert_eq!(toolchains[2].channel, ToolchainChannel::Custom);
    }

    #[test]
    fn parses_active_toolchain() {
        assert_eq!(
            parse_active_toolchain("nightly-x86_64-pc-windows-msvc (default)\n"),
            Some("nightly-x86_64-pc-windows-msvc".into())
        );
        assert_eq!(parse_active_toolchain(""), None);
    }

    #[test]
    fn pins_project_toolchain_preserving_components() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("rust-toolchain.toml"),
            "[toolchain]\nchannel = \"stable\"\ncomponents = [\"rustfmt\"]\n",
        )
        .unwrap();
        let path = pin_project_toolchain(dir.path(), "nightly").unwrap();
        let raw = std::fs::read_to_string(path).unwrap();
        assert!(raw.contains("channel = \"nightly\""), "raw: {raw}");
        assert!(raw.contains("rustfmt"), "components must be preserved: {raw}");
    }

    #[test]
    fn sets_and_clears_project_target() {
        let dir = tempfile::tempdir().unwrap();
        set_project_target(dir.path(), Some("x86_64-unknown-none")).unwrap();
        assert_eq!(
            project_target(dir.path()).as_deref(),
            Some("x86_64-unknown-none")
        );
        set_project_target(dir.path(), None).unwrap();
        assert_eq!(project_target(dir.path()), None);
    }
}
