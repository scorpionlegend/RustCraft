# RustCraft Roadmap

Legend: ✅ done · 🟡 in progress · ☐ planned

## Phase 1 - Foundation and IDE shell (complete)

✅ Cargo workspace, stable toolchain pin, modular crate layout  
✅ `rustcraft-core`: capability-based permissions, project-scoped path sandbox, centralized tool registry, event model, configuration (credentials referenced by env var, never stored)  
✅ `rustcraft-project`: Cargo project discovery, explorer file tree, project wizard templates (CLI, desktop/Slint, library, engine as library/binary/workspace, OS/kernel, web, embedded, game, workspace), rustup toolchain detection  
✅ `rustcraft-cargo`: Cargo command runner with streamed output, JSON diagnostics parsing, ANSI stripping  
✅ `rustcraft-ui`: Slint dark IDE shell (explorer, tabs, editor, build output, problems, status bar, resizable panels, menus)  
✅ `rustcraft-cli`: headless project and Cargo commands for humans and agents  
✅ Editable color theme (`theme.toml`, live reload via View > Reload Theme)  

✅ Phase tests + `cargo check`/`cargo test` clean  

## Phase 2 - Project wizard UI and Git (complete)

✅ New Project wizard dialog (all categories incl. the extension scaffold, engine architecture selection, live initial-file preview)  
✅ Open project / recent projects (remembered in `recent_projects.ron`, capped and de-duplicated)  
✅ Compressed RustCraft project bundles (`.rcraft`: ZIP/deflate container with a RON manifest, safe extraction, export/import in both the IDE and the CLI)  

✅ `rustcraft-git`: init, status, diff, stage, commit, branches, checkout, pull, push, history  
✅ Git tool window (changes, diffs, stage/unstage, commit, history, branches, checkout, pull/push) and status-bar branch indicator  

## Phase 3 - Editor engine (complete)

✅ Document model (rope buffer), multi-tab editing, save/reload, external change detection  
✅ Syntax highlighting (RustCraft code view), line numbers, search & replace  
✅ Diagnostics underlines and problems navigation  

## Phase 4 - Rust language integration (complete)

✅ rust-analyzer LSP client: diagnostics, completion, go to definition, find references (IDE wiring included, validated against live rust-analyzer)  
✅ Toolchain manager (install stable/beta/nightly, set default, add/remove targets, pin project toolchain, cross-compilation build target)  
✅ rustdoc access (inline hover documentation via rust-analyzer, `cargo doc` generation and opening the generated HTML)  

## Phase 5 - Build, run, test, terminal (complete)

✅ Build/run/test controls with cancel, streamed output, problems and a structured test results panel  

✅ Integrated terminal (ConPTY/pty): session, VT100 screen, key input, resize, Terminal tab; verified against real PowerShell and cmd.exe  

✅ Clippy and rustfmt workflows surfaced in the UI (Clippy toolbar action with diagnostics in Problems, Format, Check Formatting)  

## Phase 6 - AI agent foundation (in progress)

✅ Agent engine with Ask / Plan / Code / Build / Debug / Review modes (mode tool policies, provider-independent model loop, permission broker)  
✅ Project context, multi-file edits, diff preview and approval flow  
✅ Provider-independent model manager: OpenAI-compatible adapter, OpenRouter, Groq, Gemini, Ollama and local servers  
🟡 Model selector, API key management (env var / OS keychain), connection testing - model selector, env-var keys and OpenCode connection testing done; OS keychain pending  
✅ Permission requests and Agent Activity panel  
- [ ] Mark agent-generated changes clearly in the Git panel for review

## Phase 7 - External agents: MCP server and CLI (planned)

- [ ] MCP server exposing the shared IDE tool registry (file read/search/edit, Cargo, diagnostics, docs)
- [ ] Local-access restrictions and authentication
- [ ] CLI bridge for agents without MCP
- [ ] Agent connection manager

## Phase 8 - AI Agent Workspace (planned)

- [ ] Dedicated workspace mode: conversation, model selector, task progress, tool activity, file-modification summaries, build/test results, permission requests
- [ ] Seamless switching with the traditional IDE without losing state

## Phase 9 - Debugging and advanced tooling (planned)

- [ ] LLDB debugger integration: breakpoints, call stack, variables, stepping
- [ ] Debugger panel and run configurations
- [ ] Benchmark/perf helpers, workspace enhancements

## Later (not part of the initial release)

- [ ] Third-party extension system. The architecture keeps components loosely coupled and permission oriented so an extension API, loader and marketplace can be added without restructuring. Extensions are explicitly **out of scope** for the initial release.

## Principles

Solid architecture and a functional core before superficial UI.  
No placeholder functionality that appears operational.  
Safe Rust, proper error handling, automated tests, documented public APIs.  
UI and business logic stay separated; agents share one tool interface; model providers stay independent of the agent engine.
