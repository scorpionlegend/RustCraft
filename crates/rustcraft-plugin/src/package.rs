//! `.rcpx` plugin packages.
//!
//! A plugin package is a compressed (ZIP/deflate) archive with a
//! `plugin.ron` manifest at its root:
//!
//! ```ron
//! (
//!     format: "rustcraft-plugin",
//!     version: 1,
//!     api_version: 1,
//!     id: "com.example.github-sync",
//!     name: "GitHub Sync",
//!     plugin_version: "0.1.0",
//!     description: "Opens GitHub issues from the IDE",
//!     capabilities: ["ReadFiles"],
//!     library: Some("bin/github_sync.dll"),
//! )
//! ```
//!
//! Reading is defensive: the manifest is validated (format marker, versions,
//! identity) and extraction refuses entries that could escape the destination
//! (absolute paths, drive letters, `..`) and is bounded against zip bombs.

use std::{
    fs::File,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use walkdir::WalkDir;
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

/// File extension of a plugin package.
pub const PLUGIN_EXTENSION: &str = "rcpx";
/// Manifest file stored at the archive root.
pub const MANIFEST_NAME: &str = "plugin.ron";
/// Value of [`PluginManifest::format`].
pub const FORMAT_NAME: &str = "rustcraft-plugin";
/// Current manifest format version.
pub const FORMAT_VERSION: u32 = 1;
/// Maximum uncompressed bytes extracted from one package.
pub const MAX_TOTAL_BYTES: u64 = 64 * 1024 * 1024;
/// Maximum number of archive entries extracted from one package.
pub const MAX_ENTRIES: usize = 4096;

/// Metadata stored inside a `.rcpx` archive.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginManifest {
    /// Always [`FORMAT_NAME`].
    pub format: String,
    /// Manifest format version.
    pub version: u32,
    /// Plugin API version the plugin was built against.
    pub api_version: u32,
    /// Stable identifier, e.g. `com.example.github-sync`.
    pub id: String,
    /// Display name.
    pub name: String,
    /// The plugin's own version, e.g. `0.1.0`.
    #[serde(default)]
    pub plugin_version: String,
    /// One-line description.
    #[serde(default)]
    pub description: String,
    /// Capabilities the plugin wants to use (granted by the permission rules).
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Relative path of the plugin's native library inside the package.
    #[serde(default)]
    pub library: Option<String>,
}

impl PluginManifest {
    /// Validate the format marker, version and identity.
    pub fn validate(&self) -> Result<(), PackageError> {
        if self.format != FORMAT_NAME {
            return Err(PackageError::InvalidManifest(format!(
                "not a RustCraft plugin package (format '{}')",
                self.format
            )));
        }
        if self.version > FORMAT_VERSION {
            return Err(PackageError::InvalidManifest(format!(
                "manifest version {} is newer than supported version {FORMAT_VERSION}",
                self.version
            )));
        }
        if self.id.trim().is_empty() || self.name.trim().is_empty() {
            return Err(PackageError::InvalidManifest(
                "plugins need a non-empty id and name".into(),
            ));
        }
        Ok(())
    }
}

/// Errors from plugin packages.
#[derive(Debug, thiserror::Error)]
pub enum PackageError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("zip error: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("invalid plugin package: {0}")]
    InvalidManifest(String),
    #[error("unsafe path in plugin package: {0}")]
    UnsafePath(String),
    #[error("plugin package exceeds extraction limits")]
    TooLarge,
}

/// Normalize an archive entry path, rejecting anything that could escape
/// the extraction root.
fn safe_relative_path(raw: &str) -> Result<PathBuf, PackageError> {
    let normalized = raw.replace('\\', "/");
    let mut out = PathBuf::new();
    for component in Path::new(&normalized).components() {
        match component {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(PackageError::UnsafePath(raw.to_string()));
            }
        }
    }
    if out.as_os_str().is_empty() {
        return Err(PackageError::UnsafePath(raw.to_string()));
    }
    Ok(out)
}

/// Folder name for an extracted plugin (`com.example.github-sync`).
pub fn package_dir_name(id: &str) -> String {
    let cleaned: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let cleaned = cleaned.trim_matches(|c| c == '.' || c == '-').to_string();
    if cleaned.is_empty() {
        "plugin".into()
    } else {
        cleaned
    }
}

/// Write `source_root` as a `.rcpx` package with `manifest`.
///
/// The manifest is always regenerated from `manifest`, so a stale
/// `plugin.ron` in `source_root` is ignored.
pub fn export_package(
    source_root: &Path,
    manifest: &PluginManifest,
    archive_path: &Path,
) -> Result<(), PackageError> {
    manifest.validate()?;
    let file = File::create(archive_path)?;
    let mut writer = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    writer.start_file(MANIFEST_NAME, options)?;
    let manifest_ron = ron::ser::to_string_pretty(manifest, ron::ser::PrettyConfig::default())
        .map_err(|err| PackageError::InvalidManifest(err.to_string()))?;
    writer.write_all(manifest_ron.as_bytes())?;

    if source_root.is_dir() {
        for entry in WalkDir::new(source_root)
            .follow_links(false)
            .into_iter()
            .filter_map(Result::ok)
        {
            if entry.depth() == 0 || entry.file_type().is_symlink() {
                continue;
            }
            let relative = entry
                .path()
                .strip_prefix(source_root)
                .unwrap_or(entry.path())
                .to_string_lossy()
                .replace('\\', "/");
            if relative == MANIFEST_NAME {
                continue;
            }
            if entry.file_type().is_dir() {
                writer.add_directory(format!("{relative}/"), options)?;
            } else if entry.file_type().is_file() {
                writer.start_file(&relative, options)?;
                let mut source = File::open(entry.path())?;
                std::io::copy(&mut source, &mut writer)?;
            }
        }
    }

    writer.finish()?;
    Ok(())
}

/// Read and validate the manifest of a `.rcpx` package.
pub fn read_manifest(archive_path: &Path) -> Result<PluginManifest, PackageError> {
    let file = File::open(archive_path)?;
    let mut archive = ZipArchive::new(file)?;
    let mut entry = archive.by_name(MANIFEST_NAME).map_err(|_| {
        PackageError::InvalidManifest(format!("missing {MANIFEST_NAME} in archive"))
    })?;
    let mut raw = String::new();
    entry.read_to_string(&mut raw)?;
    let manifest: PluginManifest =
        ron::from_str(&raw).map_err(|err| PackageError::InvalidManifest(err.to_string()))?;
    manifest.validate()?;
    Ok(manifest)
}

/// Extract a `.rcpx` package into `destination/<plugin id>`.
///
/// The target directory must not exist yet; a failed extraction is cleaned
/// up. Returns the extracted root.
pub fn extract_package(
    archive_path: &Path,
    destination: &Path,
) -> Result<PathBuf, PackageError> {
    let manifest = read_manifest(archive_path)?;
    let target_root = destination.join(package_dir_name(&manifest.id));
    if target_root.exists() {
        return Err(PackageError::InvalidManifest(format!(
            "destination already exists: {}",
            target_root.display()
        )));
    }
    std::fs::create_dir_all(&target_root)?;

    let result = extract_all(archive_path, &target_root);
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&target_root);
    }
    result?;
    Ok(target_root)
}

fn extract_all(archive_path: &Path, target_root: &Path) -> Result<(), PackageError> {
    let file = File::open(archive_path)?;
    let mut archive = ZipArchive::new(file)?;
    let mut total_bytes: u64 = 0;
    let mut count = 0usize;

    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let raw_name = entry.name()?.to_string();
        count += 1;
        if count > MAX_ENTRIES {
            return Err(PackageError::TooLarge);
        }

        let relative = safe_relative_path(&raw_name)?;
        let out_path = target_root.join(&relative);
        if !out_path.starts_with(target_root) {
            return Err(PackageError::UnsafePath(raw_name));
        }

        if entry.is_dir() {
            std::fs::create_dir_all(&out_path)?;
            continue;
        }

        total_bytes = total_bytes.saturating_add(entry.size());
        if total_bytes > MAX_TOTAL_BYTES {
            return Err(PackageError::TooLarge);
        }

        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut out = File::create(&out_path)?;
        std::io::copy(&mut entry, &mut out)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest() -> PluginManifest {
        PluginManifest {
            format: FORMAT_NAME.into(),
            version: FORMAT_VERSION,
            api_version: 1,
            id: "com.example.demo".into(),
            name: "Demo".into(),
            plugin_version: "0.1.0".into(),
            description: "test plugin".into(),
            capabilities: vec!["ReadFiles".into()],
            library: Some("bin/demo.dll".into()),
        }
    }

    #[test]
    fn roundtrips_a_package() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        std::fs::create_dir_all(source.join("bin")).unwrap();
        std::fs::write(source.join("bin/demo.dll"), b"not really a dll").unwrap();
        let archive = dir.path().join("demo.rcpx");

        export_package(&source, &manifest(), &archive).unwrap();
        assert_eq!(read_manifest(&archive).unwrap(), manifest());

        let root = extract_package(&archive, &dir.path().join("plugins")).unwrap();
        assert!(root.ends_with("com.example.demo"));
        assert_eq!(
            std::fs::read(root.join("bin/demo.dll")).unwrap(),
            b"not really a dll"
        );
    }

    #[test]
    fn rejects_wrong_format_and_version() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("bad.rcpx");
        let mut wrong = manifest();
        wrong.format = "something-else".into();
        export_package(dir.path(), &wrong, &archive).unwrap_err();

        let mut newer = manifest();
        newer.version = FORMAT_VERSION + 1;
        assert!(matches!(
            newer.validate(),
            Err(PackageError::InvalidManifest(_))
        ));

        let mut anonymous = manifest();
        anonymous.id.clear();
        assert!(matches!(
            anonymous.validate(),
            Err(PackageError::InvalidManifest(_))
        ));
    }

    #[test]
    fn rejects_path_traversal_entries() {
        let dir = tempfile::tempdir().unwrap();
        let archive_path = dir.path().join("evil.rcpx");
        {
            let file = File::create(&archive_path).unwrap();
            let mut writer = ZipWriter::new(file);
            let options = SimpleFileOptions::default();
            writer.start_file(MANIFEST_NAME, options).unwrap();
            let raw = ron::ser::to_string(&manifest()).unwrap();
            writer.write_all(raw.as_bytes()).unwrap();
            writer.start_file("../../evil.txt", options).unwrap();
            writer.write_all(b"pwned").unwrap();
            writer.finish().unwrap();
        }
        let dest = dir.path().join("plugins");
        assert!(matches!(
            extract_package(&archive_path, &dest),
            Err(PackageError::UnsafePath(_))
        ));
        assert!(!dir.path().join("evil.txt").exists());
        assert!(!dest.join("com.example.demo").exists(), "cleanup on failure");
    }

    #[test]
    fn refuses_to_overwrite_an_installed_plugin() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("demo.rcpx");
        export_package(dir.path(), &manifest(), &archive).unwrap();
        let dest = dir.path().join("plugins");
        extract_package(&archive, &dest).unwrap();
        assert!(matches!(
            extract_package(&archive, &dest),
            Err(PackageError::InvalidManifest(_))
        ));
    }

    #[test]
    fn safe_paths_reject_escapes() {
        assert!(safe_relative_path("/etc/passwd").is_err());
        assert!(safe_relative_path(r"C:\Windows\system32").is_err());
        assert!(safe_relative_path("a/../b").is_err());
        assert!(safe_relative_path("bin/demo.dll").is_ok());
    }
}
