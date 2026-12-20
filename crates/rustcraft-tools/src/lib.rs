//! Concrete IDE tools shared by the built-in agent and external MCP agents.
//!
//! Every tool:
//! * stays inside the project root ([`ToolContext::permissions`]),
//! * checks its capability before doing anything,
//! * publishes [`rustcraft_core::events::AgentActivity`] so the user sees
//!   what happened,
//! * proposes file changes through [`ProposalBroker`] instead of writing
//!   silently.

pub mod cargo_tool;
pub mod file_tools;
pub mod search_tool;

use rustcraft_core::tools::ToolRegistry;

/// Register every built-in IDE tool.
pub fn register_default_tools(registry: &mut ToolRegistry) {
    file_tools::register(registry);
    search_tool::register(registry);
    cargo_tool::register(registry);
}
