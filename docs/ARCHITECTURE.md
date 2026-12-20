# RustCraft Architecture

RustCraft is a Cargo workspace of focused crates. Dependencies point inward: the UI and
agent-facing crates depend on core services, never the reverse.

```
                 +----------------------+
                 |    rustcraft-ui     |  Slint desktop app (binary: rustcraft)
                 +----------+-----------+
                            |
     +----------------------+----------------------+
     |                      |                      |
+----v-----+        +-------v------+       +-------v------+
| rustcraft|        | rustcraft-   |       | rustcraft-   |
| -project |        | cargo        |       | cli          |  headless CLI
+----+-----+        +-------+------+       +-------+------+
     |                      |                      |
     +----------+-----------+----------------------+
                |
       +--------v---------+
       |  rustcraft-core  |  capabilities, permissions, tools, events, config
       +------------------+
```

Planned crates follow the same rule: `rustcraft-git`, `rustcraft-lsp`, `rustcraft-agent`,
`rustcraft-mcp` depend on core, not on each other's UI.

## Components

| Component | Crate | Responsibility |
|---|---|---|
| IDE Core | `rustcraft-core` | Shared vocabulary: capabilities, permission rules, tool interface, events, configuration |
| Project Manager | `rustcraft-project` | Cargo project discovery, explorer tree, wizard templates, rustup toolchains |
| Cargo Integration | `rustcraft-cargo` | Command execution, streamed output, rustc JSON diagnostics |
| UI Layer | `rustcraft-ui` | Slint views, controller wiring, editor state |
| External Agent Bridge | `rustcraft-cli` | Headless access to the same services for agents without MCP |

Future components (planned, see ROADMAP.md): Editor Engine, Rust Language Integration (rust-analyzer
LSP), Git Integration, Debug Engine, AI Agent Engine, Model Provider Manager, MCP Server,
Extension System.

## One tool interface for every agent

Both the built-in agent and external MCP agents will call the same `IdeTool` implementations
registered in a `ToolRegistry` (`rustcraft-core::tools`). File operations, Cargo execution,
project inspection and diagnostics exist once. Model providers are separate from the agent
engine: changing models never changes tools.

## Security model

- Every agent operation maps to a `Capability` (read files, edit files, add dependencies, run
  cargo build, ...). Defaults follow the documented policy table; users can customize them.
- `PermissionManager` canonicalizes paths and rejects anything outside the project root,
  including `..` escapes and paths that do not exist yet.
- Destructive operations require approval; agents cannot silently execute arbitrary commands.
- API credentials are never written to configuration or logs. Providers reference environment
  variables (an OS keychain integration is planned).
- All agent activity is published as events for the Agent Activity panel.

## Extension readiness (future, not in the initial release)

No extension loader, API or marketplace is implemented. Boundaries are kept clean so one could be
added later:

- services are separated by crate and communicate through core types,
- tools are registered dynamically in a registry instead of being hardcoded,
- project templates, editor functionality, AI integrations and development tools live in
  separate modules,
- the capability/permission model naturally extends to extension permissions.

## Conventions

- Rust stable, 2024 edition, safe Rust first.
- Async where I/O bound (tokio), synchronous domain logic otherwise.
- Errors via `thiserror`, context via `anyhow` at binary edges.
- Public APIs documented; unit tests next to the logic they cover.
