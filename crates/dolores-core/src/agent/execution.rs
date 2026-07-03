use crate::agent::ConversationStore;
use crate::context::{AgentContext, CompletionInput};
use crate::model::{ModelProfile, RigCompletionModel};
use crate::storage::PrivateDir;
use crate::tools::{create_multimodal_context_tools, ToolInvocationContext, ToolRegistry};
use crate::{Error, Result};
use anyhow::anyhow;
use futures_util::future::join_all;
use futures_util::StreamExt;
use rig_core::completion::{CompletionRequestBuilder, GetTokenUsage, ToolDefinition, Usage};
use rig_core::message::{AssistantContent, Message, Text, ToolCall, ToolChoice, UserContent};
use rig_core::streaming::StreamedAssistantContent;
use rig_core::OneOrMany;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use tokio::sync::Mutex;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ToolExecution {
    pub(crate) tool_call_id: String,
    pub(crate) tool_name: String,
    pub(crate) arguments: Value,
    pub(crate) ok: bool,
    pub(crate) output: ToolExecutionOutput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) enum ToolExecutionOutput {
    Text(String),
    TextWithSyntheticUserMessages {
        text: String,
        #[serde(skip)]
        messages: Vec<Message>,
    },
}

impl ToolExecutionOutput {
    pub(crate) fn tool_result_text(&self) -> &str {
        match self {
            Self::Text(text) => text,
            Self::TextWithSyntheticUserMessages { text, .. } => text,
        }
    }

    pub(crate) fn synthetic_user_messages(&self) -> &[Message] {
        match self {
            Self::Text(_) => &[],
            Self::TextWithSyntheticUserMessages { messages, .. } => messages,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentRunResult {
    #[serde(default)]
    pub status: AgentRunStatus,
    pub final_answer: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRunStatus {
    #[default]
    Completed,
    StopRequested,
    MaxTurns,
}

pub(crate) struct ExecutionAgentServices {
    pub(crate) tool_registry: Option<ToolRegistry>,
    pub(crate) private_dir: PrivateDir,
    pub(crate) conversation_store: ConversationStore,
    pub(crate) workspace_root: PathBuf,
    pub(crate) model_profile: Option<ModelProfile>,
    pub(crate) parallel_tool_calls: bool,
    pub(crate) max_parallel_tool_calls: usize,
}

pub(crate) struct ExecutionAgent {
    epoch: usize,
    context: Arc<Mutex<AgentContext>>,
    model: RigCompletionModel,
    tool_registry: ToolRegistry,
    private_dir: PrivateDir,
    conversation_store: ConversationStore,
    workspace_root: PathBuf,
    model_profile: Option<ModelProfile>,
    parallel_tool_calls: bool,
    max_parallel_tool_calls: usize,
}

impl ExecutionAgent {
    pub(crate) fn new(
        context: AgentContext,
        model: RigCompletionModel,
        services: ExecutionAgentServices,
    ) -> Self {
        let context = Arc::new(Mutex::new(context));
        let mut registry = ToolRegistry::default();
        let _ = registry.merge(create_multimodal_context_tools(context.clone()));
        if let Some(tools) = services.tool_registry {
            let _ = registry.merge(tools.into_tools());
        }
        Self {
            epoch: 0,
            context,
            model,
            tool_registry: registry,
            private_dir: services.private_dir,
            conversation_store: services.conversation_store,
            workspace_root: services.workspace_root,
            model_profile: services.model_profile,
            parallel_tool_calls: services.parallel_tool_calls,
            max_parallel_tool_calls: effective_max_parallel_tool_calls(
                services.max_parallel_tool_calls,
            ),
        }
    }

    pub(crate) async fn run_with_stop(
        &self,
        user_input: OneOrMany<UserContent>,
        max_turns: usize,
        stop_requested: Option<Arc<AtomicBool>>,
        run_id: &str,
    ) -> Result<AgentRunResult> {
        if max_turns == 0 {
            return Err(Error::msg("max_turns must be positive"));
        }
        let user_message = Message::User {
            content: user_input.clone(),
        };
        self.context
            .lock()
            .await
            .add_user_message(user_message.clone())?;
        self.conversation_store
            .log_message(user_message, self.epoch)
            .await?;

        let mut final_answer = String::new();
        let mut status = AgentRunStatus::MaxTurns;

        for _ in 0..max_turns {
            if is_stop_requested(&stop_requested) {
                status = AgentRunStatus::StopRequested;
                break;
            }

            let completion_input = self.context.lock().await.build_completion_input();
            let tools = self.tool_registry.to_rig_tools(self.model_profile.as_ref());

            let (choice, _raw, usage) = self.collect_rig_stream(completion_input, tools).await?;
            let assistant_content = assistant_text_from_choice(&choice);
            let tool_calls = tool_calls_from_choice(&choice);
            let assistant_message = Message::Assistant {
                id: None,
                content: choice,
            };
            self.context
                .lock()
                .await
                .push_message(assistant_message.clone());
            self.conversation_store
                .log_message(assistant_message, self.epoch)
                .await?;

            if !is_final_model_response(&assistant_content, &tool_calls) {
                if let Some(error) = soft_context_limit_error(usage, self.model_profile.as_ref()) {
                    return Err(error);
                }
            }

            let mut pending_synthetic_messages = Vec::new();
            let tool_executions = self.execute_tool_call_batches(&tool_calls, run_id).await;
            for (tc, execution) in tool_calls.iter().zip(tool_executions.iter()) {
                let result = execution.output.tool_result_text();
                self.context.lock().await.add_tool_message(&tc.id, result);
                self.conversation_store
                    .log_message(Message::tool_result(&tc.id, result), self.epoch)
                    .await?;
                pending_synthetic_messages
                    .extend(execution.output.synthetic_user_messages().iter().cloned());
            }
            for synthetic_message in pending_synthetic_messages {
                self.add_synthetic_user_message(synthetic_message).await?;
            }

            if is_final_model_response(&assistant_content, &tool_calls) {
                final_answer = assistant_content.clone();
                status = AgentRunStatus::Completed;
                break;
            }

            if is_stop_requested(&stop_requested) {
                status = AgentRunStatus::StopRequested;
                break;
            }
        }

        Ok(AgentRunResult {
            status,
            final_answer,
        })
    }

    pub(crate) async fn clone_context(&self) -> AgentContext {
        self.context.lock().await.clone()
    }

    pub(crate) async fn reset_context_history(&mut self) {
        self.context.lock().await.reset_history();
        self.epoch += 1
    }

    pub(crate) async fn set_context(&self, context: AgentContext) {
        *self.context.lock().await = context;
    }

    pub(crate) async fn set_model(
        &mut self,
        model: RigCompletionModel,
        model_profile: ModelProfile,
    ) {
        self.model = model;
        self.model_profile = Some(model_profile);
    }

    async fn collect_rig_stream(
        &self,
        input: CompletionInput,
        tools: Vec<ToolDefinition>,
    ) -> Result<(OneOrMany<AssistantContent>, Option<Value>, Usage)> {
        let mut builder = CompletionRequestBuilder::new(self.model.clone(), input.prompt)
            .messages(input.history)
            .temperature(0.7);
        if !tools.is_empty() {
            builder = builder.tools(tools).tool_choice(ToolChoice::Auto);
            builder = builder.additional_params(json!({
                "parallel_tool_calls": self.parallel_tool_calls
            }));
        }
        let mut stream = builder
            .stream()
            .await
            .map_err(|err| map_rig_stream_error("Rig stream call failed", err))?;
        let mut raw = Value::Null;
        while let Some(item) = stream.next().await {
            if let StreamedAssistantContent::Final(final_response) =
                item.map_err(|err| map_rig_stream_error("Rig stream item failed", err))?
            {
                raw = serde_json::to_value(final_response).map_err(|err| {
                    anyhow!("failed to serialize Rig stream final response: {err}")
                })?;
            }
        }
        let usage = stream.response.token_usage();
        Ok((stream.choice, Some(raw), usage))
    }

    async fn execute_tool_call(&self, tool_call: &ToolCall, run_id: &str) -> ToolExecution {
        let Some(tool) = self.tool_registry.get(&tool_call.function.name) else {
            let result = format!("Unknown tool: {}", tool_call.function.name);
            return ToolExecution {
                tool_call_id: tool_call.id.clone(),
                tool_name: tool_call.function.name.clone(),
                arguments: tool_call.function.arguments.clone(),
                ok: false,
                output: ToolExecutionOutput::Text(result),
            };
        };
        let invocation_context = ToolInvocationContext {
            tool_call_id: tool_call.id.clone(),
            tool_name: tool_call.function.name.clone(),
            run_id: run_id.to_string(),
            workspace_root: self.workspace_root.clone(),
            private_dir: self.private_dir.clone(),
            recorder: None,
        };
        match tool
            .run_with_context(invocation_context, tool_call.function.arguments.clone())
            .await
        {
            Ok(output) => {
                let result = output.result_text();
                let synthetic_user_messages = output.synthetic_user_messages().to_vec();
                ToolExecution {
                    tool_call_id: tool_call.id.clone(),
                    tool_name: tool_call.function.name.clone(),
                    arguments: tool_call.function.arguments.clone(),
                    ok: true,
                    output: if synthetic_user_messages.is_empty() {
                        ToolExecutionOutput::Text(result)
                    } else {
                        ToolExecutionOutput::TextWithSyntheticUserMessages {
                            text: result,
                            messages: synthetic_user_messages,
                        }
                    },
                }
            }
            Err(exc) => {
                let result = exc.to_string();
                ToolExecution {
                    tool_call_id: tool_call.id.clone(),
                    tool_name: tool_call.function.name.clone(),
                    arguments: tool_call.function.arguments.clone(),
                    ok: false,
                    output: ToolExecutionOutput::Text(result),
                }
            }
        }
    }

    async fn execute_tool_call_batches(
        &self,
        tool_calls: &[ToolCall],
        run_id: &str,
    ) -> Vec<ToolExecution> {
        run_batched_ordered(
            tool_calls,
            self.max_parallel_tool_calls,
            |tool_call| async move { self.execute_tool_call(&tool_call, run_id).await },
        )
        .await
    }

    async fn add_synthetic_user_message(&self, message: Message) -> Result<()> {
        self.context
            .lock()
            .await
            .add_user_message(message.clone())?;
        self.conversation_store
            .log_message(message, self.epoch)
            .await?;
        Ok(())
    }
}

fn is_stop_requested(stop_requested: &Option<Arc<AtomicBool>>) -> bool {
    stop_requested
        .as_ref()
        .map(|flag| flag.load(Ordering::Acquire))
        .unwrap_or(false)
}

fn effective_max_parallel_tool_calls(value: usize) -> usize {
    value.clamp(1, 16)
}

async fn run_batched_ordered<T, R, F, Fut>(items: &[T], max_parallel: usize, run: F) -> Vec<R>
where
    T: Clone,
    F: Fn(T) -> Fut,
    Fut: std::future::Future<Output = R>,
{
    let max_parallel = effective_max_parallel_tool_calls(max_parallel);
    let mut out = Vec::with_capacity(items.len());
    for chunk in items.chunks(max_parallel) {
        out.extend(join_all(chunk.iter().cloned().map(&run)).await);
    }
    out
}

fn reported_usage(usage: Usage) -> Option<Usage> {
    usage.has_values().then_some(usage)
}

fn soft_context_limit_error(usage: Usage, profile: Option<&ModelProfile>) -> Option<Error> {
    let usage = reported_usage(usage)?;
    soft_context_limit_error_from_total_tokens(usage.total_tokens as usize, profile)
}

fn soft_context_limit_error_from_total_tokens(
    total_tokens: usize,
    profile: Option<&ModelProfile>,
) -> Option<Error> {
    let profile = profile?;
    let max_context_tokens = profile.max_context_tokens?;
    if total_tokens <= max_context_tokens {
        return None;
    }
    Some(Error::context_limit(
        Some(total_tokens),
        Some(max_context_tokens),
        "model_profile",
        format!(
            "model_id={}, total_tokens={} exceeded configured max_context_tokens={}",
            profile.model_id, total_tokens, max_context_tokens
        ),
    ))
}

pub fn is_context_limit_error(error: &Error) -> bool {
    error.is_context_limit()
}

fn map_rig_stream_error(context: &str, err: impl std::fmt::Display) -> Error {
    let message = format!("{context}: {err}");
    if looks_like_context_limit_error(&message) {
        Error::context_limit(None, None, "provider", message)
    } else {
        anyhow!(message).into()
    }
}

fn looks_like_context_limit_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("context length")
        || lower.contains("context limit")
        || lower.contains("context window")
        || lower.contains("maximum context")
        || lower.contains("too many tokens")
        || (lower.contains("token") && lower.contains("limit"))
}

fn has_visible_assistant_text(text: &str) -> bool {
    !text.trim().is_empty()
}

fn assistant_text_from_choice(choice: &OneOrMany<AssistantContent>) -> String {
    let mut assistant = String::new();
    for item in choice.iter() {
        if let AssistantContent::Text(Text { text, .. }) = item {
            assistant.push_str(text);
        }
    }
    assistant
}

fn tool_calls_from_choice(choice: &OneOrMany<AssistantContent>) -> Vec<ToolCall> {
    let mut tool_calls = Vec::new();
    for item in choice.iter() {
        if let AssistantContent::ToolCall(tool_call) = item {
            tool_calls.push(tool_call.clone());
        }
    }
    tool_calls
}

fn is_final_model_response(assistant_content: &str, tool_calls: &[ToolCall]) -> bool {
    tool_calls.is_empty() && has_visible_assistant_text(assistant_content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rig_core::message::ToolFunction;
    use std::sync::atomic::AtomicUsize;
    use tokio::time::{sleep, Duration, Instant};

    #[test]
    fn final_response_requires_visible_assistant_text() {
        assert!(!is_final_model_response("  \n\t  ", &[]));
        assert!(is_final_model_response("done", &[]));
    }

    #[test]
    fn tool_calls_prevent_final_response_even_with_text() {
        let tool_calls = vec![ToolCall::new(
            "call_1".into(),
            ToolFunction::new("read_file".into(), json!({"path": "README.md"})),
        )];
        assert!(!is_final_model_response("done", &tool_calls));
    }

    #[tokio::test]
    async fn batched_runner_preserves_input_order() {
        let items = vec![1_u64, 2, 3];
        let result = run_batched_ordered(&items, 3, |item| async move {
            sleep(Duration::from_millis(40 - item * 10)).await;
            item
        })
        .await;

        assert_eq!(result, vec![1, 2, 3]);
    }

    #[tokio::test]
    async fn batched_runner_executes_each_batch_concurrently() {
        let items = vec![1_u64, 2, 3, 4];
        let started = Instant::now();
        let result = run_batched_ordered(&items, 4, |item| async move {
            sleep(Duration::from_millis(100)).await;
            item
        })
        .await;

        assert_eq!(result, items);
        assert!(
            started.elapsed() < Duration::from_millis(250),
            "expected concurrent batch, elapsed {:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn batched_runner_respects_max_parallel_batches() {
        let items = vec![1_u64, 2, 3, 4, 5];
        let active = Arc::new(AtomicUsize::new(0));
        let max_seen = Arc::new(AtomicUsize::new(0));

        let result = run_batched_ordered(&items, 2, {
            let active = active.clone();
            let max_seen = max_seen.clone();
            move |item| {
                let active = active.clone();
                let max_seen = max_seen.clone();
                async move {
                    let now = active.fetch_add(1, Ordering::AcqRel) + 1;
                    max_seen.fetch_max(now, Ordering::AcqRel);
                    sleep(Duration::from_millis(20)).await;
                    active.fetch_sub(1, Ordering::AcqRel);
                    item
                }
            }
        })
        .await;

        assert_eq!(result, items);
        assert_eq!(max_seen.load(Ordering::Acquire), 2);
    }

    #[test]
    fn max_parallel_tool_calls_is_clamped() {
        assert_eq!(effective_max_parallel_tool_calls(0), 1);
        assert_eq!(effective_max_parallel_tool_calls(8), 8);
        assert_eq!(effective_max_parallel_tool_calls(32), 16);
    }

    #[test]
    fn soft_context_limit_uses_model_profile_max_context_tokens() {
        let profile = ModelProfile::new(
            "test-model".to_string(),
            Default::default(),
            Some(10_000),
            Some(1_000),
        )
        .unwrap();

        assert!(soft_context_limit_error_from_total_tokens(10_000, Some(&profile)).is_none());
        let error = soft_context_limit_error_from_total_tokens(10_001, Some(&profile)).unwrap();
        assert!(error.is_context_limit());
        assert!(error.to_string().contains("test-model"));
    }
}
