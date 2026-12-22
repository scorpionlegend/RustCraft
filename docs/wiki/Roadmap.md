# RustCraft Roadmap

Legend: ✅ done · 🟨 in progress · ☐ planned

## Phase 1 - Foundation and IDE shell (complete)

| Status | Area | Details |
| --- | --- | --- |
| ✅ | Workspace | Cargo workspace, stable toolchain pin, modular crate layout |
| ✅ | `rustcraft-core` | capability-based permissions, project-scoped path sandbox, centralized tool registry, event model, configuration (credentials referenced by env var, never stored) |
| ✅ | `rustcraft-project` | Cargo project discovery, explorer file tree, project wizard templates (CLI, desktop/Slint, library, engine as library/binary/workspace, OS/kernel, web, embedded, game, workspace), rustup toolchain detection |
| ✅ | `rustcraft-cargo` | Cargo command runner with streamed output, JSON diagnostics parsing, ANSI stripping |
| ✅ | `rustcraft-ui` | Slint dark IDE shell (explorer, tabs, editor, build output, problems, status bar, resizable panels, menus) |
| ✅ | `rustcraft-cli` | headless project and Cargo commands for humans and agents |
| ✅ | Theme | editable colors (`theme.toml`, live reload via View > Reload Theme) |
| ✅ | Quality gate | phase tests plus clean `cargo check` / `cargo test` |

## Phase 2 - Project wizard UI and Git (complete)

| Status | Area | Details |
| --- | --- | --- |
| ✅ | Project wizard | New Project dialog with all categories (incl. the extension scaffold), engine architecture selection and live initial-file preview |
| ✅ | Open / recent projects | remembered in `recent_projects.ron`, capped and de-duplicated |
| ✅ | Project bundles | compressed `.rcraft` files (ZIP/deflate container with a RON manifest, safe extraction, export/import in both the IDE and the CLI) |
| ✅ | `rustcraft-git` | init, status, diff, stage, commit, branches, checkout, pull, push, history |
| ✅ | Git window | changes, diffs, stage/unstage, commit, history, branches, checkout, pull/push, plus a status-bar branch indicator |

## Phase 3 - Editor engine (complete)

| Status | Area | Details |
| --- | --- | --- |
| ✅ | Documents | rope-backed document model, multi-tab editing, save/reload, external change detection |
| ✅ | Editing | syntax highlighting (RustCraft code view), line numbers, search & replace |
| ✅ | Diagnostics | underlines in the editor and navigation from the problems list |

## Phase 4 - Rust language integration (complete)

| Status | Area | Details |
| --- | --- | --- |
| ✅ | rust-analyzer | LSP client with diagnostics, completion, go to definition and find references (IDE wiring included, validated against live rust-analyzer) |
| ✅ | Toolchains | install stable/beta/nightly, set default, add/remove targets, pin a project toolchain, cross-compilation build target |
| ✅ | Documentation | inline hover docs via rust-analyzer, `cargo doc` generation and opening the generated HTML |

## Phase 5 - Build, run, test, terminal (complete)

| Status | Area | Details |
| --- | --- | --- |
| ✅ | Build, run, test | controls with cancel, streamed output, problems and a structured test results panel |
| ✅ | Terminal | integrated ConPTY/pty session with VT100 screen, key input, resize and a Terminal tab; verified against real PowerShell and cmd.exe |
| ✅ | Lint and format | Clippy toolbar action with diagnostics in Problems, Format and Check Formatting |

## Phase 6 - AI agent foundation (complete)

| Status | Area | Details |
| --- | --- | --- |
| ✅ | Agent engine | Ask / Plan / Code / Build / Debug / Review modes with per-mode tool policies, a provider-independent model loop and a permission broker |
| ✅ | Edit proposals | project context, multi-file edits, diff preview and approval flow |
| ✅ | Model provider manager | OpenAI-compatible adapter with OpenRouter, Groq, Gemini, Ollama, LM Studio and OpenAI presets |
| ✅ | Model selector and API keys | model selector, API keys from env vars or the OS keychain, OpenCode connection testing |
| ✅ | Permission requests | Agent Activity panel and queued permission requests |
| ✅ | Agent changes in the Git panel | agent-touched files carry an AI badge for review |

## Phase 7 - External agents: MCP server and CLI (complete)

| Status | Area | Details |
| --- | --- | --- |
| ✅ | MCP server | stdio JSON-RPC server (`rustcraft-cli mcp`) exposing the shared IDE tool registry (file read/search/edit, Cargo, diagnostics, docs) |
| ✅ | Access control | HTTP transport restricted to loopback addresses with bearer-token authentication |
| ✅ | CLI bridge | `rustcraft-cli tools list/call` drives the same registry from the shell for agents without MCP |
| ✅ | Connection manager | in-IDE MCP endpoint with start/stop and token in the assistant settings, alongside the OpenCode connection |

## Phase 8 - AI Agent Workspace (complete)

| Status | Area | Details |
| --- | --- | --- |
| ✅ | Workspace mode | dedicated AI view filling the window: conversation, model selector, task progress, tool activity, file-modification summaries, build/test results, permission requests |
| ✅ | Seamless switching | toggled from the AI menu or the panel header; editor documents and chat state survive the switch |

## Phase 9 - Debugging and advanced tooling (complete)

| Status | Area | Details |
| --- | --- | --- |
| ✅ | LLDB integration | `rustcraft-debug` speaks DAP to `lldb-dap`: breakpoints (F9, gutter markers), call stack, variables and stepping controls |
| ✅ | Debugger UI | Debug bottom tab with stack, variables, stepping controls and run configurations (`.rustcraft/launch.toml`) |
| ✅ | Perf helpers | `cargo bench` in the Run menu; `Build Timings` runs `cargo build --timings` and opens the HTML report |

## Phase 10 - Plugin system (planned)

| Status | Area | Details |
| --- | --- | --- |
| ✅ | Plugin API | `rustcraft-plugin`: `Plugin` trait, registrar for tools and IDE events, `PluginHost` feeding the IDE's shared tool registry |
| ✅ | Plugin package | `.rcpx` files (ZIP + validated `plugin.ron` manifest) with bounded, sandboxed extraction |
| ✅ | Discovery and loader | `.rcpx` discovery in the plugin directory with validated manifests, plus the RCPL-backed native host (register, activate, shutdown) |
| ✅ | Capability sandboxing | plugin capability names map onto the IDE permission rules; unknown or unapproved capabilities fail activation (`activate_with_policy`) |
| ☐ | Plugin manager UI | install, enable/disable, configure and remove plugins |
| ☐ | Marketplace | browse and install plugins |
| ☐ | Naming pass | rename the wizard's "extension" scaffold and remaining extension references to plugins |

## Principles

- Solid architecture and a functional core before superficial UI.
- No placeholder functionality that appears operational.
- Safe Rust, proper error handling, automated tests, documented public APIs.
- UI and business logic stay separated; agents share one tool interface; model providers stay independent of the agent engine.
