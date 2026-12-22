//! Finding installed plugin packages on disk.

use std::path::{Path, PathBuf};

use crate::{PLUGIN_EXTENSION, PluginManifest, package};

/// One `.rcpx` package found in the plugin directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledPackage {
    pub path: PathBuf,
    pub manifest: PluginManifest,
}

/// Outcome of scanning the plugin directory.
#[derive(Clone, Debug, Default)]
pub struct Discovery {
    pub packages: Vec<InstalledPackage>,
    /// Packages that could not be used, with the reason.
    pub failures: Vec<(PathBuf, String)>,
}

/// Scan `directory` for `.rcpx` packages and validate their manifests.
///
/// The directory is created when missing. A plugin id must be unique - later
/// copies are reported as failures instead of silently picking one.
pub fn discover(directory: &Path) -> Discovery {
    let mut discovery = Discovery::default();
    let _ = std::fs::create_dir_all(directory);
    let Ok(entries) = std::fs::read_dir(directory) else {
        return discovery;
    };
    let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case(PLUGIN_EXTENSION))
        })
        .collect();
    paths.sort();

    for path in paths {
        match package::read_manifest(&path) {
            Ok(manifest) => {
                if seen.insert(manifest.id.clone()) {
                    discovery.packages.push(InstalledPackage { path, manifest });
                } else {
                    discovery.failures.push((
                        path,
                        format!("duplicate plugin id '{}'", manifest.id),
                    ));
                }
            }
            Err(err) => discovery.failures.push((path, err.to_string())),
        }
    }
    discovery
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(id: &str) -> PluginManifest {
        PluginManifest {
            format: crate::FORMAT_NAME.into(),
            version: crate::FORMAT_VERSION,
            api_version: 1,
            id: id.into(),
            name: format!("Plugin {id}"),
            plugin_version: "0.1.0".into(),
            description: String::new(),
            capabilities: Vec::new(),
            library: Some("bin/demo.dll".into()),
        }
    }

    fn package(directory: &Path, name: &str, id: &str) {
        let archive = directory.join(format!("{name}.rcpx"));
        package::export_package(directory, &manifest(id), &archive).unwrap();
    }

    #[test]
    fn finds_and_validates_packages() {
        let dir = tempfile::tempdir().unwrap();
        package(dir.path(), "one", "com.example.one");
        package(dir.path(), "two", "com.example.two");
        std::fs::write(dir.path().join("notes.txt"), "ignored").unwrap();

        let discovery = discover(dir.path());
        assert_eq!(discovery.packages.len(), 2);
        assert!(discovery.failures.is_empty());
    }

    #[test]
    fn reports_broken_and_duplicate_packages() {
        let dir = tempfile::tempdir().unwrap();
        package(dir.path(), "one", "com.example.one");
        package(dir.path(), "one-copy", "com.example.one");
        std::fs::write(dir.path().join("broken.rcpx"), b"not a zip").unwrap();

        let discovery = discover(dir.path());
        assert_eq!(discovery.packages.len(), 1);
        assert_eq!(discovery.failures.len(), 2);
        assert!(
            discovery
                .failures
                .iter()
                .any(|(_, reason)| reason.contains("duplicate"))
        );
    }

    #[test]
    fn missing_directory_is_created_and_empty() {
        let dir = tempfile::tempdir().unwrap();
        let plugins = dir.path().join("plugins");
        let discovery = discover(&plugins);
        assert!(discovery.packages.is_empty());
        assert!(plugins.is_dir());
    }
}
