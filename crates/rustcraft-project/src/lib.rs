//! Rust project management for RustCraft.
//!
//! * [`discovery`] inspects a directory and describes the Cargo package or
//!   workspace it contains.
//! * [`file_tree`] scans project files for the explorer, skipping build output.
//! * [`template`] powers the New Project wizard, including first-class engine
//!   projects (library, binary or multi-crate workspace).
//! * [`toolchain`] detects installed Rust toolchains through rustup.

pub mod bundle;
pub mod discovery;
pub mod file_tree;
pub mod template;
pub mod toolchain;

pub use bundle::{
    ARCHIVE_EXTENSION, BundleError, BundleManifest, export_project, import_project, read_manifest,
};
pub use discovery::{ManifestInfo, ProjectKind, RustProject};
pub use file_tree::{FileEntry, scan_file_tree};
pub use template::{
    CreateProjectRequest, EngineArch, ProjectCategory, create_project, template_preview,
};
