# RustCraft Roadmap

Legend: `[x]` done, `[~]` in progress, `[ ]` planned.

## Phase 1 - Foundation and IDE shell `[~]`

- [x] Cargo workspace, stable toolchain pin, modular crate layout
- [x] `rustcraft-core`: capability-based permissions, project-scoped path sandbox, centralized tool
      registry, event model, configuration (credentials referenced by env var, never stored)
- [x] `rustcraft-project`: Cargo project discovery, explorer file tree, project wizard templates
      (CLI, desktop/Slint, library, engine as library/binary/workspace, OS/kernel, web, embedded,
      game, workspace), rustup toolchain detection
- [x] `rustcraft-cargo`: Cargo command runner with streamed output, JSON diagnostics parsing, ANSI stripping
- [~] `rustcraft-ui`: Slint dark IDE shell (explorer, tabs, editor, build output, problems, status bar)
- [x] `rustcraft-cli`: headless project and Cargo commands for humans and agents
- [ ] Phase tests + `cargo check`/`cargo test` clean

## Phase 2 - Project wizard UI and Git `[ ]`

- [ ] New Project wizard dialog (all categories, engine architecture selection)
- [ ] Open project / recent projects
- [ ] `rustcraft-git`: init, status, diff, stage, commit, branches, checkout, pull, push, history
- [ ] Git panel and status-bar branch indicator; agent changes clearly marked

## Phase 3 - Editor engine `[ ]`

- [ ] Document model (rope buffer), multi-tab editing, save/reload, external change detection
- [ ] Syntax highlighting, line numbers, search & replace
- [ ] Diagnostics underlines and problems navigation

## Phase 4 - Rust language integration `[ ]`

- [ ] rust-analyzer LSP client: diagnostics, completion, go to definition, find references
- [ ] Toolchain manager UI (stable/beta/nightly), target management, cross-compilation settings
- [ ] rustdoc access

## Phase 5 - Build, run, test, terminal `[ ]`

- [ ] Build/run/test controls with cancel, output and test results panels
- [ ] Integrated terminal (ConPTY/pty)
- [ ] Clippy and rustfmt workflows surfaced in the UI

## Phase 6 - AI agent foundation `[ ]`

- [ ] Agent engine with Ask / Plan / Code / Build / Debug / Review modes
- [ ] Project context, multi-file edits, diff preview and approval flow
- [ ] Provider-independent model manager: OpenAI-compatible adapter, OpenRouter, Groq, Gemini,
      Ollama and local servers
- [ ] Model selector, API key management (env var / OS keychain), connection testing
- [ ] Permission requests and Agent Activity panel

## Phase 7 - External agents: MCP server and CLI `[ ]`

- [ ] MCP server exposing the shared IDE tool registry (file read/search/edit, Cargo, diagnostics, docs)
- [ ] Local-access restrictions and authentication
- [ ] CLI bridge for agents without MCP
- [ ] Agent connection manager

## Phase 8 - AI Agent Workspace `[ ]`

- [ ] Dedicated workspace mode: conversation, model selector, task progress, tool activity,
      file-modification summaries, build/test results, permission requests
- [ ] Seamless switching with the traditional IDE without losing state

## Phase 9 - Debugging and advanced tooling `[ ]`

- [ ] LLDB debugger integration: breakpoints, call stack, variables, stepping
- [ ] Debugger panel and run configurations
- [ ] Benchmark/perf helpers, workspace enhancements

## Later (not part of the initial release)

- [ ] Third-party extension system. The architecture keeps components loosely coupled and permission
      oriented so an extension API, loader and marketplace can be added without restructuring.
      Extensions are explicitly **out of scope** for the initial release.

## Principles

- Solid architecture and a functional core before superficial UI.
- No placeholder functionality that appears operational.
- Safe Rust, proper error handling, automated tests, documented public APIs.
- UI and business logic stay separated; agents share one tool interface; model providers stay
  independent of the agent engine.
