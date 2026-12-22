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

Planned crates follow the same rule: `rustcraft-lsp`, `rustcraft-agent`, `rustcraft-mcp`,
`rustcraft-opencode`, `rustcraft-debug` and `rustcraft-tools` depend on core, not on each
other's UI.

## RustCraft project bundles (.rcraft)

`.rcraft` files are compressed ZIP containers (deflate) holding a Rust project plus a
`rustcraft.ron` manifest written in RON: format marker, version, project name, root folder and
creation time. Export excludes `target/`, `.git/` and `node_modules/`. Import is sandboxed: no
absolute paths, drive letters or `..`, bounded extraction size and entry count, and it never
overwrites an existing project. `rustcraft-project` owns the format; the IDE and CLI share it.

## Components

| Component | Crate | Responsibility |
|---|---|---|
| IDE Core | `rustcraft-core` | Shared vocabulary: capabilities, permission rules, tool interface, events, configuration, recent projects |
| Project Manager | `rustcraft-project` | Cargo project discovery, explorer tree, wizard templates, `.rcraft` project bundles, rustup toolchains |
| Cargo Integration | `rustcraft-cargo` | Command execution, streamed output, rustc JSON diagnostics |
| Git Integration | `rustcraft-git` | Status, diff, stage, commit, branches, checkout, history (libgit2); fetch/pull/push through the installed `git` for credential-helper support |
| Editor Engine | `rustcraft-editor` | Rope text buffer, undo/redo, caret/selection session, Rust tokenizer, search & replace |
| Rust Language Integration | `rustcraft-lsp` | LSP client for rust-analyzer: document sync, diagnostics, completion, definition, references, hover |
| Terminal | `rustcraft-terminal` | Shell over ConPTY/pty with VT100 screen emulation and snapshots |
| Debug Engine | `rustcraft-debug` | DAP client for `lldb-dap`: framing, request correlation, event stream, run configurations |
| UI Layer | `rustcraft-ui` | Slint views, controller wiring, editor state |
| External Agent Bridge | `rustcraft-cli` | Headless access to the same services for agents without MCP |

Future components (planned, see ROADMAP.md): Model Provider Manager UI, Plugin System.

## Debugger (DAP)

The IDE never links LLDB. `rustcraft-debug` speaks the Debug Adapter Protocol to an
adapter process (`lldb-dap`), which owns the actual debugger: `Content-Length`
framed JSON, sequence-numbered requests correlated with their responses, and a
broadcast stream of adapter events. F9 toggles a breakpoint on the caret line,
the Run menu starts a session against the package binary, and the Debug bottom
tab shows the call stack, the top frame's variables and stepping controls. Run
configurations live in `.rustcraft/launch.toml`:

```toml
[[configuration]]
name = "server"
args = ["--port", "8080"]
env = { RUST_LOG = "debug" }
```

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

## Plugin system

The plugin manager links to the official RustCraft Marketplace at
`https://rustcraft-marketplace.fly.dev/browse`, where users can download reviewed `.rcpx`
packages. RustCraft validates each package manifest before copying it into the local plugin
directory; marketplace browsing and account management remain in the web application:

- services are separated by crate and communicate through core types,
- tools are registered dynamically in a registry instead of being hardcoded,
- project templates, editor functionality, AI integrations and development tools live in
  separate modules,
- the capability/permission model gates plugin permissions.

## Conventions

- Rust stable, 2024 edition, safe Rust first.
- Async where I/O bound (tokio), synchronous domain logic otherwise.
- Errors via `thiserror`, context via `anyhow` at binary edges.
- Public APIs documented; unit tests next to the logic they cover.
