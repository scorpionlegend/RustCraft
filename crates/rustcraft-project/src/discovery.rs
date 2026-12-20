//! Discovery of Rust projects from a directory.

use std::path::{Path, PathBuf};

use serde::Deserialize;

/// What kind of Cargo project a directory holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectKind {
    /// A single package.
    Package,
    /// A workspace that also has a root package.
    WorkspaceWithPackage,
    /// A workspace with no root package (members only).
    VirtualWorkspace,
}

impl ProjectKind {
    pub fn label(self) -> &'static str {
        match self {
            ProjectKind::Package => "Package",
            ProjectKind::WorkspaceWithPackage => "Workspace",
            ProjectKind::VirtualWorkspace => "Workspace",
        }
    }
}

/// Summary of the root `Cargo.toml`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ManifestInfo {
    pub package_name: Option<String>,
    pub edition: Option<String>,
    pub version: Option<String>,
    /// Raw member patterns from `[workspace] members`.
    pub members: Vec<String>,
}

impl ManifestInfo {
    pub fn display_name(&self) -> String {
        self.package_name
            .clone()
            .unwrap_or_else(|| "workspace".into())
    }
}

/// An opened Rust project.
#[derive(Clone, Debug)]
pub struct RustProject {
    pub root: PathBuf,
    pub kind: ProjectKind,
    pub manifest: ManifestInfo,
}

#[derive(Deserialize)]
struct RawManifest {
    package: Option<RawPackage>,
    workspace: Option<RawWorkspace>,
}

#[derive(Deserialize)]
struct RawPackage {
    name: Option<String>,
    edition: Option<String>,
    version: Option<String>,
}

#[derive(Deserialize)]
struct RawWorkspace {
    #[serde(default)]
    members: Vec<String>,
}

impl RustProject {
    /// Inspect `root`; fails when it has no readable `Cargo.toml`.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self, ProjectError> {
        let root = root.into();
        let manifest_path = root.join("Cargo.toml");
        let raw = std::fs::read_to_string(&manifest_path).map_err(|_| {
            ProjectError::NotARustProject {
                path: root.clone(),
            }
        })?;
        let parsed: RawManifest =
            toml::from_str(&raw).map_err(|source| ProjectError::InvalidManifest {
                path: manifest_path,
                source,
            })?;

        let manifest = ManifestInfo {
            package_name: parsed.package.as_ref().and_then(|p| p.name.clone()),
            edition: parsed.package.as_ref().and_then(|p| p.edition.clone()),
            version: parsed.package.as_ref().and_then(|p| p.version.clone()),
            members: parsed
                .workspace
                .as_ref()
                .map(|w| w.members.clone())
                .unwrap_or_default(),
        };

        let kind = match (parsed.package.is_some(), parsed.workspace.is_some()) {
            (true, true) => ProjectKind::WorkspaceWithPackage,
            (false, true) => ProjectKind::VirtualWorkspace,
            _ => ProjectKind::Package,
        };

        Ok(Self {
            root,
            kind,
            manifest,
        })
    }

    /// Directory of the manifest.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Name shown in the explorer and status bar.
    pub fn display_name(&self) -> String {
        match &self.manifest.package_name {
            Some(name) => name.clone(),
            None => self
                .root
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "workspace".into()),
        }
    }

    /// Whether this is a multi-crate workspace.
    pub fn is_workspace(&self) -> bool {
        matches!(
            self.kind,
            ProjectKind::WorkspaceWithPackage | ProjectKind::VirtualWorkspace
        )
    }
}

/// Project discovery errors.
#[derive(Debug, thiserror::Error)]
pub enum ProjectError {
    #[error("no Cargo.toml found in {path}")]
    NotARustProject { path: PathBuf },
    #[error("invalid Cargo.toml at {path}: {source}")]
    InvalidManifest {
        path: PathBuf,
        source: toml::de::Error,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_package_manifest() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("Cargo.toml"),
            r#"
[package]
name = "demo-app"
version = "0.2.0"
edition = "2024"
"#,
        )
        .unwrap();
        let project = RustProject::open(dir.path()).unwrap();
        assert_eq!(project.kind, ProjectKind::Package);
        assert_eq!(project.display_name(), "demo-app");
        assert!(!project.is_workspace());
    }

    #[test]
    fn discovers_virtual_workspace() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("Cargo.toml"),
            r#"
[workspace]
members = ["crates/a", "crates/b"]
resolver = "3"
"#,
        )
        .unwrap();
        let project = RustProject::open(dir.path()).unwrap();
        assert_eq!(project.kind, ProjectKind::VirtualWorkspace);
        assert!(project.is_workspace());
        assert_eq!(project.manifest.members.len(), 2);
    }

    #[test]
    fn rejects_non_rust_directory() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            RustProject::open(dir.path()),
            Err(ProjectError::NotARustProject { .. })
        ));
    }
}
