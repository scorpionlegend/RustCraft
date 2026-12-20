//! Agent interaction modes and their tool policies.

use rustcraft_core::permissions::Capability;

/// How the agent is expected to behave for one interaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AgentMode {
    /// Answer questions, never modify files.
    Ask,
    /// Analyze the request and produce an implementation plan.
    Plan,
    /// Implement the requested changes.
    Code,
    /// Build and validate the project.
    Build,
    /// Investigate errors and test failures.
    Debug,
    /// Inspect code for quality, correctness and potential issues.
    Review,
}

impl AgentMode {
    pub const ALL: [AgentMode; 6] = [
        AgentMode::Ask,
        AgentMode::Plan,
        AgentMode::Code,
        AgentMode::Build,
        AgentMode::Debug,
        AgentMode::Review,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AgentMode::Ask => "Ask",
            AgentMode::Plan => "Plan",
            AgentMode::Code => "Code",
            AgentMode::Build => "Build",
            AgentMode::Debug => "Debug",
            AgentMode::Review => "Review",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            AgentMode::Ask => "Answer questions about Rust and this project without modifying files.",
            AgentMode::Plan => "Analyze a request and propose an implementation plan.",
            AgentMode::Code => "Implement changes across the project.",
            AgentMode::Build => "Build, check and test the project and report results.",
            AgentMode::Debug => "Investigate compiler errors and failing tests, then fix them.",
            AgentMode::Review => "Review code for quality, correctness and potential issues.",
        }
    }

    /// System prompt sent to the model.
    pub fn system_prompt(self) -> &'static str {
        match self {
            AgentMode::Ask => {
                "You are RustCraft's Rust assistant working inside an IDE. Answer the user's \
                 questions about Rust and their project clearly. Use read-only tools to inspect \
                 the project when useful. You cannot modify files in this mode."
            }
            AgentMode::Plan => {
                "You are RustCraft's planning assistant. Inspect the project with read-only tools \
                 and produce a concrete, ordered implementation plan. Do not modify files."
            }
            AgentMode::Code => {
                "You are RustCraft's coding agent. Implement the user's request using the provided \
                 tools. Read files before editing them, keep changes focused, and summarize what \
                 changed when done. Prefer safe, idiomatic Rust."
            }
            AgentMode::Build => {
                "You are RustCraft's build assistant. Run cargo build/check/test (and clippy) on \
                 the project, read the output, and report problems precisely. Do not edit files \
                 in this mode."
            }
            AgentMode::Debug => {
                "You are RustCraft's debugging assistant. Reproduce the failure with cargo, read \
                 the relevant code, diagnose the root cause, then fix it with minimal edits and \
                 re-run the build or tests to confirm."
            }
            AgentMode::Review => {
                "You are RustCraft's code reviewer. Inspect the code with read-only tools and \
                 report correctness bugs, risks and improvement suggestions ordered by severity. \
                 Do not modify files."
            }
        }
    }

    /// Whether a tool exercising `capability` may run in this mode.
    ///
    /// `None` means the tool did not declare a capability; only permissive
    /// modes (Code, Debug) may run those.
    pub fn allows_capability(self, capability: Option<Capability>) -> bool {
        use Capability::*;
        let read_only = matches!(
            capability,
            Some(ReadFiles | SearchProject | InspectCargoConfig | AccessDocumentation)
        );
        match self {
            AgentMode::Ask | AgentMode::Plan | AgentMode::Review => read_only,
            AgentMode::Build => {
                read_only
                    || matches!(
                        capability,
                        Some(RunCargoBuild | RunCargoTest | AccessDocumentation)
                    )
            }
            AgentMode::Code | AgentMode::Debug => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_modes_reject_edits() {
        for mode in [AgentMode::Ask, AgentMode::Plan, AgentMode::Review] {
            assert!(mode.allows_capability(Some(Capability::ReadFiles)));
            assert!(!mode.allows_capability(Some(Capability::EditFiles)));
            assert!(!mode.allows_capability(Some(Capability::ExecuteCommand)));
            assert!(!mode.allows_capability(None));
        }
    }

    #[test]
    fn build_mode_allows_cargo_but_not_edits() {
        assert!(AgentMode::Build.allows_capability(Some(Capability::RunCargoBuild)));
        assert!(AgentMode::Build.allows_capability(Some(Capability::RunCargoTest)));
        assert!(!AgentMode::Build.allows_capability(Some(Capability::EditFiles)));
        assert!(!AgentMode::Build.allows_capability(Some(Capability::DeleteFiles)));
    }

    #[test]
    fn code_and_debug_allow_everything() {
        for mode in [AgentMode::Code, AgentMode::Debug] {
            for capability in Capability::ALL {
                assert!(mode.allows_capability(Some(capability)));
            }
            assert!(mode.allows_capability(None));
        }
    }

    #[test]
    fn every_mode_has_prompt_and_label() {
        for mode in AgentMode::ALL {
            assert!(!mode.system_prompt().is_empty());
            assert!(!mode.label().is_empty());
            assert!(!mode.description().is_empty());
        }
    }
}
