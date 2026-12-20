//! The agent loop: model requests, tool execution and permission requests.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use rustcraft_core::{
    events::{AgentId, IdeEvent},
    permissions::{Capability, PermissionLevel, PermissionManager},
    tools::{ToolContext, ToolError, ToolRegistry},
};
use serde_json::Value;
use tokio::sync::{broadcast, oneshot};

use crate::{
    AgentError,
    chat::{ChatMessage, ChatRequest, Role, ToolCall, ToolSpec},
    mode::AgentMode,
    provider::ModelProvider,
};

/// Tracks permission requests waiting for the user's decision.
///
/// The agent engine publishes [`IdeEvent::PermissionRequested`]; the UI shows
/// a prompt and answers with [`PermissionBroker::resolve`].
#[derive(Default)]
pub struct PermissionBroker {
    inner: Mutex<BrokerInner>,
}

#[derive(Default)]
struct BrokerInner {
    next_id: u64,
    pending: HashMap<u64, oneshot::Sender<bool>>,
}

impl PermissionBroker {
    /// Register a request, publish it as an event, and await the answer.
    pub fn request(
        &self,
        capability: Capability,
        summary: String,
        events: &broadcast::Sender<IdeEvent>,
        agent: AgentId,
    ) -> oneshot::Receiver<bool> {
        let (sender, receiver) = oneshot::channel();
        let request_id = {
            let mut inner = self.inner.lock().expect("permission broker lock");
            let id = inner.next_id;
            inner.next_id += 1;
            inner.pending.insert(id, sender);
            id
        };
        let _ = events.send(IdeEvent::PermissionRequested {
            request_id,
            agent,
            capability,
            summary,
        });
        receiver
    }

    /// Answer a pending request; false when the id is unknown.
    pub fn resolve(&self, request_id: u64, granted: bool) -> bool {
        let sender = {
            let mut inner = self.inner.lock().expect("permission broker lock");
            inner.pending.remove(&request_id)
        };
        match sender {
            Some(sender) => sender.send(granted).is_ok(),
            None => false,
        }
    }

    /// Number of unresolved requests.
    pub fn pending_count(&self) -> usize {
        self.inner
            .lock()
            .map(|inner| inner.pending.len())
            .unwrap_or(0)
    }
}

/// One executed (or refused) tool call.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentStep {
    pub tool: String,
    pub input: Value,
    pub output: String,
    /// True when the call was refused (mode policy, denial or user refusal).
    pub denied: bool,
}

/// Final answer plus everything the agent did on the way.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentReply {
    pub content: String,
    pub steps: Vec<AgentStep>,
}

/// The tool-calling agent loop.
pub struct AgentEngine {
    provider: Arc<dyn ModelProvider>,
    tools: Arc<ToolRegistry>,
    permissions: Arc<PermissionManager>,
    broker: Arc<PermissionBroker>,
    events: broadcast::Sender<IdeEvent>,
    project_root: PathBuf,
    max_steps: usize,
    proposals: Option<Arc<rustcraft_core::edits::ProposalBroker>>,
    /// Facts about the open project appended to the system prompt.
    project_context: Option<String>,
}

impl AgentEngine {
    pub fn new(
        provider: Arc<dyn ModelProvider>,
        tools: Arc<ToolRegistry>,
        permissions: Arc<PermissionManager>,
        broker: Arc<PermissionBroker>,
        events: broadcast::Sender<IdeEvent>,
        project_root: impl Into<PathBuf>,
    ) -> Self {
        Self {
            provider,
            tools,
            permissions,
            broker,
            events,
            project_root: project_root.into(),
            max_steps: 24,
            proposals: None,
            project_context: None,
        }
    }

    /// Facts about the open project (name, layout, workspace members)
    /// appended to the system prompt of every run.
    pub fn with_project_context(mut self, context: impl Into<String>) -> Self {
        self.project_context = Some(context.into());
        self
    }

    /// Route file edits through a proposal broker (diff preview + approval).
    pub fn with_proposals(
        mut self,
        proposals: Arc<rustcraft_core::edits::ProposalBroker>,
    ) -> Self {
        self.proposals = Some(proposals);
        self
    }

    /// Maximum model round-trips before giving up.
    pub fn with_max_steps(mut self, max_steps: usize) -> Self {
        self.max_steps = max_steps.max(1);
        self
    }

    /// Tools available in `mode`, as advertised to the model.
    fn tool_specs(&self, mode: AgentMode) -> Vec<ToolSpec> {
        self.tools
            .list()
            .into_iter()
            .filter(|tool| mode.allows_capability(tool.capability()))
            .map(|tool| ToolSpec {
                name: tool.name().to_string(),
                description: tool.description().to_string(),
                input_schema: tool.input_schema(),
            })
            .collect()
    }

    /// Run one user turn in `mode`, updating `history` in place.
    pub async fn run(
        &self,
        mode: AgentMode,
        history: &mut Vec<ChatMessage>,
        user_input: &str,
    ) -> Result<AgentReply, AgentError> {
        if history.first().map(|message| message.role) != Some(Role::System) {
            let mut prompt = mode.system_prompt().to_string();
            if let Some(context) = &self.project_context {
                prompt.push_str("\n\n");
                prompt.push_str(context);
            }
            history.insert(0, ChatMessage::system(prompt));
        }
        history.push(ChatMessage::user(user_input));

        let tools = self.tool_specs(mode);
        let mut steps = Vec::new();

        for _ in 0..self.max_steps {
            let request = ChatRequest {
                model: self.provider.model().to_string(),
                messages: history.clone(),
                tools: tools.clone(),
                temperature: 0.2,
            };
            let response = self.provider.complete(request).await?;

            if response.tool_calls.is_empty() {
                history.push(ChatMessage::assistant(&response.content));
                return Ok(AgentReply {
                    content: response.content,
                    steps,
                });
            }

            history.push(ChatMessage::assistant_tool_calls(
                if response.content.is_empty() {
                    None
                } else {
                    Some(response.content.clone())
                },
                response.tool_calls.clone(),
            ));

            for call in &response.tool_calls {
                let step = self.execute_tool(call, mode).await;
                history.push(ChatMessage::tool(&call.id, &step.output));
                steps.push(step);
            }
        }

        Err(AgentError::StepLimit {
            steps: self.max_steps,
        })
    }

    async fn execute_tool(&self, call: &ToolCall, mode: AgentMode) -> AgentStep {
        let base = AgentStep {
            tool: call.name.clone(),
            input: call.arguments.clone(),
            output: String::new(),
            denied: false,
        };

        let Some(tool) = self.tools.get(&call.name) else {
            return AgentStep {
                output: format!("error: unknown tool '{}'", call.name),
                denied: true,
                ..base
            };
        };
        if !mode.allows_capability(tool.capability()) {
            return AgentStep {
                output: format!(
                    "error: tool '{}' is not available in {} mode",
                    call.name,
                    mode.label()
                ),
                denied: true,
                ..base
            };
        }

        let mut ctx = ToolContext::new(
            &self.project_root,
            self.permissions.clone(),
            self.events.clone(),
        );
        if let Some(proposals) = &self.proposals {
            ctx = ctx.with_proposals(proposals.clone());
        }

        match tool.call(&ctx, call.arguments.clone()).await {
            Ok(output) => AgentStep {
                output: output.content,
                ..base
            },
            Err(ToolError::ApprovalRequired { capability }) => {
                let receiver = self.broker.request(
                    capability,
                    format!("Allow '{}' to use {}", call.name, capability),
                    &self.events,
                    AgentId::builtin(),
                );
                if !receiver.await.unwrap_or(false) {
                    return AgentStep {
                        output: format!("denied: {capability} was not approved by the user"),
                        denied: true,
                        ..base
                    };
                }
                // Allow just this call, then restore the previous policy.
                let previous = self.permissions.decide(capability);
                let mut rules = self.permissions.rules();
                rules.set(capability, PermissionLevel::Allow);
                self.permissions.set_rules(rules);

                let retry = tool.call(&ctx, call.arguments.clone()).await;

                let mut rules = self.permissions.rules();
                rules.set(capability, previous);
                self.permissions.set_rules(rules);

                match retry {
                    Ok(output) => AgentStep {
                        output: output.content,
                        ..base
                    },
                    Err(err) => AgentStep {
                        output: format!("error: {err}"),
                        denied: true,
                        ..base
                    },
                }
            }
            Err(err) => AgentStep {
                output: format!("error: {err}"),
                denied: matches!(err, ToolError::Denied(_)),
                ..base
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustcraft_core::{
        events::IdeEvent,
        tools::{BoxFuture, IdeTool, ToolOutput},
    };
    use serde_json::json;

    use crate::{
        chat::ModelResponse,
        provider::{ModelProvider, ProviderFuture},
    };

    struct MockProvider {
        responses: Mutex<std::collections::VecDeque<ModelResponse>>,
    }

    impl MockProvider {
        fn new(responses: Vec<ModelResponse>) -> Self {
            Self {
                responses: Mutex::new(responses.into()),
            }
        }
    }

    impl ModelProvider for MockProvider {
        fn id(&self) -> &str {
            "mock"
        }

        fn model(&self) -> &str {
            "mock-model"
        }

        fn complete<'a>(&'a self, _request: ChatRequest) -> ProviderFuture<'a> {
            Box::pin(async move {
                Ok(self
                    .responses
                    .lock()
                    .unwrap()
                    .pop_front()
                    .expect("scripted response"))
            })
        }
    }

    struct MockTool {
        calls: Arc<Mutex<Vec<Value>>>,
        require: Option<Capability>,
    }

    impl MockTool {
        fn new(require: Option<Capability>) -> Self {
            Self {
                calls: Arc::new(Mutex::new(Vec::new())),
                require,
            }
        }
    }

    impl IdeTool for MockTool {
        fn name(&self) -> &str {
            "edit_file"
        }

        fn description(&self) -> &str {
            "Mock edit tool"
        }

        fn input_schema(&self) -> Value {
            json!({ "type": "object" })
        }

        fn capability(&self) -> Option<Capability> {
            Some(Capability::EditFiles)
        }

        fn call<'a>(
            &'a self,
            ctx: &'a ToolContext,
            input: Value,
        ) -> BoxFuture<'a, Result<ToolOutput, ToolError>> {
            Box::pin(async move {
                if let Some(capability) = self.require {
                    ctx.permissions.ensure(capability)?;
                }
                self.calls.lock().unwrap().push(input);
                Ok(ToolOutput::text("edited ok"))
            })
        }
    }

    fn tool_call() -> ModelResponse {
        ModelResponse {
            content: String::new(),
            tool_calls: vec![ToolCall {
                id: "call-1".into(),
                name: "edit_file".into(),
                arguments: json!({ "path": "x.rs" }),
            }],
        }
    }

    fn final_answer() -> ModelResponse {
        ModelResponse {
            content: "done".into(),
            tool_calls: Vec::new(),
        }
    }

    fn engine(
        permissions: Arc<PermissionManager>,
        tool: Arc<MockTool>,
        broker: Arc<PermissionBroker>,
        events: broadcast::Sender<IdeEvent>,
        root: &std::path::Path,
    ) -> AgentEngine {
        let mut registry = ToolRegistry::new();
        registry.register(tool);
        AgentEngine::new(
            Arc::new(MockProvider::new(vec![tool_call(), final_answer()])),
            Arc::new(registry),
            permissions,
            broker,
            events,
            root,
        )
    }

    #[tokio::test]
    async fn project_context_is_appended_to_system_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let permissions = Arc::new(PermissionManager::new(dir.path()));
        let tool = Arc::new(MockTool::new(None));
        let broker = Arc::new(PermissionBroker::default());
        let (events, _rx) = broadcast::channel(16);
        let engine = engine(permissions, tool, broker, events, dir.path())
            .with_project_context("Project: demo\nRoot: C:/demo");

        let mut history = Vec::new();
        engine
            .run(AgentMode::Code, &mut history, "hello")
            .await
            .unwrap();

        assert_eq!(history[0].role, Role::System);
        let prompt = history[0].content.as_deref().unwrap();
        assert!(prompt.contains("Project: demo"), "prompt: {prompt}");
        assert!(prompt.contains("Root: C:/demo"), "prompt: {prompt}");
    }

    #[tokio::test]
    async fn code_mode_executes_tools() {
        let dir = tempfile::tempdir().unwrap();
        let permissions = Arc::new(PermissionManager::new(dir.path()));
        let tool = Arc::new(MockTool::new(None));
        let broker = Arc::new(PermissionBroker::default());
        let (events, _rx) = broadcast::channel(16);
        let engine = engine(permissions, tool.clone(), broker, events, dir.path());

        let mut history = Vec::new();
        let reply = engine
            .run(AgentMode::Code, &mut history, "edit x.rs")
            .await
            .unwrap();

        assert_eq!(reply.content, "done");
        assert_eq!(reply.steps.len(), 1);
        assert!(!reply.steps[0].denied);
        assert_eq!(reply.steps[0].output, "edited ok");
        assert_eq!(tool.calls.lock().unwrap().len(), 1);
        assert_eq!(history[0].role, Role::System);
        assert!(history.iter().any(|message| message.role == Role::Tool));
    }

    #[tokio::test]
    async fn read_only_mode_blocks_edit_tools() {
        let dir = tempfile::tempdir().unwrap();
        let permissions = Arc::new(PermissionManager::new(dir.path()));
        let tool = Arc::new(MockTool::new(None));
        let broker = Arc::new(PermissionBroker::default());
        let (events, _rx) = broadcast::channel(16);
        let engine = engine(permissions, tool.clone(), broker, events, dir.path());

        let mut history = Vec::new();
        let reply = engine
            .run(AgentMode::Ask, &mut history, "edit x.rs")
            .await
            .unwrap();

        assert_eq!(reply.content, "done");
        assert!(reply.steps[0].denied);
        assert!(tool.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn approval_flow_grants_one_call() {
        let dir = tempfile::tempdir().unwrap();
        // Default rules require approval for EditFiles.
        let permissions = Arc::new(PermissionManager::new(dir.path()));
        let tool = Arc::new(MockTool::new(Some(Capability::EditFiles)));
        let broker = Arc::new(PermissionBroker::default());
        let (events, mut event_rx) = broadcast::channel(16);

        let resolver = broker.clone();
        tokio::spawn(async move {
            while let Ok(event) = event_rx.recv().await {
                if let IdeEvent::PermissionRequested { request_id, .. } = event {
                    resolver.resolve(request_id, true);
                    break;
                }
            }
        });

        let engine = engine(permissions.clone(), tool.clone(), broker, events, dir.path());
        let mut history = Vec::new();
        let reply = engine
            .run(AgentMode::Code, &mut history, "edit x.rs")
            .await
            .unwrap();

        assert!(!reply.steps[0].denied);
        assert_eq!(tool.calls.lock().unwrap().len(), 1);
        // The temporary grant is reverted.
        assert_eq!(
            permissions.decide(Capability::EditFiles),
            PermissionLevel::Ask
        );
    }

    #[tokio::test]
    async fn approval_refusal_skips_tool() {
        let dir = tempfile::tempdir().unwrap();
        let permissions = Arc::new(PermissionManager::new(dir.path()));
        let tool = Arc::new(MockTool::new(Some(Capability::EditFiles)));
        let broker = Arc::new(PermissionBroker::default());
        let (events, mut event_rx) = broadcast::channel(16);

        let resolver = broker.clone();
        tokio::spawn(async move {
            while let Ok(event) = event_rx.recv().await {
                if let IdeEvent::PermissionRequested { request_id, .. } = event {
                    resolver.resolve(request_id, false);
                    break;
                }
            }
        });

        let engine = engine(permissions, tool.clone(), broker, events, dir.path());
        let mut history = Vec::new();
        let reply = engine
            .run(AgentMode::Code, &mut history, "edit x.rs")
            .await
            .unwrap();

        assert!(reply.steps[0].denied);
        assert!(tool.calls.lock().unwrap().is_empty());
    }
}
