//! Scaffold for a future RustCraft extension project.
//!
//! The extension API is not part of the initial release, so this template
//! generates a plain, fully functional Rust library crate that is documented
//! as extension-intent. It builds, tests and can be developed now; when the
//! extension API ships the crate can adopt it.

use std::path::Path;

use super::{TemplateError, apps::write_readme, fill, package_manifest, write_file};

pub(super) fn create(root: &Path, name: &str) -> Result<(), TemplateError> {
    write_file(root, "Cargo.toml", &package_manifest(name, "", ""))?;
    write_file(
        root,
        "src/lib.rs",
        &fill(
            r#"//! __NAME__ - scaffold for a future RustCraft extension.
//!
//! The RustCraft extension API is not available yet. This is a regular Rust
//! library crate: build it, test it and design its logic independently. When
//! the extension API ships, this crate can adopt it without restructuring.
//!
//! Extensions will be subject to the same capability-based permission model
//! as agents (read files, edit files, run Cargo, ...), so keep side effects in
//! clearly separated modules.

/// Name of this extension.
pub fn name() -> &'static str {
    "__NAME__"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_a_name() {
        assert_eq!(name(), "__NAME__");
    }
}
"#,
            name,
        ),
    )?;
    write_readme(
        root,
        name,
        "Scaffold for a future RustCraft extension. The extension API is not available yet, so this is a standalone Rust library for now.",
        "cargo test",
    )
}
