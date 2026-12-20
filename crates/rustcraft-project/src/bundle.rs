//! `.rcraft` - RustCraft project bundles.
//!
//! An `.rcraft` file is a compressed (ZIP/deflate) archive of a Rust project
//! plus a `rustcraft.ron` manifest written in RON (Rusty Object Notation):
//!
//! ```ron
//! (
//!     format: "rustcraft-project",
//!     version: 1,
//!     name: "my-app",
//!     root: "my-app",
//!     created_at_ms: 1700000000000,
//! )
//! ```
//!
//! Export skips build output and VCS metadata (`target/`, `.git/`,
//! `node_modules/`). Import is defensive: entries may not escape the chosen
//! destination (no absolute paths, drive letters or `..`) and extraction is
//! bounded to guard against zip bombs.

use std::{
    fs::File,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use walkdir::WalkDir;
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

/// File extension of a RustCraft project bundle.
pub const ARCHIVE_EXTENSION: &str = "rcraft";
/// Manifest file stored at the archive root.
pub const MANIFEST_NAME: &str = "rustcraft.ron";
/// Value of [`BundleManifest::format`].
pub const FORMAT_NAME: &str = "rustcraft-project";
/// Current manifest format version.
pub const FORMAT_VERSION: u32 = 1;

/// Directories excluded from exported bundles.
pub const EXCLUDED_DIRS: &[&str] = &["target", ".git", "node_modules"];

/// Maximum uncompressed bytes extracted from one bundle.
pub const MAX_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
/// Maximum number of archive entries extracted from one bundle.
pub const MAX_ENTRIES: usize = 50_000;

/// Metadata stored inside an `.rcraft` archive.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleManifest {
    /// Always [`FORMAT_NAME`].
    pub format: String,
    /// Manifest format version.
    pub version: u32,
    /// Project display name.
    pub name: String,
    /// Directory name created under the extraction destination.
    pub root: String,
    /// Creation time in milliseconds since the Unix epoch.
    pub created_at_ms: u64,
}

impl BundleManifest {
    /// Validate format marker and version.
    pub fn validate(&self) -> Result<(), BundleError> {
        if self.format != FORMAT_NAME {
            return Err(BundleError::InvalidManifest(format!(
                "not a RustCraft project bundle (format '{}')",
                self.format
            )));
        }
        if self.version > FORMAT_VERSION {
            return Err(BundleError::InvalidManifest(format!(
                "bundle version {} is newer than supported version {}",
                self.version, FORMAT_VERSION
            )));
        }
        Ok(())
    }
}

/// Errors from bundle operations.
#[derive(Debug, thiserror::Error)]
pub enum BundleError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("zip error: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("invalid bundle: {0}")]
    InvalidManifest(String),
    #[error("unsafe path in bundle: {0}")]
    UnsafePath(String),
    #[error("bundle exceeds extraction limits")]
    TooLarge,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Make a project name usable as a folder name.
fn sanitize_dir_name(name: &str) -> String {
    let cleaned: String = name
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
        "project".into()
    } else {
        cleaned
    }
}

/// Normalize a path from an archive entry and reject anything that could
/// escape the extraction root.
fn safe_relative_path(raw: &str) -> Result<PathBuf, BundleError> {
    let normalized = raw.replace('\\', "/");
    let mut out = PathBuf::new();
    for component in Path::new(&normalized).components() {
        match component {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(BundleError::UnsafePath(raw.to_string()));
            }
        }
    }
    if out.as_os_str().is_empty() {
        return Err(BundleError::UnsafePath(raw.to_string()));
    }
    Ok(out)
}

/// Write `project_root` as an `.rcraft` bundle to `archive_path`.
///
/// Returns the manifest that was embedded.
pub fn export_project(
    project_root: &Path,
    archive_path: &Path,
) -> Result<BundleManifest, BundleError> {
    let project_root = std::fs::canonicalize(project_root)?;
    if !project_root.is_dir() {
        return Err(BundleError::InvalidManifest(format!(
            "not a directory: {}",
            project_root.display()
        )));
    }

    let name = project_root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "project".into());
    let manifest = BundleManifest {
        format: FORMAT_NAME.into(),
        version: FORMAT_VERSION,
        name: name.clone(),
        root: sanitize_dir_name(&name),
        created_at_ms: now_ms(),
    };

    let file = File::create(archive_path)?;
    let mut writer = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    writer.start_file(MANIFEST_NAME, options)?;
    let manifest_ron = ron::ser::to_string_pretty(&manifest, ron::ser::PrettyConfig::default())
        .map_err(|err| BundleError::InvalidManifest(err.to_string()))?;
    writer.write_all(manifest_ron.as_bytes())?;

    let walker = WalkDir::new(&project_root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            if entry.depth() == 0 {
                return true;
            }
            let file_name = entry.file_name().to_string_lossy();
            if entry.file_type().is_dir() {
                !EXCLUDED_DIRS.contains(&file_name.as_ref())
            } else {
                true
            }
        });

    for entry in walker.filter_map(Result::ok) {
        if entry.depth() == 0 || entry.file_type().is_symlink() {
            continue;
        }
        let relative = entry
            .path()
            .strip_prefix(&project_root)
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

    writer.finish()?;
    Ok(manifest)
}

/// Read and validate the manifest of an `.rcraft` bundle.
pub fn read_manifest(archive_path: &Path) -> Result<BundleManifest, BundleError> {
    let file = File::open(archive_path)?;
    let mut archive = ZipArchive::new(file)?;
    let mut entry = archive.by_name(MANIFEST_NAME).map_err(|_| {
        BundleError::InvalidManifest(format!("missing {MANIFEST_NAME} in archive"))
    })?;
    let mut raw = String::new();
    entry.read_to_string(&mut raw)?;
    let manifest: BundleManifest = ron::from_str(&raw)
        .map_err(|err| BundleError::InvalidManifest(err.to_string()))?;
    manifest.validate()?;
    Ok(manifest)
}

/// Extract an `.rcraft` bundle into `destination` and return the project root.
///
/// The project is created at `destination/<manifest root>`, which must not
/// exist yet. On failure the partially extracted directory is removed.
pub fn import_project(archive_path: &Path, destination: &Path) -> Result<PathBuf, BundleError> {
    let manifest = read_manifest(archive_path)?;
    let root_dir = safe_relative_path(&manifest.root)?;

    std::fs::create_dir_all(destination)?;
    let destination = std::fs::canonicalize(destination)?;
    let target_root = destination.join(root_dir);
    if target_root.exists() {
        return Err(BundleError::InvalidManifest(format!(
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

fn extract_all(archive_path: &Path, target_root: &Path) -> Result<(), BundleError> {
    let file = File::open(archive_path)?;
    let mut archive = ZipArchive::new(file)?;
    let mut total_bytes: u64 = 0;
    let mut count = 0usize;

    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let raw_name = entry.name()?.to_string();
        if raw_name == MANIFEST_NAME {
            continue;
        }
        count += 1;
        if count > MAX_ENTRIES {
            return Err(BundleError::TooLarge);
        }

        let relative = safe_relative_path(&raw_name)?;
        let out_path = target_root.join(&relative);
        // Defense in depth: the joined path must stay under the root.
        if !out_path.starts_with(target_root) {
            return Err(BundleError::UnsafePath(raw_name));
        }

        if entry.is_dir() {
            std::fs::create_dir_all(&out_path)?;
            continue;
        }

        total_bytes = total_bytes.saturating_add(entry.size());
        if total_bytes > MAX_TOTAL_BYTES {
            return Err(BundleError::TooLarge);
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
    use zip::write::SimpleFileOptions;

    fn sample_project(root: &Path) {
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("target/debug")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join("empty_dir")).unwrap();
        std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() { println!(\"hi\"); }\n").unwrap();
        std::fs::write(root.join("target/debug/junk"), "junk").unwrap();
        std::fs::write(root.join(".git/config"), "git").unwrap();
    }

    #[test]
    fn roundtrips_a_project() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("demo");
        sample_project(&project);
        let archive = dir.path().join("demo.rcraft");

        let manifest = export_project(&project, &archive).unwrap();
        assert_eq!(manifest.name, "demo");
        assert_eq!(manifest.root, "demo");
        assert_eq!(manifest.format, FORMAT_NAME);

        let read = read_manifest(&archive).unwrap();
        assert_eq!(read, manifest);

        let dest = dir.path().join("extracted");
        let root = import_project(&archive, &dest).unwrap();
        assert_eq!(root, std::fs::canonicalize(dest.join("demo")).unwrap());
        assert_eq!(
            std::fs::read_to_string(root.join("src/main.rs")).unwrap(),
            "fn main() { println!(\"hi\"); }\n"
        );
        assert!(root.join("empty_dir").is_dir());
        assert!(!root.join("target").exists(), "build output must be excluded");
        assert!(!root.join(".git").exists(), "VCS metadata must be excluded");
    }

    #[test]
    fn refuses_to_overwrite_existing_project() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("demo");
        sample_project(&project);
        let archive = dir.path().join("demo.rcraft");
        export_project(&project, &archive).unwrap();

        let dest = dir.path().join("extracted");
        import_project(&archive, &dest).unwrap();
        assert!(matches!(
            import_project(&archive, &dest),
            Err(BundleError::InvalidManifest(_))
        ));
    }

    #[test]
    fn rejects_path_traversal_entries() {
        let dir = tempfile::tempdir().unwrap();
        let archive_path = dir.path().join("evil.rcraft");
        {
            let file = File::create(&archive_path).unwrap();
            let mut writer = ZipWriter::new(file);
            let options = SimpleFileOptions::default();
            writer.start_file(MANIFEST_NAME, options).unwrap();
            writer
                .write_all(
                    br#"(
                        format: "rustcraft-project",
                        version: 1,
                        name: "evil",
                        root: "evil",
                        created_at_ms: 0,
                    )"#,
                )
                .unwrap();
            writer.start_file("../../evil.txt", options).unwrap();
            writer.write_all(b"pwned").unwrap();
            writer.finish().unwrap();
        }

        let dest = dir.path().join("out");
        let result = import_project(&archive_path, &dest);
        assert!(matches!(result, Err(BundleError::UnsafePath(_))));
        assert!(!dir.path().join("evil.txt").exists());
        assert!(!dest.join("evil").exists(), "partial extraction is cleaned up");
    }

    #[test]
    fn rejects_absolute_and_drive_paths() {
        assert!(safe_relative_path("/etc/passwd").is_err());
        assert!(safe_relative_path(r"C:\Windows\system32").is_err());
        assert!(safe_relative_path("a/../b").is_err());
        assert!(safe_relative_path("a/b/c.rs").is_ok());
    }

    #[test]
    fn rejects_wrong_format() {
        let dir = tempfile::tempdir().unwrap();
        let archive_path = dir.path().join("wrong.rcraft");
        {
            let file = File::create(&archive_path).unwrap();
            let mut writer = ZipWriter::new(file);
            let options = SimpleFileOptions::default();
            writer.start_file(MANIFEST_NAME, options).unwrap();
            writer
                .write_all(
                    br#"(
                        format: "something-else",
                        version: 1,
                        name: "x",
                        root: "x",
                        created_at_ms: 0,
                    )"#,
                )
                .unwrap();
            writer.finish().unwrap();
        }
        let err = read_manifest(&archive_path).unwrap_err();
        assert!(matches!(err, BundleError::InvalidManifest(_)));
    }
}

