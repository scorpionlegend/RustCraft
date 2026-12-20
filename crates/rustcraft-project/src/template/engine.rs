//! Engine project templates: library, executable and multi-crate workspace.
//!
//! Engines are first-class projects in RustCraft. The generated skeleton is
//! deliberately architecture-neutral: a small [`Engine`] trait, a rule based
//! scanner implementation, and configuration - suitable starting points for
//! antivirus, firewall, driver, benchmarking or other reusable engines.

use std::path::Path;

use super::{
    EngineArch, TemplateError, apps::write_readme, fill, package_manifest, write_file,
};

pub(super) fn create(root: &Path, name: &str, arch: EngineArch) -> Result<(), TemplateError> {
    match arch {
        EngineArch::Library => library(root, name),
        EngineArch::Binary => binary(root, name),
        EngineArch::Workspace => workspace(root, name),
    }
}

fn library(root: &Path, name: &str) -> Result<(), TemplateError> {
    write_file(root, "Cargo.toml", &package_manifest(name, "", ""))?;
    write_core_modules(root, name)?;
    write_file(
        root,
        "src/lib.rs",
        &fill(
            r#"//! __NAME__ - a modular Rust engine.
//!
//! The engine is split into three concerns:
//!
//! * [`config`] - engine configuration and detection rules,
//! * [`engine`] - the [`Engine`] trait and report types,
//! * [`scanner`] - a rule based [`Scanner`] implementation.
//!
//! Implement [`Engine`] for your own analysis strategy, or extend the scanner
//! with new rule types.

pub mod config;
pub mod engine;
pub mod scanner;

pub use config::{EngineConfig, Rule, Severity};
pub use engine::{Engine, EngineReport, EngineVerdict, Finding};
pub use scanner::Scanner;
"#,
            name,
        ),
    )?;
    let ident = name.replace('-', "_");
    let test_source = r#"use __IDENT__::{Engine, EngineConfig, Rule, Scanner, Severity};

#[test]
fn flags_configured_signature() {
    let config = EngineConfig {
        rules: vec![Rule {
            id: "suspicious-marker".into(),
            pattern: "MALWARE_TEST".into(),
            severity: Severity::High,
        }],
        ..EngineConfig::default()
    };
    let mut scanner = Scanner::new(config);

    let report = scanner.analyze(b"harmless data");
    assert!(report.findings.is_empty());

    let report = scanner.analyze(b"prefix MALWARE_TEST suffix");
    assert_eq!(report.findings.len(), 1);
    assert_eq!(report.findings[0].rule, "suspicious-marker");
}
"#;
    write_file(
        root,
        "tests/engine_tests.rs",
        &test_source.replace("__IDENT__", &ident),
    )?;
    write_readme(
        root,
        name,
        "A modular Rust engine library. Implement the `Engine` trait for your own analysis strategy.",
        "cargo test",
    )
}

fn binary(root: &Path, name: &str) -> Result<(), TemplateError> {
    let manifest = package_manifest(
        name,
        "clap = { version = \"4.6\", features = [\"derive\"] }",
        "",
    );
    write_file(root, "Cargo.toml", &manifest)?;
    write_core_modules(root, name)?;
    write_file(root, "src/lib.rs", "pub mod config;\npub mod engine;\npub mod scanner;\n")?;
    write_file(
        root,
        "src/main.rs",
        &fill(
            r#"use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;

use __IDENT__::config::EngineConfig;
use __IDENT__::engine::{Engine, EngineVerdict};
use __IDENT__::scanner::Scanner;

/// __NAME__ - a modular Rust engine.
#[derive(Parser, Debug)]
#[command(name = "__NAME__", version, about)]
struct Args {
    /// Files to analyze.
    #[arg(required = true)]
    inputs: Vec<PathBuf>,

    /// Maximum input size in bytes.
    #[arg(long, default_value_t = 10 * 1024 * 1024)]
    max_input_bytes: usize,
}

fn main() -> ExitCode {
    let args = Args::parse();
    let config = EngineConfig {
        max_input_bytes: args.max_input_bytes,
        ..EngineConfig::default()
    };
    let mut scanner = Scanner::new(config);
    let mut flagged = false;

    for input in &args.inputs {
        match std::fs::read(input) {
            Ok(bytes) => {
                let report = scanner.analyze(&bytes);
                match &report.verdict {
                    EngineVerdict::Clean => {
                        println!("{}: clean ({} ms)", input.display(), report.elapsed.as_millis())
                    }
                    EngineVerdict::Flagged { reason } => {
                        flagged = true;
                        println!("{}: FLAGGED - {reason}", input.display());
                    }
                    EngineVerdict::Error(err) => {
                        flagged = true;
                        eprintln!("{}: error - {err}", input.display());
                    }
                }
            }
            Err(err) => {
                flagged = true;
                eprintln!("{}: cannot read - {err}", input.display());
            }
        }
    }

    if flagged { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}
"#,
            name,
        )
        .replace("__IDENT__", &name.replace('-', "_")),
    )?;
    write_readme(
        root,
        name,
        "A modular Rust engine executable with a CLI harness.",
        "cargo run -- Cargo.toml",
    )
}

fn workspace(root: &Path, name: &str) -> Result<(), TemplateError> {
    let manifest = format!(
        r#"[workspace]
members = ["crates/engine-core", "crates/engine-cli"]
resolver = "3"

[workspace.package]
version = "0.1.0"
edition = "2024"
"#
    );
    write_file(root, "Cargo.toml", &manifest)?;

    let core_root = root.join("crates/engine-core");
    let core_name = format!("{name}-core");
    write_file(
        &core_root,
        "Cargo.toml",
        &format!(
            r#"[package]
name = "{core_name}"
version.workspace = true
edition.workspace = true

[dependencies]
"#
        ),
    )?;
    write_core_modules(&core_root, name)?;
    write_file(
        &core_root,
        "src/lib.rs",
        &fill(
            r#"//! __NAME__ engine core.
//!
//! Reusable engine logic lives here so that multiple front-ends (CLI,
//! daemon, IDE integration) can share it.

pub mod config;
pub mod engine;
pub mod scanner;

pub use config::{EngineConfig, Rule, Severity};
pub use engine::{Engine, EngineReport, EngineVerdict, Finding};
pub use scanner::Scanner;
"#,
            name,
        ),
    )?;

    let ident = name.replace('-', "_");
    let cli_root = root.join("crates/engine-cli");
    write_file(
        &cli_root,
        "Cargo.toml",
        &format!(
            r#"[package]
name = "{name}-cli"
version.workspace = true
edition.workspace = true

[dependencies]
{core_name} = {{ path = "../engine-core" }}
clap = {{ version = "4.6", features = ["derive"] }}
"#
        ),
    )?;
    write_file(
        &cli_root,
        "src/main.rs",
        &format!(
            r#"use std::path::PathBuf;

use clap::Parser;
use {ident}_core::{{Engine, EngineConfig, EngineVerdict, Scanner}};

#[derive(Parser, Debug)]
#[command(name = "{name}-cli", version, about = "CLI front-end for the {name} engine")]
struct Args {{
    /// Files to analyze.
    #[arg(required = true)]
    inputs: Vec<PathBuf>,
}}

fn main() {{
    let args = Args::parse();
    let mut scanner = Scanner::new(EngineConfig::default());
    for input in &args.inputs {{
        match std::fs::read(input) {{
            Ok(bytes) => match scanner.analyze(&bytes).verdict {{
                EngineVerdict::Clean => println!("{{}}: clean", input.display()),
                EngineVerdict::Flagged {{ reason }} => {{
                    println!("{{}}: FLAGGED - {{reason}}", input.display())
                }}
                EngineVerdict::Error(err) => eprintln!("{{}}: error - {{err}}", input.display()),
            }},
            Err(err) => eprintln!("{{}}: cannot read - {{err}}", input.display()),
        }}
    }}
}}
"#
        ),
    )?;

    write_readme(
        root,
        name,
        "A multi-crate Rust engine workspace: `engine-core` library plus `engine-cli` front-end.",
        "cargo run -p {name}-cli -- Cargo.toml",
    )
}

/// Write `config.rs`, `engine.rs` and `scanner.rs` into `<root>/src`.
fn write_core_modules(root: &Path, name: &str) -> Result<(), TemplateError> {
    write_file(
        root,
        "src/config.rs",
        r#"//! Engine configuration and detection rules.

/// Severity assigned to a finding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Info,
    Low,
    Medium,
    High,
    Critical,
}

/// One detection rule.
#[derive(Clone, Debug)]
pub struct Rule {
    /// Stable rule identifier, e.g. `av.eicar-signature`.
    pub id: String,
    /// Byte pattern to search for (a real engine would parse a rule format).
    pub pattern: String,
    pub severity: Severity,
}

/// Engine configuration.
#[derive(Clone, Debug)]
pub struct EngineConfig {
    /// Inputs larger than this are rejected instead of analyzed.
    pub max_input_bytes: usize,
    /// Detection rules used by the default scanner.
    pub rules: Vec<Rule>,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            max_input_bytes: 10 * 1024 * 1024,
            rules: vec![
                Rule {
                    id: "example.eicar-like".into(),
                    pattern: "EICAR-STANDARD-ANTIVIRUS-TEST-FILE".into(),
                    severity: Severity::High,
                },
                Rule {
                    id: "example.suspicious-marker".into(),
                    pattern: "MALWARE_TEST".into(),
                    severity: Severity::Medium,
                },
            ],
        }
    }
}
"#,
    )?;

    write_file(
        root,
        "src/engine.rs",
        &fill(
            r#"//! Core engine abstraction shared by every analysis strategy.

use std::time::Duration;

use crate::config::Severity;

/// Outcome of analyzing one input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineVerdict {
    /// Nothing suspicious found.
    Clean,
    /// At least one rule matched.
    Flagged { reason: String },
    /// The input could not be analyzed.
    Error(String),
}

/// One detection produced by an engine.
#[derive(Clone, Debug)]
pub struct Finding {
    pub rule: String,
    pub severity: Severity,
    pub message: String,
}

/// Full result of one analysis.
#[derive(Clone, Debug)]
pub struct EngineReport {
    pub verdict: EngineVerdict,
    pub findings: Vec<Finding>,
    pub elapsed: Duration,
}

/// An analysis strategy.
///
/// Implement this trait for new engines (signature scanning, heuristics,
/// network filtering, benchmarking, ...). `__NAME__`'s CLI and future
/// front-ends depend only on this trait.
pub trait Engine: Send {
    /// Human readable engine name.
    fn name(&self) -> &str;

    /// Analyze one input and produce a report.
    fn analyze(&mut self, input: &[u8]) -> EngineReport;
}
"#,
            name,
        ),
    )?;

    write_file(
        root,
        "src/scanner.rs",
        r#"//! A rule based engine implementation.

use std::time::Instant;

use crate::{
    config::EngineConfig,
    engine::{Engine, EngineReport, EngineVerdict, Finding},
};

/// Byte-pattern scanner driven by [`EngineConfig::rules`].
pub struct Scanner {
    config: EngineConfig,
}

impl Scanner {
    pub fn new(config: EngineConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &EngineConfig {
        &self.config
    }
}

impl Engine for Scanner {
    fn name(&self) -> &str {
        "rule-scanner"
    }

    fn analyze(&mut self, input: &[u8]) -> EngineReport {
        let started = Instant::now();

        if input.len() > self.config.max_input_bytes {
            return EngineReport {
                verdict: EngineVerdict::Error(format!(
                    "input of {} bytes exceeds limit of {}",
                    input.len(),
                    self.config.max_input_bytes
                )),
                findings: Vec::new(),
                elapsed: started.elapsed(),
            };
        }

        let mut findings = Vec::new();
        for rule in &self.config.rules {
            if rule.pattern.is_empty() {
                continue;
            }
            let needle = rule.pattern.as_bytes();
            if input.windows(needle.len()).any(|window| window == needle) {
                findings.push(Finding {
                    rule: rule.id.clone(),
                    severity: rule.severity,
                    message: format!("matched rule '{}'", rule.id),
                });
            }
        }

        let verdict = if findings.is_empty() {
            EngineVerdict::Clean
        } else {
            let rules = findings
                .iter()
                .map(|f| f.rule.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            EngineVerdict::Flagged {
                reason: format!("matched {rules}"),
            }
        };

        EngineReport {
            verdict,
            findings,
            elapsed: started.elapsed(),
        }
    }
}
"#,
    )?;
    Ok(())
}
