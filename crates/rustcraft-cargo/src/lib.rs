//! Cargo integration for RustCraft.
//!
//! [`runner`] executes cargo commands with streamed output and parses
//! `--message-format=json` into structured diagnostics; [`diagnostics`]
//! defines the diagnostic model; [`ansi`] strips terminal color codes.

pub mod ansi;
pub mod diagnostics;
pub mod runner;
pub mod test_results;

pub use diagnostics::{CargoDiagnostic, DiagnosticSeverity};
pub use runner::{
    CargoError, CargoEvent, CargoOutcome, CargoRequest, CargoRunner, CargoSubcommand, OutputStream,
};
pub use test_results::{TestSummary, parse_test_output};
