//! Executing cargo commands with streamed output and structured diagnostics.

use std::{
    path::PathBuf,
    process::Stdio,
    time::{Duration, Instant},
};

use serde::Deserialize;
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, BufReader},
    process::Command,
    sync::mpsc,
};

use crate::{
    ansi,
    diagnostics::{CargoDiagnostic, DiagnosticSeverity},
};

/// Which stream a line came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputStream {
    Stdout,
    Stderr,
}

/// Cargo subcommands RustCraft drives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CargoSubcommand {
    Build,
    Check,
    Test,
    Run,
    Clippy,
    Fmt,
    FmtCheck,
    Doc,
    Clean,
    Bench,
}

impl CargoSubcommand {
    pub fn as_str(self) -> &'static str {
        match self {
            CargoSubcommand::Build => "build",
            CargoSubcommand::Check => "check",
            CargoSubcommand::Test => "test",
            CargoSubcommand::Run => "run",
            CargoSubcommand::Clippy => "clippy",
            CargoSubcommand::Fmt => "fmt",
            CargoSubcommand::FmtCheck => "fmt --check",
            CargoSubcommand::Doc => "doc",
            CargoSubcommand::Clean => "clean",
            CargoSubcommand::Bench => "bench",
        }
    }

    /// Whether the command understands `--message-format=json`.
    fn emits_json_messages(self) -> bool {
        matches!(
            self,
            CargoSubcommand::Build
                | CargoSubcommand::Check
                | CargoSubcommand::Test
                | CargoSubcommand::Clippy
                | CargoSubcommand::Doc
        )
    }
}

/// A cargo invocation.
#[derive(Clone, Debug)]
pub struct CargoRequest {
    pub subcommand: CargoSubcommand,
    /// Restrict to one workspace package.
    pub package: Option<String>,
    pub extra_args: Vec<String>,
}

impl CargoRequest {
    pub fn new(subcommand: CargoSubcommand) -> Self {
        Self {
            subcommand,
            package: None,
            extra_args: Vec::new(),
        }
    }

    pub fn package(mut self, package: impl Into<String>) -> Self {
        self.package = Some(package.into());
        self
    }

    pub fn arg(mut self, arg: impl Into<String>) -> Self {
        self.extra_args.push(arg.into());
        self
    }

    /// Full argument vector passed to `cargo`.
    pub fn to_args(&self) -> Vec<String> {
        let mut args: Vec<String> = self
            .subcommand
            .as_str()
            .split_whitespace()
            .map(str::to_string)
            .collect();
        if self.subcommand.emits_json_messages() {
            args.push("--message-format=json".into());
        }
        if let Some(package) = &self.package {
            args.push("-p".into());
            args.push(package.clone());
        }
        args.extend(self.extra_args.iter().cloned());
        args
    }
}

/// Streaming events produced while cargo runs.
#[derive(Clone, Debug)]
pub enum CargoEvent {
    Output {
        stream: OutputStream,
        line: String,
    },
    Diagnostic(CargoDiagnostic),
}

/// Final result of a cargo invocation.
#[derive(Clone, Debug)]
pub struct CargoOutcome {
    pub success: bool,
    pub exit_code: Option<i32>,
    pub diagnostics: Vec<CargoDiagnostic>,
    pub duration: Duration,
    /// Human readable command, e.g. `cargo build --message-format=json`.
    pub command_line: String,
}

/// Errors while starting or running cargo.
#[derive(Debug, thiserror::Error)]
pub enum CargoError {
    #[error("failed to start {command}: {source}")]
    Spawn {
        command: String,
        source: std::io::Error,
    },
    #[error("cargo I/O failed: {0}")]
    Io(#[from] std::io::Error),
}

/// Runs cargo commands in a project directory.
#[derive(Clone, Debug)]
pub struct CargoRunner {
    root: PathBuf,
}

impl CargoRunner {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &std::path::Path {
        &self.root
    }

    /// Run `request`, invoking `on_event` for each output line and diagnostic.
    ///
    /// The child process is killed if the returned future is dropped (for
    /// example when the user presses Stop in the UI).
    pub async fn run<F>(
        &self,
        request: &CargoRequest,
        mut on_event: F,
    ) -> Result<CargoOutcome, CargoError>
    where
        F: FnMut(CargoEvent),
    {
        let args = request.to_args();
        let command_line = format!("cargo {}", args.join(" "));

        let mut command = Command::new("cargo");
        command
            .current_dir(&self.root)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let started = Instant::now();
        let mut child = command.spawn().map_err(|source| CargoError::Spawn {
            command: "cargo".into(),
            source,
        })?;

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| CargoError::Io(std::io::Error::other("cargo stdout unavailable")))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| CargoError::Io(std::io::Error::other("cargo stderr unavailable")))?;

        let (tx, mut rx) = mpsc::unbounded_channel::<(OutputStream, String)>();
        let out_task = tokio::spawn(pump(stdout, OutputStream::Stdout, tx.clone()));
        let err_task = tokio::spawn(pump(stderr, OutputStream::Stderr, tx.clone()));
        drop(tx);

        let mut diagnostics = Vec::new();
        while let Some((stream, raw)) = rx.recv().await {
            let line = ansi::strip(&raw);
            if stream == OutputStream::Stdout {
                if let Some(diagnostic) = parse_message_line(&line) {
                    on_event(CargoEvent::Diagnostic(diagnostic.clone()));
                    diagnostics.push(diagnostic);
                    continue;
                }
            }
            on_event(CargoEvent::Output { stream, line });
        }
        let _ = out_task.await;
        let _ = err_task.await;

        let status = child.wait().await?;
        Ok(CargoOutcome {
            success: status.success(),
            exit_code: status.code(),
            diagnostics,
            duration: started.elapsed(),
            command_line,
        })
    }
}

/// Read `reader` line by line and forward it to the channel.
async fn pump<R>(reader: R, stream: OutputStream, tx: mpsc::UnboundedSender<(OutputStream, String)>)
where
    R: AsyncRead + Unpin,
{
    let mut lines = BufReader::new(reader).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if tx.send((stream, line)).is_err() {
            break;
        }
    }
}

#[derive(Deserialize)]
struct CargoMessage {
    reason: Option<String>,
    message: Option<RustcMessage>,
}

#[derive(Deserialize)]
struct RustcMessage {
    message: String,
    level: String,
    code: Option<RustcCode>,
    #[serde(default)]
    spans: Vec<RustcSpan>,
    rendered: Option<String>,
}

#[derive(Deserialize)]
struct RustcCode {
    code: String,
}

#[derive(Deserialize)]
struct RustcSpan {
    file_name: String,
    line_start: u32,
    column_start: u32,
    is_primary: bool,
}

/// Parse one `--message-format=json` line into a diagnostic, if it is a
/// compiler message.
pub fn parse_message_line(line: &str) -> Option<CargoDiagnostic> {
    let trimmed = line.trim();
    if !trimmed.starts_with('{') {
        return None;
    }
    let message: CargoMessage = serde_json::from_str(trimmed).ok()?;
    if message.reason.as_deref() != Some("compiler-message") {
        return None;
    }
    let msg = message.message?;
    let span = msg
        .spans
        .iter()
        .find(|span| span.is_primary)
        .or_else(|| msg.spans.first());
    Some(CargoDiagnostic {
        severity: DiagnosticSeverity::parse(&msg.level),
        message: msg.message,
        file: span.map(|span| PathBuf::from(&span.file_name)),
        line: span.map(|span| span.line_start),
        column: span.map(|span| span.column_start),
        code: msg.code.map(|code| code.code),
        rendered: msg.rendered,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_argument_vector() {
        let request = CargoRequest::new(CargoSubcommand::Build)
            .package("demo")
            .arg("--all-targets");
        assert_eq!(
            request.to_args(),
            vec![
                "build",
                "--message-format=json",
                "-p",
                "demo",
                "--all-targets"
            ]
        );

        let run = CargoRequest::new(CargoSubcommand::Run).arg("--release");
        assert_eq!(run.to_args(), vec!["run", "--release"]);

        let fmt_check = CargoRequest::new(CargoSubcommand::FmtCheck);
        assert_eq!(fmt_check.to_args(), vec!["fmt", "--check"]);

        let clippy = CargoRequest::new(CargoSubcommand::Clippy).arg("--all-targets");
        assert_eq!(
            clippy.to_args(),
            vec!["clippy", "--message-format=json", "--all-targets"]
        );

        let bench = CargoRequest::new(CargoSubcommand::Bench);
        assert_eq!(bench.to_args(), vec!["bench"]);
    }

    #[test]
    fn parses_compiler_message() {
        let line = r#"{"reason":"compiler-message","package_id":"demo 0.1.0","message":{"message":"mismatched types","level":"error","code":{"code":"E0308"},"spans":[{"file_name":"src/main.rs","line_start":10,"column_start":5,"is_primary":true}],"rendered":"error[E0308]: mismatched types\n"}}"#;
        let diagnostic = parse_message_line(line).expect("diagnostic");
        assert_eq!(diagnostic.severity, DiagnosticSeverity::Error);
        assert_eq!(diagnostic.code.as_deref(), Some("E0308"));
        assert_eq!(diagnostic.file.as_deref(), Some(std::path::Path::new("src/main.rs")));
        assert_eq!(diagnostic.line, Some(10));
        assert_eq!(diagnostic.column, Some(5));
        assert_eq!(diagnostic.message, "mismatched types");
    }

    #[test]
    fn ignores_non_compiler_messages() {
        let artifact = r#"{"reason":"compiler-artifact","target":{"name":"demo"}}"#;
        assert!(parse_message_line(artifact).is_none());
        assert!(parse_message_line("Compiling demo v0.1.0").is_none());
    }
}
