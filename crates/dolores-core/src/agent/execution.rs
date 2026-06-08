use crate::context::{AgentContext, CompletionInput};
use crate::input::summarize_user_content;
use crate::model::{ModelProfile, RigCompletionModel};
use crate::storage::{AgentRunLogger, PrivateDir, SessionStore};
use crate::tools::{ToolInvocationContext, ToolRegistry, create_multimodal_context_tools};
use crate::utils::AsPosixPath;
use crate::{Error, Result};
use anyhow::anyhow;
use futures_util::StreamExt;
use futures_util::future::join_all;
use rig_core::OneOrMany;
use rig_core::completion::{CompletionRequestBuilder, GetTokenUsage, ToolDefinition, Usage};
use rig_core::message::{AssistantContent, Message, Text, ToolCall, ToolChoice, UserContent};
use rig_core::streaming::StreamedAssistantContent;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::Mutex;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolExecution {
    pub tool_call_id: String,
    pub tool_name: String,
    pub arguments: Value,
    pub ok: bool,
    pub output: ToolExecutionOutput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ToolExecutionOutput {
    Text(String),
    TextWithSyntheticUserMessages {
        text: String,
        #[serde(skip)]
        messages: Vec<Message>,
    },
}

impl ToolExecutionOutput {
    pub fn tool_result_text(&self) -> &str {
        match self {
            Self::Text(text) => text,
            Self::TextWithSyntheticUserMessages { text, .. } => text,
        }
    }

    pub fn synthetic_user_messages(&self) -> &[Message] {
        match self {
            Self::Text(_) => &[],
            Self::TextWithSyntheticUserMessages { messages, .. } => messages,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentTurn {
    pub request: Value,
    pub assistant_content: String,
    pub reasoning: String,
    pub tool_calls: Vec<ToolCall>,
    pub tool_executions: Vec<ToolExecution>,
    pub usage_prompt_tokens: Option<i64>,
    pub usage_completion_tokens: Option<i64>,
    pub usage_total_tokens: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentRunResult {
    #[serde(default)]
    pub status: AgentRunStatus,
    pub final_answer: String,
    pub turns: Vec<AgentTurn>,
    pub context_snapshot: Value,
    #[serde(default)]
    pub reboot_events: Vec<Value>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRunStatus {
    #[default]
    Completed,
    StopRequested,
    MaxTurns,
}

#[derive(Clone)]
pub struct ExecutionAgentServices {
    pub tool_registry: Option<ToolRegistry>,
    pub private_dir: PrivateDir,
    pub session_store: SessionStore,
    pub run_logger: AgentRunLogger,
    pub workspace_root: Option<PathBuf>,
    pub model_profile: Option<ModelProfile>,
    pub parallel_tool_calls: Option<bool>,
    pub max_parallel_tool_calls: Option<usize>,
}

#[derive(Clone)]
pub struct ExecutionAgent {
    context: Arc<Mutex<AgentContext>>,
    model: RigCompletionModel,
    tool_registry: ToolRegistry,
    private_dir: PathBuf,
    session_store: SessionStore,
    run_logger: AgentRunLogger,
    workspace_root: Option<PathBuf>,
    model_profile: Option<ModelProfile>,
    parallel_tool_calls: Option<bool>,
    max_parallel_tool_calls: usize,
}

impl ExecutionAgent {
    pub fn new(
        context: AgentContext,
        model: RigCompletionModel,
        services: ExecutionAgentServices,
    ) -> Self {
        let context = Arc::new(Mutex::new(context));
        let mut registry = ToolRegistry::default();
        let _ = registry.merge(create_multimodal_context_tools(context.clone()));
        if let Some(tools) = services.tool_registry {
            let _ = registry.merge(tools.all());
        }
        Self {
            context,
            model,
            tool_registry: registry,
            private_dir: services.private_dir.root.clone(),
            session_store: services.session_store,
            run_logger: services.run_logger,
            workspace_root: services.workspace_root,
            model_profile: services.model_profile,
            parallel_tool_calls: services.parallel_tool_calls,
            max_parallel_tool_calls: effective_max_parallel_tool_calls(
                services.max_parallel_tool_calls,
            ),
        }
    }

    pub async fn run_with_stop(
        &self,
        user_input: OneOrMany<UserContent>,
        max_turns: usize,
        stop_requested: Option<Arc<AtomicBool>>,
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
        self.persist_conversation_message(user_message).await?;

        let mut turns = Vec::new();
        let mut final_answer = String::new();
        let run_id = self
            .run_logger
            .active_run_id()
            .unwrap_or_else(|| Uuid::new_v4().simple().to_string());
        let mut status = AgentRunStatus::MaxTurns;

        for turn_idx in 0..max_turns {
            let turn_num = turn_idx + 1;
            if is_stop_requested(&stop_requested) {
                status = AgentRunStatus::StopRequested;
                self.log_turn_end(
                    turn_num,
                    json!({"turn": turn_num, "is_final": false, "stop_reason": "stop_requested_before_model_call"}),
                );
                break;
            }

            self.log_turn_start(turn_num);

            let completion_input = self.context.lock().await.build_completion_input();
            let request_messages = request_messages_snapshot(&completion_input);
            let tools = self.tool_registry.to_rig_tools(self.model_profile.as_ref());
            let request_snapshot = json!({
                "messages": request_messages,
                "tools": tools,
                "tool_choice": "auto",
                "request_run_id": run_id,
            });
            self.log_model_call(
                turn_num,
                json!({
                    "turn": turn_num,
                    "message_count": request_messages.len(),
                    "tool_count": tools.len(),
                    "request_run_id": run_id,
                    "request_snapshot": request_snapshot,
                }),
            );

            let (choice, raw, usage) = self.collect_rig_stream(completion_input, tools).await?;
            let assistant_content = assistant_text_from_choice(&choice);
            let reasoning = reasoning_text_from_choice(&choice);
            let tool_calls = tool_calls_from_choice(&choice);
            let assistant_message = Message::Assistant {
                id: None,
                content: choice,
            };
            self.context
                .lock()
                .await
                .push_message(assistant_message.clone());
            self.persist_conversation_message(assistant_message).await?;

            self.log_model_response(
                turn_num,
                json!({
                    "turn": turn_num,
                    "assistant_text": assistant_content,
                    "reasoning": reasoning,
                    "tool_calls": tool_calls,
                    "tool_call_count": tool_calls.len(),
                    "has_final_answer": is_final_model_response(&assistant_content, &tool_calls),
                    "finish_reason": "",
                    "usage_prompt_tokens": usage.map(|u| u.input_tokens as i64),
                    "usage_completion_tokens": usage.map(|u| u.output_tokens as i64),
                    "usage_total_tokens": usage.map(|u| u.total_tokens as i64),
                    "usage": usage_payload(usage, self.model_profile.as_ref()),
                    "assistant_content_chars": assistant_content.len(),
                    "reasoning_chars": reasoning.len(),
                    "raw": raw,
                }),
            );

            if !is_final_model_response(&assistant_content, &tool_calls) {
                if let Some(error) = soft_context_limit_error(usage, self.model_profile.as_ref()) {
                    return Err(error);
                }
            }

            let mut pending_synthetic_messages = Vec::new();
            let tool_executions = self.execute_tool_call_batches(&tool_calls, &run_id).await;
            for (tc, execution) in tool_calls.iter().zip(tool_executions.iter()) {
                let result = execution.output.tool_result_text();
                self.context.lock().await.add_tool_message(&tc.id, result);
                self.persist_conversation_message(Message::tool_result(&tc.id, result))
                    .await?;
                pending_synthetic_messages
                    .extend(execution.output.synthetic_user_messages().iter().cloned());
            }
            for synthetic_message in pending_synthetic_messages {
                self.add_synthetic_user_message(synthetic_message).await?;
            }

            turns.push(AgentTurn {
                request: request_snapshot,
                assistant_content: assistant_content.clone(),
                reasoning: reasoning.clone(),
                tool_calls: tool_calls.clone(),
                tool_executions,
                usage_prompt_tokens: usage.map(|u| u.input_tokens as i64),
                usage_completion_tokens: usage.map(|u| u.output_tokens as i64),
                usage_total_tokens: usage.map(|u| u.total_tokens as i64),
            });

            if is_final_model_response(&assistant_content, &tool_calls) {
                final_answer = assistant_content.clone();
                status = AgentRunStatus::Completed;
                self.log_turn_end(
                    turn_num,
                    json!({"turn": turn_num, "is_final": true, "final_answer": final_answer, "stop_reason": "no_tool_calls"}),
                );
                break;
            }

            self.log_turn_end(
                turn_num,
                json!({"turn": turn_num, "is_final": false, "stop_reason": "continue_after_tools"}),
            );
            if is_stop_requested(&stop_requested) {
                status = AgentRunStatus::StopRequested;
                self.log_run_event(
                    "run_stop_requested",
                    json!({"turn": turn_num, "stop_reason": "before_next_model_call"}),
                );
                break;
            }
        }

        Ok(AgentRunResult {
            status,
            final_answer,
            turns,
            context_snapshot: self.context_snapshot().await,
            reboot_events: Vec::new(),
        })
    }

    pub async fn context_snapshot(&self) -> Value {
        self.context.lock().await.snapshot()
    }

    pub(crate) async fn clone_context(&self) -> AgentContext {
        self.context.lock().await.clone()
    }

    pub(crate) async fn reset_context_history(&self) {
        self.context.lock().await.reset_history();
    }

    pub async fn set_context(&self, context: AgentContext) {
        *self.context.lock().await = context;
    }

    pub async fn set_model(&mut self, model: RigCompletionModel, model_profile: ModelProfile) {
        self.model = model;
        self.model_profile = Some(model_profile);
    }

    async fn collect_rig_stream(
        &self,
        input: CompletionInput,
        tools: Vec<ToolDefinition>,
    ) -> Result<(OneOrMany<AssistantContent>, Option<Value>, Option<Usage>)> {
        let mut builder = CompletionRequestBuilder::new(self.model.clone(), input.prompt)
            .messages(input.history)
            .temperature(0.7);
        if !tools.is_empty() {
            builder = builder.tools(tools).tool_choice(ToolChoice::Auto);
            if let Some(parallel_tool_calls) = self.parallel_tool_calls {
                builder = builder.additional_params(json!({
                    "parallel_tool_calls": parallel_tool_calls
                }));
            }
        }
        let mut stream = builder
            .stream()
            .await
            .map_err(|err| map_rig_stream_error("Rig stream call failed", err))?;
        let mut raw = Value::Null;
        while let Some(item) = stream.next().await {
            match item.map_err(|err| map_rig_stream_error("Rig stream item failed", err))? {
                StreamedAssistantContent::Text(Text { text, .. }) => {
                    self.run_logger.assistant_delta(&text);
                }
                StreamedAssistantContent::Reasoning(reasoning_block) => {
                    let text = reasoning_block.display_text();
                    self.run_logger.reasoning_delta(&text);
                }
                StreamedAssistantContent::ReasoningDelta {
                    reasoning: delta, ..
                } => {
                    self.run_logger.reasoning_delta(&delta);
                }
                StreamedAssistantContent::ToolCall { .. } => {}
                StreamedAssistantContent::ToolCallDelta { .. } => {}
                StreamedAssistantContent::Final(final_response) => {
                    raw = serde_json::to_value(final_response).map_err(|err| {
                        anyhow!("failed to serialize Rig stream final response: {err}")
                    })?;
                }
            }
        }
        let usage = stream
            .response
            .as_ref()
            .and_then(|response| response.token_usage());
        Ok((stream.choice, Some(raw), usage))
    }

    async fn execute_tool_call(&self, tool_call: &ToolCall, run_id: &str) -> ToolExecution {
        self.log_tool_start(
            json!({"tool_call_id": tool_call.id, "tool_name": tool_call.function.name, "arguments": tool_call.function.arguments}),
        );
        let Some(tool) = self.tool_registry.get(&tool_call.function.name).cloned() else {
            let result = format!("Unknown tool: {}", tool_call.function.name);
            self.log_tool_result(
                json!({"tool_call_id": tool_call.id, "tool_name": tool_call.function.name, "ok": false, "result": result}),
            );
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
        };
        match tool
            .run_with_context(invocation_context, tool_call.function.arguments.clone())
            .await
        {
            Ok(output) => {
                let result = output.result_text();
                let synthetic_user_messages = output.synthetic_user_messages().to_vec();
                self.log_tool_result(
                    json!({"tool_call_id": tool_call.id, "tool_name": tool_call.function.name, "ok": true, "result": result}),
                );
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
                self.log_tool_result(
                    json!({"tool_call_id": tool_call.id, "tool_name": tool_call.function.name, "ok": false, "result": result}),
                );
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
        self.persist_conversation_message_with_metadata(
            message.clone(),
            json!({
                "synthetic": true,
                "source": "tool",
            }),
        )
        .await?;
        let Message::User { content } = message else {
            return Ok(());
        };
        let summary = summarize_user_content(&content);
        self.log_run_event(
            "synthetic_user_message",
            json!({
                "text": summary,
                "input": content,
                "synthetic": true,
                "source": "tool",
            }),
        );
        Ok(())
    }

    async fn persist_conversation_message(&self, message: Message) -> Result<()> {
        self.persist_conversation_message_with_metadata(message, json!({}))
            .await
    }

    async fn persist_conversation_message_with_metadata(
        &self,
        message: Message,
        metadata: Value,
    ) -> Result<()> {
        let result = self
            .session_store
            .append_message_with_metadata(&message, &metadata)
            .await?;
        self.context
            .lock()
            .await
            .set_session_log(result.conversation_path.as_posix_path());
        Ok(())
    }

    fn log_turn_start(&self, turn: usize) {
        self.run_logger.turn_start(turn as i64);
    }

    fn log_model_call(&self, turn: usize, payload: Value) {
        self.run_logger.model_call(turn as i64, payload);
    }

    fn log_model_response(&self, turn: usize, payload: Value) {
        self.run_logger.model_response(turn as i64, payload);
    }

    fn log_turn_end(&self, turn: usize, payload: Value) {
        self.run_logger.turn_end(turn as i64, payload);
    }

    fn log_run_event(&self, event_type: &str, payload: Value) {
        self.run_logger.run_event(event_type, payload);
    }

    fn log_tool_start(&self, payload: Value) {
        self.run_logger.tool_start(None, payload);
    }

    fn log_tool_result(&self, payload: Value) {
        self.run_logger.tool_result(None, payload);
    }
}

fn is_stop_requested(stop_requested: &Option<Arc<AtomicBool>>) -> bool {
    stop_requested
        .as_ref()
        .map(|flag| flag.load(Ordering::Acquire))
        .unwrap_or(false)
}

fn effective_max_parallel_tool_calls(value: Option<usize>) -> usize {
    value.unwrap_or(8).clamp(1, 16)
}

async fn run_batched_ordered<T, R, F, Fut>(items: &[T], max_parallel: usize, run: F) -> Vec<R>
where
    T: Clone,
    F: Fn(T) -> Fut,
    Fut: std::future::Future<Output = R>,
{
    let max_parallel = effective_max_parallel_tool_calls(Some(max_parallel));
    let mut out = Vec::with_capacity(items.len());
    for chunk in items.chunks(max_parallel) {
        out.extend(join_all(chunk.iter().cloned().map(&run)).await);
    }
    out
}

fn request_messages_snapshot(input: &CompletionInput) -> Vec<Message> {
    input
        .history
        .iter()
        .chain(std::iter::once(&input.prompt))
        .cloned()
        .collect()
}

fn usage_payload(usage: Option<Usage>, profile: Option<&ModelProfile>) -> Value {
    let Some(usage) = usage else {
        return Value::Null;
    };
    let prompt_tokens = usage.input_tokens as i64;
    let completion_tokens = usage.output_tokens as i64;
    let total_tokens = usage.total_tokens as i64;
    let max_context_tokens = profile.map(|profile| profile.max_context_tokens as i64);
    let max_completion_tokens = profile.map(|profile| profile.max_completion_tokens as i64);
    let remaining_context_tokens =
        max_context_tokens.map(|limit| limit.saturating_sub(total_tokens).max(0));
    let remaining_context_percent = match (remaining_context_tokens, max_context_tokens) {
        (Some(remaining), Some(limit)) if limit > 0 => {
            Some(((remaining as f64 / limit as f64) * 100.0).max(0.0))
        }
        _ => None,
    };
    json!({
        "prompt_tokens": prompt_tokens,
        "completion_tokens": completion_tokens,
        "total_tokens": total_tokens,
        "max_context_tokens": max_context_tokens,
        "max_completion_tokens": max_completion_tokens,
        "remaining_context_tokens": remaining_context_tokens,
        "remaining_context_percent": remaining_context_percent,
    })
}

fn soft_context_limit_error(usage: Option<Usage>, profile: Option<&ModelProfile>) -> Option<Error> {
    let usage = usage?;
    soft_context_limit_error_from_total_tokens(usage.total_tokens as usize, profile)
}

fn soft_context_limit_error_from_total_tokens(
    total_tokens: usize,
    profile: Option<&ModelProfile>,
) -> Option<Error> {
    let profile = profile?;
    if total_tokens <= profile.max_context_tokens {
        return None;
    }
    Some(Error::context_limit(
        Some(total_tokens),
        Some(profile.max_context_tokens),
        "model_profile",
        format!(
            "model_id={}, total_tokens={} exceeded configured max_context_tokens={}",
            profile.model_id, total_tokens, profile.max_context_tokens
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

fn reasoning_text_from_choice(choice: &OneOrMany<AssistantContent>) -> String {
    let mut reasoning = String::new();
    for item in choice.iter() {
        if let AssistantContent::Reasoning(reasoning_block) = item {
            let text = reasoning_block.display_text();
            if !text.is_empty() {
                if !reasoning.is_empty() {
                    reasoning.push('\n');
                }
                reasoning.push_str(&text);
            }
        }
    }
    reasoning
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
    use rig_core::message::{Reasoning, ToolFunction};
    use std::sync::atomic::AtomicUsize;
    use tokio::time::{Duration, Instant, sleep};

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

    #[test]
    fn reasoning_is_read_from_choice() {
        let choice = OneOrMany::one(AssistantContent::Reasoning(Reasoning::new("think")));
        assert_eq!(reasoning_text_from_choice(&choice), "think");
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
        assert_eq!(effective_max_parallel_tool_calls(None), 8);
        assert_eq!(effective_max_parallel_tool_calls(Some(0)), 1);
        assert_eq!(effective_max_parallel_tool_calls(Some(32)), 16);
    }

    #[test]
    fn soft_context_limit_uses_model_profile_max_context_tokens() {
        let profile =
            ModelProfile::new("test-model".to_string(), Default::default(), 10_000, 1_000).unwrap();

        assert!(soft_context_limit_error_from_total_tokens(10_000, Some(&profile)).is_none());
        let error = soft_context_limit_error_from_total_tokens(10_001, Some(&profile)).unwrap();
        assert!(error.is_context_limit());
        assert!(error.to_string().contains("test-model"));
    }
}
