//! Structured diagnostics produced by cargo / rustc JSON messages.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Severity of a compiler diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Note,
    Help,
}

impl DiagnosticSeverity {
    pub fn parse(level: &str) -> Self {
        match level {
            "error" | "error: internal compiler error" => DiagnosticSeverity::Error,
            "warning" => DiagnosticSeverity::Warning,
            "help" | "failure-note" => DiagnosticSeverity::Help,
            _ => DiagnosticSeverity::Note,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DiagnosticSeverity::Error => "error",
            DiagnosticSeverity::Warning => "warning",
            DiagnosticSeverity::Note => "note",
            DiagnosticSeverity::Help => "help",
        }
    }
}

/// One diagnostic with its primary source location.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CargoDiagnostic {
    pub severity: DiagnosticSeverity,
    pub message: String,
    /// Primary file, if the diagnostic points at source.
    pub file: Option<PathBuf>,
    pub line: Option<u32>,
    pub column: Option<u32>,
    /// Compiler error code such as `E0308`.
    pub code: Option<String>,
    /// Full rendered message as printed by rustc.
    pub rendered: Option<String>,
}

impl CargoDiagnostic {
    /// Short summary like `error[E0308] at src/main.rs:10:5`.
    pub fn summary(&self) -> String {
        let mut out = self.severity.label().to_string();
        if let Some(code) = &self.code {
            out.push('[');
            out.push_str(code);
            out.push(']');
        }
        if let Some(file) = &self.file {
            out.push_str(" at ");
            out.push_str(&file.display().to_string());
            if let Some(line) = self.line {
                out.push(':');
                out.push_str(&line.to_string());
                if let Some(column) = self.column {
                    out.push(':');
                    out.push_str(&column.to_string());
                }
            }
        }
        out.push_str(" - ");
        out.push_str(self.message.lines().next().unwrap_or_default());
        out
    }
}
