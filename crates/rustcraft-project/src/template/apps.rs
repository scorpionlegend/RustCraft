//! Application templates: CLI, desktop (Slint), library, web service and game.

use std::path::Path;

use super::{TemplateError, fill, package_manifest, write_file};

pub(super) fn cli(root: &Path, name: &str) -> Result<(), TemplateError> {
    let manifest = package_manifest(
        name,
        "clap = { version = \"4.6\", features = [\"derive\"] }",
        "",
    );
    write_file(root, "Cargo.toml", &manifest)?;
    write_file(
        root,
        "src/main.rs",
        &fill(
            r#"use std::path::PathBuf;

use clap::Parser;

/// __NAME__ - a command line application created with RustCraft.
#[derive(Parser, Debug)]
#[command(name = "__NAME__", version, about)]
struct Args {
    /// Path to operate on.
    #[arg(default_value = ".")]
    path: PathBuf,

    /// Print more detail.
    #[arg(short, long)]
    verbose: bool,
}

fn main() {
    let args = Args::parse();
    if args.verbose {
        println!("inspecting {}", args.path.display());
    }
    match std::fs::metadata(&args.path) {
        Ok(meta) if meta.is_dir() => println!("{} is a directory", args.path.display()),
        Ok(_) => println!("{} is a file", args.path.display()),
        Err(err) => {
            eprintln!("cannot access {}: {err}", args.path.display());
            std::process::exit(1);
        }
    }
}
"#,
            name,
        ),
    )?;
    write_readme(
        root,
        name,
        "A command line application.",
        "cargo run -- . --verbose",
    )
}

pub(super) fn desktop(root: &Path, name: &str) -> Result<(), TemplateError> {
    let manifest = format!(
        r#"[package]
name = "{name}"
version = "0.1.0"
edition = "2024"

[dependencies]
slint = "1.19"

[build-dependencies]
slint-build = "1.19"
"#
    );
    write_file(root, "Cargo.toml", &manifest)?;
    write_file(
        root,
        "build.rs",
        "fn main() {\n    slint_build::compile(\"ui/app.slint\").expect(\"Slint build failed\");\n}\n",
    )?;
    write_file(
        root,
        "src/main.rs",
        r#"slint::include_modules!();

fn main() -> Result<(), slint::PlatformError> {
    let window = AppWindow::new()?;
    window.run()
}
"#,
    )?;
    write_file(
        root,
        "ui/app.slint",
        &fill(
            r#"export component AppWindow inherits Window {
    title: "__NAME__";
    width: 900px;
    height: 600px;

    Rectangle {
        background: #1c1d21;

        VerticalLayout {
            alignment: center;
            padding: 24px;

            Text {
                text: "Hello from __NAME__";
                color: #e8e8ea;
                font-size: 24px;
                horizontal-alignment: center;
            }
        }
    }
}
"#,
            name,
        ),
    )?;
    write_readme(
        root,
        name,
        "A native desktop application built with Slint.",
        "cargo run",
    )
}

pub(super) fn library(root: &Path, name: &str) -> Result<(), TemplateError> {
    let manifest = package_manifest(name, "", "");
    write_file(root, "Cargo.toml", &manifest)?;

    let ident = name.replace('-', "_");
    let source = fill(
        r#"//! __NAME__ - a reusable Rust library crate.
//!
//! # Example
//!
//! ```
//! assert_eq!(__IDENT__::add(2, 3), 5);
//! ```

/// Add two numbers.
///
/// # Examples
///
/// ```
/// assert_eq!(__IDENT__::add(2, 3), 5);
/// ```
pub fn add(left: i64, right: i64) -> i64 {
    left + right
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_numbers() {
        assert_eq!(add(2, 3), 5);
    }
}
"#,
        name,
    )
    .replace("__IDENT__", &ident);
    write_file(root, "src/lib.rs", &source)?;
    write_readme(root, name, "A reusable Rust library crate.", "cargo test")
}

pub(super) fn web_service(root: &Path, name: &str) -> Result<(), TemplateError> {
    let manifest = package_manifest(
        name,
        "axum = \"0.8\"\nanyhow = \"1\"\nserde_json = \"1\"\ntokio = { version = \"1\", features = [\"full\"] }",
        "",
    );
    write_file(root, "Cargo.toml", &manifest)?;
    write_file(
        root,
        "src/main.rs",
        &fill(
            r#"use axum::{Json, Router, routing::get};
use serde_json::{Value, json};
use tokio::net::TcpListener;

async fn index() -> &'static str {
    "__NAME__ is running"
}

async fn health() -> Json<Value> {
    Json(json!({ "status": "ok" }))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let app = Router::new()
        .route("/", get(index))
        .route("/health", get(health));

    let listener = TcpListener::bind("127.0.0.1:3000").await?;
    println!("listening on http://{}", listener.local_addr()?);
    axum::serve(listener, app).await?;
    Ok(())
}
"#,
            name,
        ),
    )?;
    write_readme(
        root,
        name,
        "An async HTTP service built with axum.",
        "cargo run  # then GET http://127.0.0.1:3000/health",
    )
}

pub(super) fn game(root: &Path, name: &str) -> Result<(), TemplateError> {
    let manifest = package_manifest(name, "macroquad = \"0.4\"", "");
    write_file(root, "Cargo.toml", &manifest)?;
    write_file(
        root,
        "src/main.rs",
        &fill(
            r#"use macroquad::prelude::*;

#[macroquad::main("__NAME__")]
async fn main() {
    let mut player = vec2(screen_width() / 2.0, screen_height() / 2.0);

    loop {
        let dt = get_frame_time();
        if is_key_down(KeyCode::Right) {
            player.x += 300.0 * dt;
        }
        if is_key_down(KeyCode::Left) {
            player.x -= 300.0 * dt;
        }
        if is_key_down(KeyCode::Down) {
            player.y += 300.0 * dt;
        }
        if is_key_down(KeyCode::Up) {
            player.y -= 300.0 * dt;
        }

        clear_background(Color::new(0.10, 0.10, 0.14, 1.0));
        draw_text("__NAME__", 20.0, 40.0, 32.0, WHITE);
        draw_circle(player.x, player.y, 16.0, GOLD);
        draw_text(
            "Arrow keys to move",
            20.0,
            screen_height() - 20.0,
            20.0,
            GRAY,
        );

        next_frame().await;
    }
}
"#,
            name,
        ),
    )?;
    write_readme(root, name, "A real-time game built with macroquad.", "cargo run")
}

pub(super) fn write_readme(
    root: &Path,
    name: &str,
    description: &str,
    run_command: &str,
) -> Result<(), TemplateError> {
    let readme = format!(
        "# {name}\n\n{description}\n\nCreated with RustCraft.\n\n```sh\n{run_command}\n```\n"
    );
    write_file(root, "README.md", &readme)
}
