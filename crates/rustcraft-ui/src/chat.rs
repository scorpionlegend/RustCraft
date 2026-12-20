//! Backend-independent chat state for the AI assistant.
//!
//! The same state machine serves both AI backends: RustCraft's built-in agent
//! and OpenCode. Background tasks (HTTP, agent runs) never touch Slint; they
//! push [`ChatEvent`]s into a channel and the UI thread applies them here.

use rustcraft_agent::ChatMessage as AgentChatMessage;
use rustcraft_opencode::{ChatItem, ChatItemKind, ModelInfo, ModelRef, PermissionRequest};

use std::collections::VecDeque;

/// Role constants shared with `ChatMessage.role` in `types.slint`.
pub const ROLE_USER: i32 = 0;
pub const ROLE_ASSISTANT: i32 = 1;
pub const ROLE_ACTIVITY: i32 = 3;
pub const ROLE_ERROR: i32 = 4;

/// One rendered chat bubble.
#[derive(Clone, Debug, PartialEq)]
pub struct ChatEntry {
    pub role: i32,
    pub text: String,
    pub detail: String,
}

impl ChatEntry {
    pub fn new(role: i32, text: impl Into<String>) -> Self {
        Self {
            role,
            text: text.into(),
            detail: String::new(),
        }
    }

    pub fn from_item(item: ChatItem) -> Self {
        let role = match item.kind {
            ChatItemKind::User => ROLE_USER,
            ChatItemKind::Assistant => ROLE_ASSISTANT,
            ChatItemKind::Tool => ROLE_ACTIVITY,
            ChatItemKind::Error => ROLE_ERROR,
        };
        Self {
            role,
            text: item.text,
            detail: item.detail,
        }
    }
}

/// The two selectable AI backends. Declaration order is the UI order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Backend {
    OpenCode,
    #[default]
    RustCraft,
}

impl Backend {
    pub const ALL: [Backend; 2] = [Backend::OpenCode, Backend::RustCraft];

    pub fn index(self) -> i32 {
        match self {
            Backend::OpenCode => 0,
            Backend::RustCraft => 1,
        }
    }

    pub fn from_index(index: i32) -> Self {
        Self::ALL
            .get(index.max(0) as usize)
            .copied()
            .unwrap_or_default()
    }

    pub fn label(self) -> &'static str {
        match self {
            Backend::OpenCode => "OpenCode",
            Backend::RustCraft => "RustCraft",
        }
    }
}

/// Something that happened in a backend task.
#[derive(Debug)]
pub enum ChatEvent {
    /// OpenCode reachability changed.
    Connection { connected: bool, status: String },
    /// OpenCode model catalogue.
    Models(Vec<ModelInfo>),
    /// An OpenCode conversation was created (or restored).
    Session { id: String },
    /// Streaming assistant text.
    Delta { session_id: String, delta: String },
    /// Canonical conversation history, replacing the streamed view.
    Replace {
        session_id: String,
        entries: Vec<ChatEntry>,
    },
    /// One line in the activity log.
    Activity { session_id: String, line: String },
    /// Pending permission (or `None` when the front request was cleared).
    Permission(Option<PendingPermission>),
    /// OpenCode answered a permission request elsewhere.
    PermissionReplied {
        session_id: String,
        request_id: String,
    },
    /// A turn started or ended.
    Busy { session_id: String, busy: bool },
    /// A backend error shown in the conversation.
    Error(String),
    /// The native agent's conversation history came back from a run.
    NativeHistory(Vec<AgentChatMessage>),
    /// The native agent's final answer.
    NativeReply(String),
    /// The native agent finished a turn.
    NativeDone,
}

/// A request waiting for the user's decision.
#[derive(Clone, Debug, PartialEq)]
pub enum PendingPermission {
    /// OpenCode's own permission system.
    OpenCode(PermissionRequest),
    /// A capability prompt from RustCraft's permission broker.
    Native {
        request_id: u64,
        title: String,
        detail: String,
    },
    /// A file edit proposal with its unified diff.
    Edit {
        proposal_id: u64,
        title: String,
        diff: String,
        /// Files the proposal changes (marked in the Git panel once applied).
        paths: Vec<std::path::PathBuf>,
    },
}

impl PendingPermission {
    /// Title and detail rendered by the permission card.
    pub fn card(&self) -> (String, String) {
        match self {
            PendingPermission::OpenCode(request) => (
                format!("OpenCode wants to {}", request.action),
                match &request.message {
                    Some(message) if !message.is_empty() => {
                        format!("{message}\n{}", request.resources.join("\n"))
                    }
                    _ => request.resources.join("\n"),
                },
            ),
            PendingPermission::Native { title, detail, .. } => (title.clone(), detail.clone()),
            PendingPermission::Edit { title, diff, .. } => (title.clone(), diff.clone()),
        }
    }
}

/// One line of a rendered unified diff.
#[derive(Clone, Debug, PartialEq)]
pub struct DiffLine {
    pub text: String,
    /// 0 = context, 1 = added, 2 = removed, 3 = header/meta.
    pub kind: i32,
}

/// Split a unified diff into typed lines for the preview.
pub fn diff_lines(diff: &str) -> Vec<DiffLine> {
    diff.lines()
        .map(|line| {
            let kind =
                if line.starts_with("@@") || line.starts_with("---") || line.starts_with("+++") {
                    3
                } else if line.starts_with('+') {
                    1
                } else if line.starts_with('-') {
                    2
                } else {
                    0
                };
            DiffLine {
                text: line.to_string(),
                kind,
            }
        })
        .collect()
}

/// OpenCode-specific state.
#[derive(Debug)]
pub struct OpenCodeState {
    pub connected: bool,
    pub status: String,
    pub models: Vec<ModelInfo>,
    pub model: Option<ModelRef>,
    pub session: Option<String>,
    pub busy: bool,
    pub server_url: String,
}

impl Default for OpenCodeState {
    fn default() -> Self {
        Self {
            connected: false,
            status: "Not connected".into(),
            models: Vec::new(),
            model: None,
            session: None,
            busy: false,
            server_url: rustcraft_opencode::client::DEFAULT_BASE_URL.into(),
        }
    }
}

/// RustCraft-native agent state.
#[derive(Default)]
pub struct NativeState {
    pub busy: bool,
    pub history: Vec<AgentChatMessage>,
}

/// Everything the AI panel renders, per conversation.
#[derive(Default)]
pub struct ChatState {
    pub backend: Backend,
    pub rustcraft_entries: Vec<ChatEntry>,
    pub opencode_entries: Vec<ChatEntry>,
    pub opencode: OpenCodeState,
    pub native: NativeState,
    pub activity: Vec<String>,
    pub permission: Option<PendingPermission>,
    /// Requests waiting behind the visible one (an agent can block on a
    /// proposal while OpenCode asks for its own permission).
    pub pending_permissions: VecDeque<PendingPermission>,
    /// Model ids configured for the RustCraft backend (`provider/model`).
    pub native_models: Vec<String>,
    pub native_model: Option<String>,
}

impl ChatState {
    /// Entries of the selected backend.
    pub fn entries(&self) -> &[ChatEntry] {
        match self.backend {
            Backend::OpenCode => &self.opencode_entries,
            Backend::RustCraft => &self.rustcraft_entries,
        }
    }

    /// Enabled models, in catalogue order.
    pub fn enabled_models(&self) -> Vec<&ModelInfo> {
        self.opencode.models.iter().filter(|m| m.enabled).collect()
    }

    /// Labels for the model selector.
    pub fn model_labels(&self) -> Vec<String> {
        match self.backend {
            Backend::OpenCode => self.opencode_model_labels(),
            Backend::RustCraft => self.native_models.clone(),
        }
    }

    /// Selected index within [`Self::model_labels`].
    pub fn model_index(&self) -> i32 {
        match self.backend {
            Backend::OpenCode => self.opencode_model_index(),
            Backend::RustCraft => self
                .native_model
                .as_ref()
                .and_then(|selected| self.native_models.iter().position(|m| m == selected))
                .map(|index| index as i32)
                .unwrap_or(-1),
        }
    }

    /// Labels for the OpenCode catalogue; the provider keeps names unique.
    fn opencode_model_labels(&self) -> Vec<String> {
        self.enabled_models()
            .iter()
            .map(|model| {
                if model.is_free() {
                    format!("{} (Free) · {}", model.name, model.provider_id)
                } else {
                    format!("{} · {}", model.name, model.provider_id)
                }
            })
            .collect()
    }

    fn opencode_model_index(&self) -> i32 {
        let Some(selected) = &self.opencode.model else {
            return -1;
        };
        self.enabled_models()
            .iter()
            .position(|m| &m.reference() == selected)
            .map(|i| i as i32)
            .unwrap_or(-1)
    }

    /// Select a model by its index in the label list.
    pub fn select_model(&mut self, index: i32) -> Option<ModelRef> {
        let reference = self
            .enabled_models()
            .get(index.max(0) as usize)
            .map(|m| m.reference())?;
        self.opencode.model = Some(reference.clone());
        Some(reference)
    }

    /// Whether the selected backend can accept a message.
    pub fn ready(&self, native_ready: bool) -> bool {
        match self.backend {
            Backend::OpenCode => self.opencode.connected && self.opencode.model.is_some(),
            Backend::RustCraft => native_ready,
        }
    }

    /// Is this event about the conversation the panel is showing?
    /// Events without a session id (native agent activity) always pass.
    fn is_current_session(&self, session_id: &str) -> bool {
        if session_id.is_empty() {
            return true;
        }
        match &self.opencode.session {
            Some(current) => current == session_id,
            // Before the first session exists, accept everything: the
            // Session event is applied before any delta from that turn.
            None => true,
        }
    }

    /// Apply one event. Returns true when the UI should be refreshed.
    pub fn apply(&mut self, event: ChatEvent) -> bool {
        match event {
            ChatEvent::Connection { connected, status } => {
                self.opencode.connected = connected;
                self.opencode.status = status;
            }
            ChatEvent::Models(models) => {
                let current = self.opencode.model.clone();
                self.opencode.models = models;
                let still_available = current.as_ref().is_some_and(|model| {
                    self.opencode
                        .models
                        .iter()
                        .any(|info| &info.reference() == model)
                });
                self.opencode.model = if still_available {
                    current
                } else {
                    self.enabled_models().first().map(|m| m.reference())
                };
            }
            ChatEvent::Session { id } => self.opencode.session = Some(id),
            ChatEvent::Delta { session_id, delta } => {
                if !self.is_current_session(&session_id) {
                    return false;
                }
                match self.opencode_entries.last_mut() {
                    Some(last) if last.role == ROLE_ASSISTANT => last.text.push_str(&delta),
                    _ => self
                        .opencode_entries
                        .push(ChatEntry::new(ROLE_ASSISTANT, delta)),
                }
            }
            ChatEvent::Replace {
                session_id,
                entries,
            } => {
                if !self.is_current_session(&session_id) {
                    return false;
                }
                self.opencode_entries = entries;
            }
            ChatEvent::Activity { session_id, line } => {
                if !self.is_current_session(&session_id) {
                    return false;
                }
                if self.activity.last() != Some(&line) {
                    self.activity.push(line.clone());
                    // Tool activity also appears inline in the conversation
                    // it belongs to (OpenCode events carry a session id,
                    // native agent and Cargo events do not).
                    let entry = ChatEntry::new(ROLE_ACTIVITY, line);
                    if session_id.is_empty() {
                        self.rustcraft_entries.push(entry);
                    } else {
                        self.opencode_entries.push(entry);
                    }
                }
            }
            ChatEvent::Permission(request) => {
                let request = request.filter(|pending| match pending {
                    PendingPermission::OpenCode(request) => {
                        self.is_current_session(&request.session_id)
                    }
                    _ => true,
                });
                match request {
                    Some(request) => self.enqueue_permission(request),
                    None => self.advance_permission(),
                }
            }
            ChatEvent::PermissionReplied {
                session_id,
                request_id,
            } => {
                if !self.is_current_session(&session_id) {
                    return false;
                }
                let matches = |pending: &PendingPermission| {
                    matches!(pending, PendingPermission::OpenCode(request) if request.id == request_id)
                };
                if self.permission.as_ref().is_some_and(matches) {
                    self.advance_permission();
                } else if let Some(index) = self
                    .pending_permissions
                    .iter()
                    .position(matches)
                {
                    self.pending_permissions.remove(index);
                }
            }
            ChatEvent::Busy { session_id, busy } => {
                if !self.is_current_session(&session_id) {
                    return false;
                }
                self.opencode.busy = busy;
            }
            ChatEvent::Error(message) => {
                self.opencode.busy = false;
                self.native.busy = false;
                let entry = ChatEntry::new(ROLE_ERROR, message);
                match self.backend {
                    Backend::OpenCode => self.opencode_entries.push(entry),
                    Backend::RustCraft => self.rustcraft_entries.push(entry),
                }
            }
            ChatEvent::NativeHistory(history) => self.native.history = history,
            ChatEvent::NativeReply(text) => self
                .rustcraft_entries
                .push(ChatEntry::new(ROLE_ASSISTANT, text)),
            ChatEvent::NativeDone => self.native.busy = false,
        }
        true
    }

    /// Show a request, or queue it behind the visible one.
    fn enqueue_permission(&mut self, request: PendingPermission) {
        if self.permission.is_none() {
            self.permission = Some(request);
        } else if !self.pending_permissions.contains(&request) {
            self.pending_permissions.push_back(request);
        }
    }

    /// Drop the visible request and reveal the next queued one.
    pub fn advance_permission(&mut self) {
        self.permission = self.pending_permissions.pop_front();
    }

    /// Move the native conversation history into a task.
    pub fn take_native_history(&mut self) -> Vec<AgentChatMessage> {
        std::mem::take(&mut self.native.history)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustcraft_opencode::ModelCost;

    fn model(id: &str, provider: &str, input: f64) -> ModelInfo {
        ModelInfo {
            id: id.into(),
            model_id: id.into(),
            provider_id: provider.into(),
            name: id.to_uppercase(),
            cost: vec![ModelCost {
                input,
                output: input,
            }],
            enabled: true,
        }
    }

    #[test]
    fn deltas_accumulate_in_one_bubble() {
        let mut state = ChatState::default();
        state.opencode.session = Some("ses_1".into());
        state.apply(ChatEvent::Delta {
            session_id: "ses_1".into(),
            delta: "Hel".into(),
        });
        state.apply(ChatEvent::Delta {
            session_id: "ses_1".into(),
            delta: "lo".into(),
        });
        assert_eq!(state.opencode_entries.len(), 1);
        assert_eq!(state.opencode_entries[0].text, "Hello");
    }

    #[test]
    fn events_from_other_sessions_are_ignored() {
        let mut state = ChatState::default();
        state.opencode.session = Some("ses_1".into());
        assert!(!state.apply(ChatEvent::Delta {
            session_id: "ses_other".into(),
            delta: "noise".into(),
        }));
        assert!(state.opencode_entries.is_empty());
    }

    #[test]
    fn model_selection_survives_catalogue_refresh() {
        let mut state = ChatState::default();
        state.backend = Backend::OpenCode;
        state.apply(ChatEvent::Models(vec![
            model("free", "acme", 0.0),
            model("pro", "acme", 3.0),
        ]));
        assert_eq!(state.model_index(), 0);
        assert!(state.select_model(1).is_some());
        assert_eq!(state.opencode.model.as_ref().unwrap().id, "pro");

        state.apply(ChatEvent::Models(vec![
            model("pro", "acme", 3.0),
            model("new", "acme", 0.0),
        ]));
        assert_eq!(state.opencode.model.as_ref().unwrap().id, "pro");
    }

    #[test]
    fn replacing_history_drops_streamed_text() {
        let mut state = ChatState::default();
        state.apply(ChatEvent::Delta {
            session_id: "s".into(),
            delta: "partial".into(),
        });
        state.apply(ChatEvent::Replace {
            session_id: "s".into(),
            entries: vec![ChatEntry::new(ROLE_ASSISTANT, "final")],
        });
        assert_eq!(state.opencode_entries.len(), 1);
        assert_eq!(state.opencode_entries[0].text, "final");
    }

    #[test]
    fn backends_keep_separate_histories() {
        let mut state = ChatState::default();
        state
            .rustcraft_entries
            .push(ChatEntry::new(ROLE_USER, "native"));
        state
            .opencode_entries
            .push(ChatEntry::new(ROLE_USER, "external"));
        assert_eq!(state.entries()[0].text, "native");
        state.backend = Backend::OpenCode;
        assert_eq!(state.entries()[0].text, "external");
        assert_eq!(Backend::from_index(0), Backend::OpenCode);
        assert_eq!(Backend::from_index(1), Backend::RustCraft);
    }

    #[test]
    fn native_model_list_tracks_configuration() {
        let mut state = ChatState::default();
        state.native_models = vec!["acme/fast".into(), "acme/pro".into()];
        state.native_model = Some("acme/pro".into());
        assert_eq!(state.model_labels(), vec!["acme/fast", "acme/pro"]);
        assert_eq!(state.model_index(), 1);
        state.backend = Backend::OpenCode;
        assert_eq!(state.model_index(), -1);
    }

    #[test]
    fn diff_lines_are_classified_for_the_preview() {
        let diff = "--- a.rs\n+++ a.rs\n@@ -1,2 +1,2 @@\n-old();\n+new();\n same();";
        let kinds: Vec<i32> = diff_lines(diff).iter().map(|line| line.kind).collect();
        assert_eq!(kinds, vec![3, 3, 3, 2, 1, 0]);
        assert_eq!(diff_lines("").len(), 0);
    }

    #[test]
    fn permissions_queue_instead_of_overwriting() {
        let mut state = ChatState::default();
        let first = PendingPermission::Native {
            request_id: 1,
            title: "one".into(),
            detail: String::new(),
        };
        let second = PendingPermission::Edit {
            proposal_id: 2,
            title: "two".into(),
            diff: String::new(),
            paths: Vec::new(),
        };
        state.apply(ChatEvent::Permission(Some(first.clone())));
        state.apply(ChatEvent::Permission(Some(second.clone())));
        assert_eq!(state.permission, Some(first));
        assert_eq!(state.pending_permissions.len(), 1);

        state.advance_permission();
        assert_eq!(state.permission, Some(second));
        assert!(state.pending_permissions.is_empty());
    }

    #[test]
    fn opencode_permission_reply_clears_matching_request() {
        let request = rustcraft_opencode::PermissionRequest {
            id: "per_1".into(),
            session_id: "ses_1".into(),
            action: "edit".into(),
            resources: vec!["src/main.rs".into()],
            message: None,
            metadata: serde_json::Value::Null,
        };
        let mut state = ChatState::default();
        state.apply(ChatEvent::Permission(Some(
            PendingPermission::OpenCode(request),
        )));
        assert!(state.permission.is_some());

        // Another request id does not clear the visible card.
        state.apply(ChatEvent::PermissionReplied {
            session_id: "ses_1".into(),
            request_id: "per_other".into(),
        });
        assert!(state.permission.is_some());

        state.apply(ChatEvent::PermissionReplied {
            session_id: "ses_1".into(),
            request_id: "per_1".into(),
        });
        assert!(state.permission.is_none());
    }
}
