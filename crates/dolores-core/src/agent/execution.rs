use crate::context::{AgentContext, CompletionInput};
use crate::input::{
    file_path_to_url, image_media_type, materialize_user_content, summarize_user_content,
};
use crate::model::RigCompletionModel;
use crate::storage::{AgentRunLogger, PrivateDir, SessionStore};
use crate::tools::{
    SYNTHETIC_IMAGE_ATTACHMENT_KIND, SYNTHETIC_USER_ATTACHMENT_MARKER, ToolRegistry,
    create_multimodal_context_tools, create_virtual_memory_tools,
};
use crate::utils::AsPosixPath;
use crate::{Error, Result};
use anyhow::{Context, anyhow};
use futures_util::StreamExt;
use rig_core::OneOrMany;
use rig_core::completion::{CompletionRequestBuilder, GetTokenUsage, ToolDefinition, Usage};
use rig_core::message::{
    AssistantContent, ImageDetail, Message, Text, ToolCall, ToolChoice, UserContent,
};
use rig_core::streaming::StreamedAssistantContent;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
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
    pub parallel_tool_calls: Option<bool>,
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
    parallel_tool_calls: Option<bool>,
}

impl ExecutionAgent {
    pub fn new(
        context: AgentContext,
        model: RigCompletionModel,
        services: ExecutionAgentServices,
    ) -> Self {
        let context = Arc::new(Mutex::new(context));
        let mut registry = ToolRegistry::default();
        let _ = registry.merge(create_virtual_memory_tools(context.clone()));
        let _ = registry.merge(create_multimodal_context_tools());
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
            parallel_tool_calls: services.parallel_tool_calls,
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

            let completion_input = {
                let mut ctx = self.context.lock().await;
                ctx.build_completion_input()
            };
            let tools = self.tool_registry.to_rig_tools();
            let request_messages = request_messages_snapshot(&completion_input);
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
                    "assistant_content_chars": assistant_content.len(),
                    "reasoning_chars": reasoning.len(),
                    "raw": raw,
                }),
            );

            let mut tool_executions = Vec::new();
            let mut pending_synthetic_messages = Vec::new();
            for tc in &tool_calls {
                let execution = self.execute_tool_call(tc, &run_id).await;
                let result = execution.output.tool_result_text();
                self.context.lock().await.add_tool_message(&tc.id, result);
                self.persist_conversation_message(Message::tool_result(&tc.id, result))
                    .await?;
                pending_synthetic_messages
                    .extend(execution.output.synthetic_user_messages().iter().cloned());
                tool_executions.push(execution);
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

    pub async fn set_context(&self, context: AgentContext) {
        *self.context.lock().await = context;
    }

    pub async fn set_model(&mut self, model: RigCompletionModel) {
        self.model = model;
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
                StreamedAssistantContent::Text(Text { text }) => {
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
        match tool.run(tool_call.function.arguments.clone()).await {
            Ok(output) => {
                let synthetic_user_messages = match self
                    .synthetic_user_messages_from_tool_output(
                        &output,
                        &tool_call.id,
                        &tool_call.function.name,
                        run_id,
                    )
                    .await
                {
                    Ok(messages) => messages,
                    Err(exc) => {
                        let result = format!(
                            "Tool returned an attachment marker, but Dolores failed to attach it to the next model request: {exc}"
                        );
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
                    }
                };
                let result = stringify_output(&output);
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

    async fn synthetic_user_messages_from_tool_output(
        &self,
        output: &Value,
        tool_call_id: &str,
        tool_name: &str,
        run_id: &str,
    ) -> Result<Vec<Message>> {
        if output.get("type").and_then(Value::as_str) != Some(SYNTHETIC_USER_ATTACHMENT_MARKER) {
            return Ok(Vec::new());
        }
        let attachment_kind = output
            .get("attachment_kind")
            .and_then(Value::as_str)
            .unwrap_or("");
        if attachment_kind != SYNTHETIC_IMAGE_ATTACHMENT_KIND {
            return Ok(Vec::new());
        }
        let image_id = output
            .get("image_id")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| anyhow!("synthetic image attachment is missing image_id"))?;
        let source = output
            .get("source")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| anyhow!("synthetic image attachment is missing source"))?;
        let mime = output
            .get("mime")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .unwrap_or("image/png");
        let media_type =
            image_media_type(mime).ok_or_else(|| anyhow!("unsupported image MIME type: {mime}"))?;
        let description = output
            .get("description")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .unwrap_or("image attached by tool");
        let label = output
            .get("label")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .unwrap_or(image_id);
        let resolved_path = resolve_attachment_reference(source, self.workspace_root.as_deref());
        let source_url = if is_http_url(source) {
            source.to_string()
        } else {
            file_path_to_url(&resolved_path)
        };
        let text = format!(
            "Synthetic image attachment from tool `{tool_name}`.\n\
             - tool_call_id: {tool_call_id}\n\
             - image_id: {image_id}\n\
             - label: {label}\n\
             - image_source: {source}\n\
             - resolved_path: {}\n\
             - mime: {mime}\n\
             - description: {description}\n\n\
             Use image_id `{image_id}` or label `{label}` when referring to this image.",
            resolved_path.as_posix_path()
        );
        let content = OneOrMany::many(vec![
            UserContent::text(text),
            UserContent::image_url(source_url, Some(media_type), Some(ImageDetail::Auto)),
        ])
        .map_err(|_| anyhow!("synthetic image message must contain content"))?;
        let content = materialize_user_content(content, &self.private_dir, run_id)
            .await
            .with_context(|| {
                format!("failed to materialize synthetic image attachment {image_id}")
            })?;
        Ok(vec![Message::User { content }])
    }

    async fn add_synthetic_user_message(&self, message: Message) -> Result<()> {
        self.context
            .lock()
            .await
            .add_user_message(message.clone())?;
        self.persist_conversation_message(message.clone()).await?;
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
        let result = self.session_store.append_message(&message).await?;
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

fn request_messages_snapshot(input: &CompletionInput) -> Vec<Message> {
    input
        .history
        .iter()
        .chain(std::iter::once(&input.prompt))
        .cloned()
        .collect()
}

fn stringify_output(output: &Value) -> String {
    if let Some(s) = output.as_str() {
        s.to_string()
    } else {
        serde_json::to_string(output).unwrap_or_else(|_| output.to_string())
    }
}

fn resolve_attachment_reference(reference: &str, workspace_root: Option<&Path>) -> PathBuf {
    if is_http_url(reference) {
        return PathBuf::from(reference);
    }
    let without_scheme = reference.strip_prefix("file://").unwrap_or(reference);
    let path = PathBuf::from(without_scheme);
    if path.is_absolute() {
        path
    } else {
        workspace_root.map(|root| root.join(&path)).unwrap_or(path)
    }
}

fn is_http_url(reference: &str) -> bool {
    reference.starts_with("http://") || reference.starts_with("https://")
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
        if let AssistantContent::Text(Text { text }) = item {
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
}
