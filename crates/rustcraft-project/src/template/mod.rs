//! Project creation wizard: categories, validation and template dispatch.
//!
//! Templates are plain Rust source trees written to disk. Every generated
//! project is a normal Cargo project that the user can build immediately.
//! Engine projects are first-class: they can be a library crate, a binary
//! application or a multi-crate workspace.

mod apps;
mod engine;
mod extension;
mod systems;
mod workspace;

use std::path::{Path, PathBuf};

/// Categories offered by the New Project wizard.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProjectCategory {
    Cli,
    Desktop,
    Library,
    Engine,
    OsKernel,
    WebService,
    Embedded,
    Game,
    Workspace,
    Extension,
}

impl ProjectCategory {
    /// All categories in wizard display order.
    pub const ALL: [ProjectCategory; 10] = [
        ProjectCategory::Cli,
        ProjectCategory::Desktop,
        ProjectCategory::Library,
        ProjectCategory::Engine,
        ProjectCategory::OsKernel,
        ProjectCategory::WebService,
        ProjectCategory::Embedded,
        ProjectCategory::Game,
        ProjectCategory::Workspace,
        ProjectCategory::Extension,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ProjectCategory::Cli => "CLI Application",
            ProjectCategory::Desktop => "Desktop Application",
            ProjectCategory::Library => "Library / Crate",
            ProjectCategory::Engine => "Rust Engine",
            ProjectCategory::OsKernel => "Operating System / Kernel",
            ProjectCategory::WebService => "Web Application / Service",
            ProjectCategory::Embedded => "Embedded Application",
            ProjectCategory::Game => "Game",
            ProjectCategory::Workspace => "Cargo Workspace",
            ProjectCategory::Extension => "RustCraft Extension",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            ProjectCategory::Cli => "Command line tool with argument parsing.",
            ProjectCategory::Desktop => "Native desktop app built with Slint.",
            ProjectCategory::Library => "Reusable crate with a documented public API.",
            ProjectCategory::Engine => {
                "Modular engine (antivirus, firewall, drivers, benchmarking, ...) as a library, binary or workspace."
            }
            ProjectCategory::OsKernel => "no_std kernel skeleton targeting a bare-metal Triple.",
            ProjectCategory::WebService => "Async HTTP service using axum.",
            ProjectCategory::Embedded => "no_std firmware for Cortex-M microcontrollers.",
            ProjectCategory::Game => "Real-time game loop using macroquad.",
            ProjectCategory::Workspace => "Multi-crate Cargo workspace.",
            ProjectCategory::Extension => {
                "Scaffold for a future RustCraft extension (extension API not yet available)."
            }
        }
    }

    /// Whether this category offers engine architecture selection.
    pub fn supports_engine_arch(self) -> bool {
        matches!(self, ProjectCategory::Engine)
    }
}

/// How an engine project is structured.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EngineArch {
    /// One reusable library crate.
    #[default]
    Library,
    /// One executable with engine modules and a CLI harness.
    Binary,
    /// Multi-crate workspace: engine core + CLI.
    Workspace,
}

impl EngineArch {
    pub const ALL: [EngineArch; 3] =
        [EngineArch::Library, EngineArch::Binary, EngineArch::Workspace];

    pub fn label(self) -> &'static str {
        match self {
            EngineArch::Library => "Library crate",
            EngineArch::Binary => "Executable application",
            EngineArch::Workspace => "Multi-crate workspace",
        }
    }
}

/// Input for [`create_project`].
#[derive(Clone, Debug)]
pub struct CreateProjectRequest {
    /// Directory that will contain the new project folder.
    pub parent_dir: PathBuf,
    /// Project folder and package name, e.g. `my-engine`.
    pub name: String,
    pub category: ProjectCategory,
    /// Only used for [`ProjectCategory::Engine`].
    pub engine_arch: EngineArch,
}

impl CreateProjectRequest {
    pub fn new(
        parent_dir: impl Into<PathBuf>,
        name: impl Into<String>,
        category: ProjectCategory,
    ) -> Self {
        Self {
            parent_dir: parent_dir.into(),
            name: name.into(),
            category,
            engine_arch: EngineArch::default(),
        }
    }
}

/// Errors while creating a project.
#[derive(Debug, thiserror::Error)]
pub enum TemplateError {
    #[error("invalid project name '{0}': use letters, digits, '-' or '_', starting with a letter")]
    InvalidName(String),
    #[error("destination already exists: {0}")]
    AlreadyExists(PathBuf),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Validate a Cargo-style package name.
pub fn validate_package_name(name: &str) -> Result<(), TemplateError> {
    if name.is_empty() || name.len() > 64 {
        return Err(TemplateError::InvalidName(name.into()));
    }
    let mut chars = name.chars();
    let first = chars.next().expect("non-empty");
    if !first.is_ascii_alphabetic() {
        return Err(TemplateError::InvalidName(name.into()));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(TemplateError::InvalidName(name.into()));
    }
    Ok(())
}

/// Create the project and return the project root.
pub fn create_project(request: &CreateProjectRequest) -> Result<PathBuf, TemplateError> {
    let name = request.name.trim();
    validate_package_name(name)?;

    let root = request.parent_dir.join(name);
    if root.exists() {
        return Err(TemplateError::AlreadyExists(root));
    }
    std::fs::create_dir_all(&root)?;

    match request.category {
        ProjectCategory::Cli => apps::cli(&root, name)?,
        ProjectCategory::Desktop => apps::desktop(&root, name)?,
        ProjectCategory::Library => apps::library(&root, name)?,
        ProjectCategory::WebService => apps::web_service(&root, name)?,
        ProjectCategory::Game => apps::game(&root, name)?,
        ProjectCategory::Engine => engine::create(&root, name, request.engine_arch)?,
        ProjectCategory::OsKernel => systems::kernel(&root, name)?,
        ProjectCategory::Embedded => systems::embedded(&root, name)?,
        ProjectCategory::Workspace => workspace::create(&root, name)?,
        ProjectCategory::Extension => extension::create(&root, name)?,
    }

    write_file(&root, ".gitignore", "/target\n**/*.rs.bk\n")?;
    Ok(root)
}

/// Files and folders a template creates, relative to the project root.
///
/// The template is generated in a temporary directory and removed again, so
/// the preview always matches what [`create_project`] really writes.
pub fn template_preview(
    category: ProjectCategory,
    engine_arch: EngineArch,
) -> Result<Vec<String>, TemplateError> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    let unique = format!(
        "rustcraft-preview-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    );
    let base = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(&base)?;

    let request = CreateProjectRequest {
        parent_dir: base.clone(),
        name: "preview-project".into(),
        category,
        engine_arch,
    };
    let result = create_project(&request);

    let files = match &result {
        Ok(root) => walkdir::WalkDir::new(root)
            .min_depth(1)
            .into_iter()
            .filter_map(Result::ok)
            .map(|entry| {
                let relative = entry
                    .path()
                    .strip_prefix(root)
                    .unwrap_or(entry.path())
                    .to_string_lossy()
                    .replace('\\', "/");
                if entry.file_type().is_dir() {
                    format!("{relative}/")
                } else {
                    relative
                }
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    let _ = std::fs::remove_dir_all(&base);
    result?;
    Ok(files)
}

/// Write `content` to `root/relative`, creating parent directories.
fn write_file(root: &Path, relative: &str, content: &str) -> Result<(), TemplateError> {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, content)?;
    Ok(())
}

/// Replace the `__NAME__` placeholder in template text.
fn fill(content: &str, name: &str) -> String {
    content.replace("__NAME__", name)
}

/// A standard package manifest.
fn package_manifest(name: &str, dependencies: &str, extra: &str) -> String {
    format!(
        r#"[package]
name = "{name}"
version = "0.1.0"
edition = "2024"

[dependencies]
{dependencies}
{extra}"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_names() {
        assert!(validate_package_name("my-engine").is_ok());
        assert!(validate_package_name("engine_2").is_ok());
        assert!(validate_package_name("").is_err());
        assert!(validate_package_name("2fast").is_err());
        assert!(validate_package_name("bad name").is_err());
        assert!(validate_package_name("bad/name").is_err());
    }

    #[test]
    fn creates_cli_project() {
        let dir = tempfile::tempdir().unwrap();
        let request =
            CreateProjectRequest::new(dir.path(), "hello-cli", ProjectCategory::Cli);
        let root = create_project(&request).unwrap();

        assert!(root.join("Cargo.toml").exists());
        assert!(root.join("src/main.rs").exists());
        assert!(root.join("README.md").exists());
        let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
        assert!(manifest.contains("name = \"hello-cli\""));
        assert!(manifest.contains("edition = \"2024\""));
    }

    #[test]
    fn creates_engine_workspace_with_three_crates() {
        let dir = tempfile::tempdir().unwrap();
        let mut request =
            CreateProjectRequest::new(dir.path(), "guard-engine", ProjectCategory::Engine);
        request.engine_arch = EngineArch::Workspace;
        let root = create_project(&request).unwrap();

        assert!(root.join("Cargo.toml").exists());
        assert!(root.join("crates/engine-core/Cargo.toml").exists());
        assert!(root.join("crates/engine-cli/Cargo.toml").exists());
        let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
        assert!(manifest.contains("[workspace]"));
        assert!(manifest.contains("crates/engine-core"));
    }

    #[test]
    fn refuses_to_overwrite_existing_directory() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("taken")).unwrap();
        let request =
            CreateProjectRequest::new(dir.path(), "taken", ProjectCategory::Library);
        assert!(matches!(
            create_project(&request),
            Err(TemplateError::AlreadyExists(_))
        ));
    }

    #[test]
    fn creates_kernel_project_with_target_config() {
        let dir = tempfile::tempdir().unwrap();
        let request =
            CreateProjectRequest::new(dir.path(), "tiny-os", ProjectCategory::OsKernel);
        let root = create_project(&request).unwrap();
        assert!(root.join(".cargo/config.toml").exists());
        assert!(root.join("src/main.rs").exists());
    }

    #[test]
    fn creates_extension_scaffold() {
        let dir = tempfile::tempdir().unwrap();
        let request =
            CreateProjectRequest::new(dir.path(), "my-extension", ProjectCategory::Extension);
        let root = create_project(&request).unwrap();
        let source = std::fs::read_to_string(root.join("src/lib.rs")).unwrap();
        assert!(source.contains("my-extension"));
        assert!(source.contains("extension API is not available yet"));
    }

    #[test]
    fn only_engine_supports_architecture_selection() {
        assert!(ProjectCategory::Engine.supports_engine_arch());
        assert!(!ProjectCategory::Extension.supports_engine_arch());
        assert_eq!(ProjectCategory::ALL.len(), 10);
    }

    #[test]
    fn every_category_generates_a_complete_preview() {
        for category in ProjectCategory::ALL {
            let archs: &[EngineArch] = if category.supports_engine_arch() {
                &EngineArch::ALL
            } else {
                &[EngineArch::Library]
            };
            for &arch in archs {
                let files = template_preview(category, arch).unwrap();
                assert!(!files.is_empty(), "{category:?} produced no files");
                assert!(
                    files.iter().any(|f| f == "Cargo.toml"),
                    "{category:?} is missing Cargo.toml"
                );
                assert!(
                    files.iter().any(|f| f == ".gitignore"),
                    "{category:?} is missing .gitignore"
                );
            }
        }
    }
}
