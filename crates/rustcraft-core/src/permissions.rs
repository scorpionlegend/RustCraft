//! Capability-based, project-scoped permissions.
//!
//! Every operation an agent (built-in or external) wants to perform is
//! expressed as a [`Capability`]. The [`PermissionManager`] decides whether it
//! is allowed, requires user approval, or is denied, and it enforces that file
//! access stays inside the project root.

use std::{
    collections::BTreeMap,
    fmt,
    path::{Component, Path, PathBuf},
    sync::RwLock,
};

use serde::{Deserialize, Serialize};

use crate::error::CoreError;

/// A distinct operation an agent may request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    /// Read file contents inside the project.
    ReadFiles,
    /// Search file contents / names inside the project.
    SearchProject,
    /// Inspect Cargo manifests and configuration.
    InspectCargoConfig,
    /// Modify existing files.
    EditFiles,
    /// Add or remove dependencies in Cargo manifests.
    AddDependencies,
    /// Delete files.
    DeleteFiles,
    /// Execute arbitrary commands.
    ExecuteCommand,
    /// Run `cargo build` / `cargo check`.
    RunCargoBuild,
    /// Run `cargo test`.
    RunCargoTest,
    /// Fetch documentation (docs.rs, local rustdoc).
    AccessDocumentation,
}

impl Capability {
    /// All capabilities, in a stable display order.
    pub const ALL: [Capability; 10] = [
        Capability::ReadFiles,
        Capability::SearchProject,
        Capability::InspectCargoConfig,
        Capability::EditFiles,
        Capability::AddDependencies,
        Capability::DeleteFiles,
        Capability::ExecuteCommand,
        Capability::RunCargoBuild,
        Capability::RunCargoTest,
        Capability::AccessDocumentation,
    ];

    /// Human readable name, used in UI and permission prompts.
    pub fn label(self) -> &'static str {
        match self {
            Capability::ReadFiles => "Read files",
            Capability::SearchProject => "Search project",
            Capability::InspectCargoConfig => "Inspect Cargo configuration",
            Capability::EditFiles => "Edit files",
            Capability::AddDependencies => "Add dependencies",
            Capability::DeleteFiles => "Delete files",
            Capability::ExecuteCommand => "Execute commands",
            Capability::RunCargoBuild => "Run cargo build",
            Capability::RunCargoTest => "Run cargo test",
            Capability::AccessDocumentation => "Access documentation",
        }
    }
}

impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// How a capability is treated when requested.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionLevel {
    /// Executed without asking.
    Allow,
    /// The user must approve each request (the default for destructive work).
    #[default]
    Ask,
    /// Always refused.
    Deny,
}

/// The set of permission levels, one per capability.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PermissionRules {
    entries: BTreeMap<Capability, PermissionLevel>,
}

impl PermissionRules {
    /// Rules with the documented default policy.
    pub fn defaults() -> Self {
        use Capability::*;
        use PermissionLevel::{Allow, Ask};
        let entries = [
            (ReadFiles, Allow),
            (SearchProject, Allow),
            (InspectCargoConfig, Allow),
            (EditFiles, Ask),
            (AddDependencies, Ask),
            (DeleteFiles, Ask),
            (ExecuteCommand, Ask),
            (RunCargoBuild, Allow),
            (RunCargoTest, Allow),
            (AccessDocumentation, Allow),
        ]
        .into_iter()
        .collect();
        Self { entries }
    }

    /// Level for `capability`; unset capabilities require approval.
    pub fn get(&self, capability: Capability) -> PermissionLevel {
        self.entries
            .get(&capability)
            .copied()
            .unwrap_or_default()
    }

    /// Override the level of one capability.
    pub fn set(&mut self, capability: Capability, level: PermissionLevel) {
        self.entries.insert(capability, level);
    }

    /// Iterate over every capability with its effective level.
    pub fn iter(&self) -> impl Iterator<Item = (Capability, PermissionLevel)> + '_ {
        Capability::ALL
            .into_iter()
            .map(|c| (c, self.get(c)))
    }
}

/// Enforces [`PermissionRules`] and project-scoped path access.
#[derive(Debug)]
pub struct PermissionManager {
    root: PathBuf,
    rules: RwLock<PermissionRules>,
}

impl PermissionManager {
    /// Create a manager scoped to `root`.
    ///
    /// The root is canonicalized when possible so that `..` components and
    /// symlinks cannot be used to escape the project.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let root = std::fs::canonicalize(&root).unwrap_or(root);
        Self {
            root,
            rules: RwLock::new(PermissionRules::defaults()),
        }
    }

    /// The canonical project root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Current effective level for a capability.
    pub fn decide(&self, capability: Capability) -> PermissionLevel {
        self.rules
            .read()
            .expect("permission lock poisoned")
            .get(capability)
    }

    /// Replace the current rules (used when the user edits settings).
    pub fn set_rules(&self, rules: PermissionRules) {
        *self.rules.write().expect("permission lock poisoned") = rules;
    }

    /// Snapshot of the current rules.
    pub fn rules(&self) -> PermissionRules {
        self.rules
            .read()
            .expect("permission lock poisoned")
            .clone()
    }

    /// Check that `capability` may run now.
    ///
    /// `Allow` succeeds, `Ask` returns [`CoreError::ApprovalRequired`] and
    /// `Deny` returns [`CoreError::PermissionDenied`]. Callers that can prompt
    /// the user turn `ApprovalRequired` into a visible permission request.
    pub fn ensure(&self, capability: Capability) -> Result<(), CoreError> {
        match self.decide(capability) {
            PermissionLevel::Allow => Ok(()),
            PermissionLevel::Ask => Err(CoreError::ApprovalRequired { capability }),
            PermissionLevel::Deny => Err(CoreError::PermissionDenied { capability }),
        }
    }

    /// Resolve `path` and verify it stays inside the project root.
    ///
    /// Works for paths that do not exist yet (for example a file the agent is
    /// about to create): the deepest existing ancestor is canonicalized and the
    /// remaining components are normalized, rejecting `..` escapes.
    pub fn resolve_in_project(&self, path: impl AsRef<Path>) -> Result<PathBuf, CoreError> {
        let path = path.as_ref();
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.root.join(path)
        };

        let resolved = canonicalize_lenient(&absolute);
        if resolved.starts_with(&self.root) {
            Ok(resolved)
        } else {
            Err(CoreError::OutsideProject(path.to_path_buf()))
        }
    }
}

/// Canonicalize the existing prefix of `path` and normalize what remains.
fn canonicalize_lenient(path: &Path) -> PathBuf {
    let mut existing = path;
    let mut remainder: Vec<Component<'_>> = Vec::new();

    loop {
        if let Ok(canonical) = std::fs::canonicalize(existing) {
            let mut out = canonical;
            for component in remainder.iter().rev() {
                match component {
                    Component::ParentDir => {
                        out.pop();
                    }
                    Component::Normal(part) => out.push(part),
                    Component::CurDir => {}
                    Component::RootDir | Component::Prefix(_) => {
                        // A nested root can only appear at the start; ignore.
                    }
                }
            }
            return out;
        }
        match existing.parent() {
            Some(parent) => {
                remainder.push(
                    existing
                        .components()
                        .next_back()
                        .unwrap_or(Component::CurDir),
                );
                existing = parent;
            }
            None => return path.to_path_buf(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_policy_table() {
        let rules = PermissionRules::defaults();
        assert_eq!(rules.get(Capability::ReadFiles), PermissionLevel::Allow);
        assert_eq!(rules.get(Capability::EditFiles), PermissionLevel::Ask);
        assert_eq!(rules.get(Capability::DeleteFiles), PermissionLevel::Ask);
        assert_eq!(rules.get(Capability::RunCargoBuild), PermissionLevel::Allow);
        assert_eq!(rules.get(Capability::ExecuteCommand), PermissionLevel::Ask);
    }

    #[test]
    fn ensure_maps_levels_to_errors() {
        let dir = tempfile::tempdir().unwrap();
        let manager = PermissionManager::new(dir.path());
        assert!(manager.ensure(Capability::ReadFiles).is_ok());

        let err = manager.ensure(Capability::EditFiles).unwrap_err();
        assert!(matches!(
            err,
            CoreError::ApprovalRequired {
                capability: Capability::EditFiles
            }
        ));

        let mut rules = manager.rules();
        rules.set(Capability::EditFiles, PermissionLevel::Deny);
        manager.set_rules(rules);
        let err = manager.ensure(Capability::EditFiles).unwrap_err();
        assert!(matches!(
            err,
            CoreError::PermissionDenied {
                capability: Capability::EditFiles
            }
        ));
    }

    #[test]
    fn rejects_paths_outside_project() {
        let dir = tempfile::tempdir().unwrap();
        let manager = PermissionManager::new(dir.path());
        let inside = dir.path().join("src").join("main.rs");
        assert!(manager.resolve_in_project(&inside).is_ok());

        let escape = dir.path().join("..").join("evil.rs");
        assert!(matches!(
            manager.resolve_in_project(&escape),
            Err(CoreError::OutsideProject(_))
        ));

        let absolute_outside = if cfg!(windows) {
            PathBuf::from(r"C:\Windows\system32\drivers\etc\hosts")
        } else {
            PathBuf::from("/etc/passwd")
        };
        assert!(manager.resolve_in_project(&absolute_outside).is_err());
    }

    #[test]
    fn normalizes_non_existing_paths_inside_project() {
        let dir = tempfile::tempdir().unwrap();
        let manager = PermissionManager::new(dir.path());
        let new_file = dir.path().join("src").join("..").join("new_file.rs");
        let resolved = manager.resolve_in_project(&new_file).unwrap();
        assert!(resolved.starts_with(manager.root()));
        assert!(resolved.ends_with("new_file.rs"));
    }
}
