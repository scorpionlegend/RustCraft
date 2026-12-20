# AI Assistant: dual backends

RustCraft's AI assistant can talk to two backends from one chat panel:

* **RustCraft AI** - the built-in agent (`rustcraft-agent`) with RustCraft's
  own tools (`rustcraft-tools`) and model providers.
* **OpenCode** - an external OpenCode server working on the same project.

The backend selector, model selector and settings button sit directly above
the message box; conversation histories are kept separately and survive
backend switches.

## Architecture

| Concern | Location |
| --- | --- |
| OpenCode HTTP client, SSE events, wire types | `crates/rustcraft-opencode` |
| Backend-independent chat state machine | `crates/rustcraft-ui/src/chat.rs` |
| Panel UI (tabs, selectors, permission card) | `crates/rustcraft-ui/ui/widgets/ai_panel.slint` |
| Wiring, background tasks, project services | `crates/rustcraft-ui/src/controller.rs` |
| Native agent loop, providers | `crates/rustcraft-agent` |
| Native tools, edit proposals | `crates/rustcraft-tools`, `crates/rustcraft-core` |

Background work never touches Slint. HTTP and agent tasks push `ChatEvent`s
into an unbounded channel; a 50 ms UI timer drains it and updates the panel.

## OpenCode integration

RustCraft uses OpenCode's documented HTTP API (OpenAPI description:
<https://opencode.ai/docs/openapi.json>). Every request is scoped to the open
project with `location[directory]=<project root>`, so OpenCode reads and
edits the same workspace the editor has open.

Endpoints used:

* `GET /api/info` - connection status and version.
* `GET /api/model` - model catalogue with per-token pricing; a model is only
  marked free when every published price tier is zero.
* `POST /api/session` - create a conversation.
* `GET /api/session/{id}/message` - canonical history.
* `POST /api/session/{id}/prompt` - send a user message.
* `POST /api/session/{id}/model` - select the model.
* `POST /api/session/{id}/interrupt` - stop a turn.
* `GET /api/permission/request`, `POST /api/session/{id}/permission/{requestID}/reply`
  - permission prompts.
* `GET /api/event` - server-sent events for streaming text, tool calls,
  permission requests and execution state.

While a turn is idle the panel reloads the canonical history, which removes
duplicated streamed text and recovers chunks lost during a disconnect.

## Shared project services

Both backends work on the same `RustProject` root, share
`PermissionManager` path scoping, and feed the same editor. Native edits go
through `ProposalBroker` (shown as a diff and applied only after approval);
OpenCode runs its own tools inside the project and its file changes are picked
up by RustCraft's external-change watcher, which reloads affected documents
without discarding unsaved buffers.

## Project context

When the built-in agent starts a conversation, the system prompt is extended
with a compact description of the open project - display name, project kind
(package or workspace), root path, Rust edition and workspace members - so the
model does not have to rediscover them with tool calls. The context is built
from `RustProject` in the controller and attached with
`AgentEngine::with_project_context`.

## Multi-file edits and the approval flow

Editing tools never write files directly:

1. A tool (`write_file`, `apply_edits`, `delete_file`) computes one or more
   `FileEdit`s. `apply_edits` accepts several files and applies them as a
   single approval; existing files require an `old_text` that occurs exactly
   once.
2. `ProposalBroker::propose` publishes `IdeEvent::FileEditProposed` and
   awaits the user's decision.
3. The controller forwards it to the chat panel as a permission card with a
   colored, scrollable unified diff (`DiffLine` models split the diff into
   header, added and removed lines).
4. The user's Allow/Reject answer calls `ProposalBroker::resolve`; only an
   accepted proposal is written to disk, and every applied file is reported
   as agent activity.

Permission requests are queued, not overwritten: if OpenCode asks for a
permission while a native edit proposal is pending, both requests survive and
the card advances to the next one after each answer.

Every file an agent changes - through an accepted proposal or an allowed
OpenCode edit permission - is recorded for the session and marked with an
`AI` badge in the Git panel, so generated changes are easy to find when
reviewing before a commit.

## MCP server

`rustcraft-cli mcp [PATH] [--allow-edits]` exposes the same IDE tool registry
to external agents over stdio (newline-delimited JSON-RPC 2.0, MCP revision
2025-06-18):

* `initialize` / `ping` - handshake and liveness.
* `tools/list` - every registered tool with its JSON input schema.
* `tools/call` - execute one tool scoped to the project root.

Tools keep the same guarantees as in the IDE: paths stay inside the project,
capabilities are checked against the permission policy, and edits go through
the proposal broker. With the default policy, edits require interactive
approval and are refused in a headless server; `--allow-edits` raises the edit
capabilities to Allow for trusted hosts, whose own UI shows the tool call to
the user before it runs.

The default transport is stdio, which is private to the parent process. For
clients that speak HTTP, `--http 127.0.0.1:8765 --token <secret>` serves the
same protocol on `POST /mcp`:

* the listener must be a loopback address - binding anything else is refused,
* every request needs `Authorization: Bearer <secret>`, otherwise it gets 401,
* notifications are acknowledged with 202 and no body.

The IDE can host that endpoint itself: **AI panel > Settings > External agents
(MCP) > Start** listens on `http://127.0.0.1:8765/mcp` with a per-session token
shown in the panel. External agents connecting there share the IDE's
permission and proposal brokers, so their file edits appear as the usual
approval card with a diff preview inside RustCraft.

Agents that cannot speak MCP use the same tools through the CLI instead:

```sh
rustcraft-cli tools list            # names, descriptions (--json for schemas)
rustcraft-cli tools call read_file --input '{"path": "src/main.rs"}'
rustcraft-cli tools call search_text --input '{"query": "TODO"}' --path .
```

`tools call` accepts `--allow-edits` with the same meaning as for the MCP
server, and prints the tool's text output on stdout.

## Workspace mode

The AI menu's **AI Workspace** entry (or the panel header button) expands the
assistant to the whole window - the explorer and editor are hidden, not
closed, so switching back restores every open document and the conversation
state. The panel gains a **Session** tab with the task progress (busy state),
the files the agent changed this session, and the latest Cargo build/test
summary.

## Configuration

`config.toml` (`AgentConfig`):

```toml
[agent]
default_model = "ollama/llama3"      # RustCraft AI: provider_id/model_id
opencode_url = "http://127.0.0.1:4096"
preferred_backend = "opencode"        # or "rustcraft"
```

API keys are never stored in configuration files: a provider references an
environment variable name, and keys can also be saved in the OS keychain
(Windows Credential Manager, macOS Keychain, Secret Service) from the
assistant's Settings tab. The environment variable wins when both exist.

## Known limitations

* RustCraft connects to an already running OpenCode server; it does not start
  or install OpenCode itself.
* Attachments (the paperclip in the concept) are not implemented; the current
  message API only carries text.
* Pending permission requests are queued, but the card shows them one at a
  time.
* Past OpenCode conversations can be cleared or continued, but there is no
  conversation picker yet.
* Stopping the native RustCraft agent takes effect at the next step boundary;
  the engine has no cancellation token.
* The OpenCode protocol is implemented against the published OpenAPI
  description and covered by unit tests; it could not be validated against a
  live server in this environment because the OpenCode binary is unavailable.
