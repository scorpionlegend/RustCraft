//! Recently opened projects, persisted in RON (Rusty Object Notation).
//!
//! The list is machine-managed state, kept out of the user-editable TOML
//! configuration. It is capped and de-duplicated by path.

use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use crate::error::CoreError;

/// File name inside the RustCraft config directory.
pub const RECENTS_FILE_NAME: &str = "recent_projects.ron";
/// Maximum number of remembered projects.
pub const MAX_RECENT_PROJECTS: usize = 15;

/// One remembered project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentProject {
    pub path: PathBuf,
    pub name: String,
    pub opened_at_ms: u64,
}

/// The recent projects list, most recent first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentProjects {
    #[serde(default)]
    pub entries: Vec<RecentProject>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl RecentProjects {
    /// Load from `path`; a missing file yields an empty list.
    pub fn load(path: &Path) -> Result<Self, CoreError> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = std::fs::read_to_string(path)?;
        ron::from_str(&raw).map_err(|err| CoreError::InvalidConfig(err.to_string()))
    }

    /// Persist to `path`, creating parent directories.
    pub fn save(&self, path: &Path) -> Result<(), CoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let raw = ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .map_err(|err| CoreError::InvalidConfig(err.to_string()))?;
        std::fs::write(path, raw)?;
        Ok(())
    }

    /// Default location: `<config dir>/recent_projects.ron`.
    pub fn default_path() -> Option<PathBuf> {
        directories::ProjectDirs::from("dev", "rustcraft", "RustCraft")
            .map(|dirs| dirs.config_dir().join(RECENTS_FILE_NAME))
    }

    /// Remember `path` as most recent, de-duplicating and capping the list.
    pub fn record(&mut self, path: impl Into<PathBuf>, name: impl Into<String>) {
        let path = path.into();
        self.entries.retain(|entry| entry.path != path);
        self.entries.insert(
            0,
            RecentProject {
                path,
                name: name.into(),
                opened_at_ms: now_ms(),
            },
        );
        self.entries.truncate(MAX_RECENT_PROJECTS);
    }

    /// Forget one project.
    pub fn remove(&mut self, path: &Path) {
        self.entries.retain(|entry| entry.path != path);
    }

    /// Forget everything.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn entries(&self) -> &[RecentProject] {
        &self.entries
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_dedup_and_cap() {
        let mut recents = RecentProjects::default();
        recents.record("C:/work/a", "a");
        recents.record("C:/work/b", "b");
        recents.record("C:/work/a", "a again");

        assert_eq!(recents.entries().len(), 2);
        assert_eq!(recents.entries()[0].name, "a again");
        assert_eq!(recents.entries()[1].name, "b");

        for i in 0..MAX_RECENT_PROJECTS + 5 {
            recents.record(format!("C:/work/{i}"), format!("p{i}"));
        }
        assert_eq!(recents.entries().len(), MAX_RECENT_PROJECTS);
    }

    #[test]
    fn roundtrips_through_ron() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recent_projects.ron");

        let mut recents = RecentProjects::default();
        recents.record("C:/work/demo", "demo");
        recents.save(&path).unwrap();

        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(raw.contains("entries"), "RON output expected, got: {raw}");
        assert!(raw.contains("demo"), "project name expected, got: {raw}");

        let loaded = RecentProjects::load(&path).unwrap();
        assert_eq!(loaded, recents);
    }

    #[test]
    fn missing_file_is_empty_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let loaded = RecentProjects::load(&dir.path().join("nope.ron")).unwrap();
        assert!(loaded.is_empty());
    }

    #[test]
    fn remove_and_clear() {
        let mut recents = RecentProjects::default();
        recents.record("C:/a", "a");
        recents.record("C:/b", "b");
        recents.remove(Path::new("C:/a"));
        assert_eq!(recents.entries().len(), 1);
        recents.clear();
        assert!(recents.is_empty());
    }
}
