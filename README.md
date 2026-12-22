# RustCraft

A professional, standalone IDE for the Rust programming language, built in Rust with [Slint](https://slint.dev).
RustCraft pairs a traditional IDE experience with first-class AI coding agent integration - a built-in
agent plus external agents connected through MCP.

> **Status: early development (Phase 1).** The foundation, project templates and Cargo integration are
> implemented; the UI shell is being built. See [ROADMAP.md](ROADMAP.md) for what is done and what is planned.
> Nothing is described as complete until it is implemented and tested.

## Highlights (goal state)

- Rust development: rust-analyzer intelligence, Cargo build/run/test, Clippy, rustfmt, toolchains and cross-compilation.
- Project wizard: CLI, desktop (Slint), libraries, **Rust engines**, OS/kernels, web services, embedded, games and workspaces.
- Two interface modes sharing one state: the traditional IDE and a dedicated AI Agent Workspace.
- AI agent with Ask / Plan / Code / Build / Debug / Review modes and provider-independent model access
  (OpenAI-compatible, OpenRouter, Groq, Gemini, Ollama, local servers).
- External agent integration through a built-in MCP server and a CLI, sharing the same IDE tools as the built-in agent.
- Capability-based, project-scoped permissions with a visible activity log.

## Repository layout

```
crates/
  rustcraft-core      domain types: capabilities, permissions, tools, events, configuration
  rustcraft-project   project discovery, file tree, project templates, toolchain detection
  rustcraft-cargo     Cargo commands, streamed output, structured diagnostics
  rustcraft-git       Git status, diffs, staging, commits, branches, history
  rustcraft-editor    rope text buffer, undo/redo, caret/selection, Rust tokenizer, search
  rustcraft-lsp       language server client for rust-analyzer (sync, diagnostics, completion, navigation)
  rustcraft-terminal  integrated terminal (ConPTY/pty) with VT100 screen emulation
  rustcraft-ui        Slint desktop UI (binary: rustcraft)
  rustcraft-cli       headless CLI for humans and external agents
docs/
  ARCHITECTURE.md     component boundaries, security model, Plugin readiness
```

## Requirements

- Rust stable (see `rust-toolchain.toml`)
- Windows, Linux or macOS
- For full functionality: rust-analyzer, rustfmt, Clippy, LLDB, Git (installed via rustup / your package manager)

## Build and run

```sh
cargo build
cargo run -p rustcraft-ui      # desktop IDE
cargo run -p rustcraft-cli -- --help
```

## Testing

```sh
cargo test --workspace
```

## License

RustCraft's own code is MIT OR Apache-2.0.

The distributed application bundles [Slint](https://slint.dev), Copyright © SixtyFPS GmbH,
under the GNU General Public License v3.0. See [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)
and [LICENSES/GPL-3.0-only.txt](LICENSES/GPL-3.0-only.txt).
