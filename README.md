<p align="center">
  <img src="assets/app-icon.png" width="110" height="110" alt="RustCraft app icon">
</p>

<h1 align="center">RustCraft</h1>

<p align="center">
  <strong>A standalone Rust IDE with first-class AI agent integration.</strong><br>
  Built in Rust with <a href="https://slint.dev">Slint</a> · Windows, macOS and Linux
</p>

<p align="center">
  <a href="https://scorpionlegend.github.io/RustCraft/">Website</a> ·
  <a href="https://rustcraft-marketplace.fly.dev">Plugin Marketplace</a> ·
  <a href="https://github.com/scorpionlegend/RustCraft/releases">Releases</a> ·
  <a href="ROADMAP.md">Roadmap</a> ·
  <a href="docs/ARCHITECTURE.md">Architecture</a>
</p>

---

## What is RustCraft?

RustCraft is a professional, standalone IDE for the Rust programming language. It
pairs a traditional IDE experience with a permission-gated AI coding agent: the
built-in agent and external agents connected over MCP share the same editor,
tools and project context.

Everything runs natively - no browser shell - in a fast desktop application
written in Rust and rendered with Slint.

> **Status:** RustCraft is under active development. See [ROADMAP.md](ROADMAP.md) for
> what is implemented and what is planned. Nothing is described as complete until
> it is implemented and tested.

> **Agent Feature:** Currently being worked on - basic AI agent capabilities available
> (chat, model selection), advanced features (plugin integration, complex tool use)
> under active development.

## Highlights

- **Rust development** - rust-analyzer intelligence, Cargo build/run/test, Clippy,
  rustfmt, toolchain management and cross-compilation targets.
- **Project wizard** - CLI, desktop (Slint), libraries, Rust engines, OS kernels,
  web services, embedded firmware, games, workspaces and plugin scaffolds.
- **Two interface modes** sharing one state: the traditional IDE and a dedicated
  AI Agent Workspace.
- **AI agent** with Ask / Plan / Code / Build / Debug / Review modes and
  provider-independent model access (OpenAI-compatible, OpenRouter, Groq, Gemini,
  Ollama and local servers).
- **External agents** through a built-in MCP server and a CLI, sharing the same
  IDE tools as the built-in agent.
- **Capability-based, project-scoped permissions** with a visible activity log.
- **Native plugin system** - `.rcpx` packages, an RCPL-backed host, capability
  sandboxing and a plugin manager, plus the RustCraft Marketplace.

## Plugins and the Marketplace

Plugins are native `.rcpx` packages containing a validated `plugin.ron`
manifest and a platform library. RustCraft extracts them safely, registers the
tools they contribute, and activates them only when every requested capability
is allowed by your permission rules.

Browse and download community plugins at
**[rustcraft-marketplace.fly.dev](https://rustcraft-marketplace.fly.dev)**, or
open the plugin manager in the IDE (`Tools → Plugins…`). To build your own,
start with the [plugin development guide](docs/PLUGIN-DEVELOPMENT.md).

## Repository layout

```
crates/
  rustcraft-core      domain types: capabilities, permissions, tools, events, configuration
  rustcraft-project   project discovery, file tree, project templates, toolchain detection
  rustcraft-cargo     Cargo commands, streamed output, structured diagnostics
  rustcraft-git       Git status, diffs, staging, commits, branches, history
  rustcraft-editor    rope text buffer, undo/redo, caret/selection, Rust tokenizer, search
  rustcraft-lsp       language server client for rust-analyzer
  rustcraft-terminal  integrated terminal (ConPTY/pty) with VT100 screen emulation
  rustcraft-agent     agent engine, modes, providers, permission broker
  rustcraft-opencode  OpenCode backend client
  rustcraft-tools     shared built-in tool implementations
  rustcraft-mcp       in-IDE MCP server for external agents
  rustcraft-debug     LLDB/DAP debugging client
  rustcraft-plugin    plugin API, .rcpx packaging, RCPL native host, sandboxing
  rustcraft-ui        Slint desktop UI (binary: rustcraft)
  rustcraft-cli       headless CLI for humans and external agents
website/              GitHub Pages site
docs/                 architecture, plugin host and wiki sources
packaging/            installer templates for Windows, macOS and Linux
```

## Requirements

- Rust stable (see `rust-toolchain.toml`)
- Windows, Linux or macOS
- For full functionality: rust-analyzer, rustfmt, Clippy, LLDB and Git
  (installed via rustup or your package manager)

Linux builds also need the usual GUI development packages
(`libfontconfig1-dev`, `libxkbcommon-dev`, `libwayland-dev`, `libx11-dev`,
`libxcb1-dev`).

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

## Configuration

RustCraft reads its configuration from the platform configuration directory
(`config.toml`), with separate theme settings in `theme.toml`. Permissions,
model providers and UI preferences live there; defaults are written on first run
so every option is discoverable.

## License

RustCraft's own code is **MIT OR Apache-2.0**.

The distributed application bundles [Slint](https://slint.dev), Copyright ©
SixtyFPS GmbH, under the **GNU General Public License v3.0**. See
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) and
[LICENSES/GPL-3.0-only.txt](LICENSES/GPL-3.0-only.txt).

## Attribution

RustCraft is an independent, third-party IDE for the Rust programming language.
It is not affiliated with, endorsed by, or sponsored by the Rust Foundation or
the Rust Project.

The Rust logo is licensed under [CC-BY 4.0](https://creativecommons.org/licenses/by/4.0/).
"Rust Logo" © Rust Foundation.
