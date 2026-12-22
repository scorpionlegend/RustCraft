//! Scaffold for a RustCraft plugin project.
//!
//! This template generates a plain, fully functional Rust library crate that
//! can be developed as a RustCraft plugin.

use std::path::Path;

use super::{TemplateError, apps::write_readme, fill, package_manifest, write_file};

pub(super) fn create(root: &Path, name: &str) -> Result<(), TemplateError> {
    write_file(root, "Cargo.toml", &package_manifest(name, "", ""))?;
    write_file(
        root,
        "src/lib.rs",
        &fill(
         r#"//! __NAME__ - scaffold for a RustCraft plugin.
//!
//! This is a regular Rust library crate: build it, test it and design its
//! plugin logic independently.
//!
//! Plugins will be subject to the same capability-based permission model
//! as agents (read files, edit files, run Cargo, ...), so keep side effects in
//! clearly separated modules.

/// Name of this plugin.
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
         "Scaffold for a RustCraft plugin. Add the plugin API and package it as an .rcpx archive when it is ready.",
        "cargo test",
    )
}
