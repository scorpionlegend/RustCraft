//! Cargo execution as an agent tool.

use rustcraft_cargo::{CargoEvent, CargoRequest, CargoRunner, CargoSubcommand};
use rustcraft_core::{
    events::{AgentActivity, AgentActivityKind, AgentId, IdeEvent},
    permissions::Capability,
    tools::{BoxFuture, IdeTool, ToolContext, ToolError, ToolOutput, ToolRegistry},
};
use serde_json::{Value, json};

use crate::file_tools::required_str;

/// Output lines kept from the end of a Cargo run.
pub const MAX_OUTPUT_LINES: usize = 120;

pub struct RunCargo;

impl IdeTool for RunCargo {
    fn name(&self) -> &str {
        "run_cargo"
    }

    fn description(&self) -> &str {
        "Run Cargo in the project and return its output: build, check, test or clippy. Input: {\"command\": string}."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "command": { "type": "string", "enum": ["build", "check", "test", "clippy"] }
            },
            "required": ["command"]
        })
    }

    fn capability(&self) -> Option<Capability> {
        Some(Capability::RunCargoBuild)
    }

    fn call<'a>(
        &'a self,
        ctx: &'a ToolContext,
        input: Value,
    ) -> BoxFuture<'a, Result<ToolOutput, ToolError>> {
        Box::pin(async move {
            let command = required_str(&input, "command")?;
            let (subcommand, capability) = match command {
                "build" => (CargoSubcommand::Build, Capability::RunCargoBuild),
                "check" => (CargoSubcommand::Check, Capability::RunCargoBuild),
                "test" => (CargoSubcommand::Test, Capability::RunCargoTest),
                "clippy" => (CargoSubcommand::Clippy, Capability::RunCargoBuild),
                other => {
                    return Err(ToolError::InvalidInput(format!(
                        "unsupported cargo command '{other}' (use build, check, test or clippy)"
                    )));
                }
            };
            ctx.permissions.ensure(capability)?;

            let runner = CargoRunner::new(&ctx.project_root);
            let request = CargoRequest::new(subcommand);
            let mut output = String::new();
            let mut diagnostics: Vec<String> = Vec::new();

            let outcome = runner
                .run(&request, |event| match event {
                    CargoEvent::Output { line, .. } => {
                        output.push_str(&line);
                        output.push('\n');
                    }
                    CargoEvent::Diagnostic(diagnostic) => {
                        diagnostics.push(diagnostic.summary());
                    }
                })
                .await
                .map_err(|err| ToolError::Failed(err.to_string()))?;

            ctx.emit(IdeEvent::AgentActivity(AgentActivity::new(
                AgentId::builtin(),
                AgentActivityKind::CommandExecuted,
                outcome.command_line.clone(),
            )));
            ctx.emit(IdeEvent::AgentActivity(AgentActivity::new(
                AgentId::builtin(),
                AgentActivityKind::BuildResult,
                format!(
                    "cargo {command}: {}",
                    if outcome.success { "success" } else { "failed" }
                ),
            )));

            let tail: Vec<&str> = output.lines().collect();
            let tail = tail[tail.len().saturating_sub(MAX_OUTPUT_LINES)..].join("\n");
            let mut report = format!(
                "$ {}\nexit: {:?}\n",
                outcome.command_line, outcome.exit_code
            );
            if !diagnostics.is_empty() {
                report.push_str(&diagnostics.join("\n"));
                report.push('\n');
            }
            report.push_str(&tail);
            Ok(ToolOutput::text(report))
        })
    }
}

/// Register the Cargo tool.
pub fn register(registry: &mut ToolRegistry) {
    use std::sync::Arc;
    registry.register(Arc::new(RunCargo));
}
