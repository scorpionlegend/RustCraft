//! Virtual Cargo workspace template.

use std::path::Path;

use super::{TemplateError, fill, write_file};
use super::apps::write_readme;

pub(super) fn create(root: &Path, name: &str) -> Result<(), TemplateError> {
    write_file(
        root,
        "Cargo.toml",
        &r#"[workspace]
members = ["crates/__NAME__-core", "crates/__NAME__-app"]
resolver = "3"

[workspace.package]
version = "0.1.0"
edition = "2024"
"#
        .replace("__NAME__", name),
    )?;

    let core_name = format!("{name}-core");
    let core_root = root.join("crates").join(format!("{name}-core"));
    write_file(
        &core_root,
        "Cargo.toml",
        &format!(
            r#"[package]
name = "{core_name}"
version.workspace = true
edition.workspace = true
"#
        ),
    )?;
    write_file(
        &core_root,
        "src/lib.rs",
        &fill(
            r#"//! Shared library for __NAME__.
//!
//! Put domain logic here and keep binaries thin.

/// Greeting used by the application crate.
pub fn greeting() -> String {
    "Hello from __NAME__!".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greets() {
        assert!(greeting().contains("__NAME__"));
    }
}
"#,
            name,
        ),
    )?;

    let app_root = root.join("crates").join(format!("{name}-app"));
    write_file(
        &app_root,
        "Cargo.toml",
        &format!(
            r#"[package]
name = "{name}-app"
version.workspace = true
edition.workspace = true

[dependencies]
{core_name} = {{ path = "../{core_name}" }}
"#
        ),
    )?;
    write_file(
        &app_root,
        "src/main.rs",
        &format!(
            "fn main() {{\n    println!(\"{{}}\", {core_ident}::greeting());\n}}\n",
            core_ident = core_name.replace('-', "_")
        ),
    )?;

    write_readme(
        root,
        name,
        "A Cargo workspace with a shared core library and an application binary.",
        &format!("cargo run -p {name}-app"),
    )
}
