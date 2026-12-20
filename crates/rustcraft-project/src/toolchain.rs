//! Rust toolchain detection through rustup.
//!
//! The IDE displays the active toolchain in the status bar and lets users pick
//! stable / beta / nightly per project (via `rust-toolchain.toml`) or globally.

use std::path::Path;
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
}
