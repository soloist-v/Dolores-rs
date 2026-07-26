use crate::Result;
use crate::agent::ConversationStore;
use crate::agent::cache::{StreamCache, StreamContent};
use crate::agent::error::AgentRunError;
use crate::agent::tool::ToolExecution;
use crate::agent::usage::UsageProfile;
use crate::context::{AgentContext, CompletionInput};
use crate::model::{ModelProfile, RigCompletionModel};
use crate::service::notify::ServiceNotification;
use crate::storage::PrivateDir;
use crate::tools::{
    ToolExecutionMode, ToolHandlerOutput, ToolInvocationContext, ToolRegistry, context_reset,
    create_multimodal_context_tools,
};
use futures_util::StreamExt;
use futures_util::future::join_all;
use rig_core::OneOrMany;
use rig_core::completion::{CompletionRequestBuilder, GetTokenUsage, ToolDefinition, Usage};
use rig_core::message::{
    AssistantContent, Message, Text, ToolCall, ToolChoice, ToolResult, UserContent,
};
use rig_core::streaming::StreamedAssistantContent;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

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

pub enum ExecutionRunOut {
    RunFinished(AgentRunResult),
    ContextResetRequested { summary: String },
}

pub struct ExecutionAgentServices {
    pub tool_registry: Option<ToolRegistry>,
    pub private_dir: PrivateDir,
    pub conversation_store: ConversationStore,
    pub workspace_root: PathBuf,
    pub model_profile: ModelProfile,
    pub epoch: i64,
}

pub struct ExecutionAgent {
    id: String,
    epoch: i64,
    cache: Arc<StreamCache>,
    context: Arc<parking_lot::Mutex<AgentContext>>,
    model: RigCompletionModel,
    tool_registry: Arc<parking_lot::Mutex<ToolRegistry>>,
    private_dir: PrivateDir,
    conversation_store: ConversationStore,
    workspace_root: PathBuf,
    model_profile: ModelProfile,
}

impl ExecutionAgent {
    pub fn new(
        id: String,
        context: Arc<parking_lot::Mutex<AgentContext>>,
        model: RigCompletionModel,
        services: ExecutionAgentServices,
    ) -> Self {
        let mut registry = services
            .tool_registry
            .unwrap_or_else(|| ToolRegistry::default());
        let _ = registry.merge(create_multimodal_context_tools(context.clone()));
        registry.disable(context_reset::NAME);
        Self {
            id,
            epoch: services.epoch,
            cache: Arc::new(StreamCache::new(128)),
            context,
            model,
            tool_registry: Arc::new(parking_lot::Mutex::new(registry)),
            private_dir: services.private_dir,
            conversation_store: services.conversation_store,
            workspace_root: services.workspace_root,
            model_profile: services.model_profile,
        }
    }

    #[inline(always)]
    pub fn id(&self) -> &str {
        self.id.as_str()
    }

    pub fn clone_stream_cache(&self) -> Arc<StreamCache> {
        self.cache.clone()
    }

    pub(super) async fn run_with_stop(
        &mut self,
        user_input: Vec<UserContent>,
        max_turns: usize,
        stop_requested: Option<CancellationToken>,
        run_id: &str,
    ) -> Result<ExecutionRunOut, AgentRunError> {
        if max_turns == 0 {
            return Err(AgentRunError::MaxTurnsIllegal);
        }

        self.cache.clear().await;

        if user_input.is_empty() {
            crate::info!("no user input, will be resume agent");
        } else {
            let user_message = Message::User {
                content: OneOrMany::many(user_input).unwrap(),
            };
            self.context
                .lock()
                .add_user_message(user_message.clone())
                .map_err(|e| AgentRunError::AddUserMessageError(e.to_string()))?;
            self.conversation_store
                .log_message(user_message, self.epoch, None, false, None)
                .await
                .map_err(|e| AgentRunError::LogMessageError(e.to_string()))?;
        }

        let mut final_answer = String::new();
        let mut status = AgentRunStatus::MaxTurns;

        for _ in 0..max_turns {
            if is_stop_requested(&stop_requested) {
                status = AgentRunStatus::StopRequested;
                break;
            }

            let completion_input = self.context.lock().build_completion_input();
            let tools = self.tool_registry.lock().to_rig_tools(&self.model_profile);
            let request_tool_names = tools
                .iter()
                .map(|tool| tool.name.clone())
                .collect::<BTreeSet<_>>();
            let mut retry_count = 0;
            let (choice, usage) = 'outer: loop {
                match self
                    .collect_rig_stream(completion_input.clone(), tools.clone(), &stop_requested)
                    .await
                {
                    Ok(a) => {
                        self.cache.clear().await;
                        break 'outer a;
                    }
                    Err(AgentRunError::CompletionError(error))
                        if retry_count < self.model_profile.max_retries
                            && !is_stop_requested(&stop_requested) =>
                    {
                        retry_count += 1;
                        crate::warn!(
                            "model request failed; retrying {retry_count}/{}: {error}",
                            self.model_profile.max_retries
                        );
                        self.cache.clear().await;
                        crate::service::notify::service_notify(
                            ServiceNotification::stream_cache_cleaned(self.id.as_str()),
                        );
                        crate::service::notify::service_notify(
                            ServiceNotification::agent_completion_error(
                                self.id.as_str(),
                                retry_count,
                                error,
                            ),
                        );
                    }
                    Err(error) => return Err(error),
                };
            };
            crate::service::notify::service_notify(ServiceNotification::stream_cache_cleaned(
                self.id.as_str(),
            ));

            let assistant_content = assistant_text_from_choice(&choice);
            let tool_calls = tool_calls_from_choice(&choice);
            let assistant_message = Message::Assistant {
                id: None,
                content: choice,
            };
            let is_final = is_final_model_response(&assistant_content, &tool_calls);
            let assistant_ext_data = {
                let registry = self.tool_registry.lock();
                assistant_message_ext_data(&tool_calls, |name| {
                    registry.get(name).map(|tool| (tool.emoji(), tool.origin()))
                })
            };
            self.context.lock().push_message(assistant_message.clone());
            self.conversation_store
                .log_message(
                    assistant_message,
                    self.epoch,
                    None,
                    is_final,
                    Some(assistant_ext_data),
                )
                .await
                .map_err(|e| AgentRunError::LogMessageError(e.to_string()))?;

            let tool_executions = self
                .execute_tool_call_batches(
                    &tool_calls,
                    &request_tool_names,
                    run_id,
                    stop_requested.clone(),
                )
                .await;
            let mut pending_synthetic_messages = Vec::new();
            let mut context_resets = None;
            for (tc, execution) in tool_calls.iter().zip(tool_executions.iter()) {
                let result = execution.output.result();
                let tool_res_msg = Message::User {
                    content: OneOrMany::one(UserContent::ToolResult(ToolResult {
                        id: (&tc.id).into(),
                        call_id: None,
                        content: OneOrMany::one(result),
                    })),
                };
                self.context.lock().add_tool_message(tool_res_msg.clone());
                self.conversation_store
                    .log_message(tool_res_msg, self.epoch, None, false, None)
                    .await
                    .map_err(|e| AgentRunError::LogMessageError(e.to_string()))?;
                pending_synthetic_messages.extend(
                    execution
                        .output
                        .synthetic_user_messages()
                        .iter()
                        .cloned()
                        .map(|a| (a, tc.function.name.as_str())),
                );
                if execution.ok {
                    if let Some(context_reset) = execution.output.context_reset_summary() {
                        context_resets = Some(context_reset);
                    }
                }
            }
            for (synthetic_message, func_name) in pending_synthetic_messages {
                self.add_synthetic_user_message(synthetic_message, func_name)
                    .await
                    .map_err(|e| AgentRunError::AddSyntheticUserMessageError(e.to_string()))?;
            }
            self.conversation_store
                .update_last_ext_data(json!({
                    "is_end": true,
                    "usage": super::usage::Usage {
                        usage,
                        profile: UsageProfile {
                            max_context_tokens: self.model_profile.max_context_tokens,
                            max_completion_tokens: self.model_profile.max_completion_tokens,
                        },
                    },
                }))
                .await
                .map_err(|e| AgentRunError::UpdateLastExtDataError(e.to_string()))?;

            if let Some(summary) = context_resets {
                return Ok(ExecutionRunOut::ContextResetRequested {
                    summary: summary.to_string(),
                });
            }

            if is_final {
                final_answer = assistant_content.clone();
                status = AgentRunStatus::Completed;
                break;
            }

            let max_context_tokens = self.model_profile.max_context_tokens.unwrap_or(usize::MAX);
            if usage.total_tokens > max_context_tokens as u64 {
                self.tool_registry.lock().enable(context_reset::NAME);
            }

            if is_stop_requested(&stop_requested) {
                status = AgentRunStatus::StopRequested;
                break;
            }
        }

        Ok(ExecutionRunOut::RunFinished(AgentRunResult {
            status,
            final_answer,
        }))
    }

    pub(super) async fn start_new_epoch(&mut self) {
        self.context.lock().reset_history(None);
        self.epoch += 1
    }

    pub(super) fn reload_context_history(&mut self, history: Vec<Message>, epoch: i64) {
        self.context.lock().reset_history(Some(history));
        self.epoch = epoch;
    }

    pub fn set_model(&mut self, model: RigCompletionModel, model_profile: ModelProfile) {
        self.model = model;
        self.model_profile = model_profile;
    }

    async fn collect_rig_stream(
        &self,
        input: CompletionInput,
        tools: Vec<ToolDefinition>,
        stop_requested: &Option<CancellationToken>,
    ) -> Result<(OneOrMany<AssistantContent>, Usage), AgentRunError> {
        let mut builder = CompletionRequestBuilder::new(self.model.clone(), input.prompt)
            .messages(input.history)
            .temperature(self.model_profile.temperature);
        let mut params = self.model_profile.additional_params.clone();
        if !tools.is_empty() {
            builder = builder.tools(tools).tool_choice(ToolChoice::Auto);
            if params.get("parallel_tool_calls").is_none() {
                params["parallel_tool_calls"] = json!(true);
            }
        }
        if params.as_object().is_some_and(|params| !params.is_empty()) {
            builder = builder.additional_params(params);
        }
        let session_id = self.conversation_store.session_id();
        let fut1 = async {
            let mut stream = builder.stream().await.map_err(|err| {
                let new = map_rig_stream_error("Rig stream call failed", &err);
                new.unwrap_or_else(|| AgentRunError::CompletionError(err.to_string()))
            })?;
            while let Some(item) = stream.next().await {
                match item {
                    Ok(assistant) => match assistant {
                        StreamedAssistantContent::Text(delta) => {
                            self.cache.push(StreamContent::Text(delta)).await;
                            crate::service::notify::service_notify(
                                ServiceNotification::conversation_delta_changed(session_id),
                            );
                        }
                        StreamedAssistantContent::ToolCall { .. } => {}
                        StreamedAssistantContent::ToolCallDelta { .. } => {}
                        StreamedAssistantContent::Reasoning(_) => {}
                        StreamedAssistantContent::ReasoningDelta { id, reasoning } => {
                            self.cache
                                .push(StreamContent::ReasoningDelta { id, reasoning })
                                .await;
                            crate::service::notify::service_notify(
                                ServiceNotification::conversation_delta_changed(session_id),
                            );
                        }
                        StreamedAssistantContent::Final(_) => {
                            crate::info!("StreamedAssistantContent::Final")
                        }
                        StreamedAssistantContent::Unknown(data) => {
                            crate::error!("StreamedAssistantContent::Unknown: {}", data)
                        }
                    },
                    Err(e) => {
                        crate::error!("Rig stream encountered an error: {}", e);
                        return Err(map_rig_stream_error("Rig stream call failed", &e)
                            .unwrap_or_else(|| AgentRunError::CompletionError(e.to_string())));
                    }
                }
            }
            let usage = stream.response.token_usage();
            let choice = stream.choice;
            Result::<_, AgentRunError>::Ok((choice, usage))
        };
        match stop_requested {
            None => {
                let (choice, usage) = fut1.await?;
                Ok((choice, usage))
            }
            Some(cancel) => {
                tokio::select! {
                    res = fut1 => {
                        let (choice, usage) = res?;
                        return Ok((choice, usage));
                    }
                    _ = cancel.cancelled() => {
                        return Err(AgentRunError::StreamCancel);
                    }
                }
            }
        }
    }

    async fn execute_tool_call(
        &self,
        tool_call: &ToolCall,
        request_tool_names: &BTreeSet<String>,
        run_id: &str,
        stop_requested: Option<CancellationToken>,
    ) -> ToolExecution {
        if !request_tool_names.contains(&tool_call.function.name) {
            let result = format!(
                "Tool was not exposed for this model request: {}",
                tool_call.function.name
            );
            return ToolExecution {
                tool_call: tool_call.clone(),
                output: ToolHandlerOutput::Text(result),
                ok: false,
            };
        }
        let Some(tool) = self
            .tool_registry
            .lock()
            .get_cloned(&tool_call.function.name)
        else {
            let result = format!("Unknown tool: {}", tool_call.function.name);
            return ToolExecution {
                tool_call: tool_call.clone(),
                output: ToolHandlerOutput::Text(result),
                ok: false,
            };
        };
        let invocation_context = ToolInvocationContext {
            agent_id: self.id.clone(),
            tool_call_id: tool_call.id.clone(),
            tool_name: tool_call.function.name.clone(),
            run_id: run_id.to_string(),
            workspace_root: self.workspace_root.clone(),
            private_dir: self.private_dir.clone(),
            tool_registry: Arc::clone(&self.tool_registry),
            stop_requested,
        };
        match tool
            .execute(tool_call.function.arguments.clone(), &invocation_context)
            .await
        {
            Ok(output) => ToolExecution {
                tool_call: tool_call.clone(),
                output,
                ok: true,
            },
            Err(exc) => {
                let result = exc.to_string();
                ToolExecution {
                    tool_call: tool_call.clone(),
                    ok: false,
                    output: ToolHandlerOutput::Text(result),
                }
            }
        }
    }

    /// 按模型返回的顺序执行一轮工具调用，并将 `Barrier` 工具作为前后调用之间的执行屏障。
    ///
    /// 调度流程：
    /// 1. 从左到右扫描 `tool_calls`，用 `concurrent_start` 记录当前并发区间的起点；
    /// 2. 普通 `Concurrent` 调用先留在当前区间中，不立即等待单个调用；
    /// 3. 遇到 `Barrier` 时，先并发执行并等待它前面的完整区间；
    /// 4. 前段完成后单独执行并等待该屏障工具，保证它不与前后工具重叠；
    /// 5. 从屏障后的下一个调用开始新并发区间，扫描完成后再执行尾部区间。
    ///
    /// 每个区间和屏障的结果都在完成后依次追加，因此返回顺序始终与模型生成的调用顺序一致。
    /// Registry 锁只用于读取执行模式，并在任何 `.await` 之前释放；不存在的工具按
    /// `Concurrent` 处理，随后由 `execute_tool_call` 返回统一的 unknown-tool 结果。
    async fn execute_tool_call_batches(
        &self,
        tool_calls: &[ToolCall],
        request_tool_names: &BTreeSet<String>,
        run_id: &str,
        stop_requested: Option<CancellationToken>,
    ) -> Vec<ToolExecution> {
        let mut results = Vec::with_capacity(tool_calls.len());
        let mut concurrent_start = 0;
        for (index, tool_call) in tool_calls.iter().enumerate() {
            // 这里只短暂读取调度元数据；真正执行时会重新从 Registry 获取 handler。
            let is_barrier = self
                .tool_registry
                .lock()
                .get(&tool_call.function.name)
                .is_some_and(|tool| tool.execution_mode() == ToolExecutionMode::Barrier);
            if !is_barrier {
                continue;
            }
            // 屏障开始前，必须先完成它左侧尚未提交的并发区间。
            if concurrent_start < index {
                results.extend(
                    self.execute_concurrent_tool_calls(
                        &tool_calls[concurrent_start..index],
                        request_tool_names,
                        run_id,
                        stop_requested.clone(),
                    )
                    .await,
                );
            }
            // 屏障调用单独执行；只有它完成后，右侧工具才有机会进入调度器。
            results.push(
                self.execute_tool_call(
                    tool_call,
                    request_tool_names,
                    run_id,
                    stop_requested.clone(),
                )
                .await,
            );
            concurrent_start = index + 1;
        }
        // 最后一个屏障之后（或整轮没有屏障时）的调用构成尾部并发区间。
        if concurrent_start < tool_calls.len() {
            results.extend(
                self.execute_concurrent_tool_calls(
                    &tool_calls[concurrent_start..],
                    request_tool_names,
                    run_id,
                    stop_requested,
                )
                .await,
            );
        }
        results
    }

    /// 在一个不包含 `Barrier` 的连续区间内执行工具调用。
    ///
    /// `run_batched_ordered` 按 `max_parallel_tool_calls` 将切片分成若干批次：同一批次的
    /// future 通过 `join_all` 同时推进，当前批次全部完成后才启动下一批。`join_all` 按输入
    /// 顺序收集结果，所以即使调用的实际完成顺序不同，返回的 `ToolExecution` 顺序也保持稳定。
    ///
    /// 每次调用获得独立克隆的取消令牌，但它们指向同一个取消状态；取消 run 后，后续调用会
    /// 收到已经取消的令牌，正在执行的 handler 也可通过该令牌响应取消。工具是否对外暴露、
    /// handler 是否仍存在以及错误转换，统一由 `execute_tool_call` 处理。
    async fn execute_concurrent_tool_calls(
        &self,
        tool_calls: &[ToolCall],
        request_tool_names: &BTreeSet<String>,
        run_id: &str,
        stop_requested: Option<CancellationToken>,
    ) -> Vec<ToolExecution> {
        run_batched_ordered(
            tool_calls,
            self.model_profile.max_parallel_tool_calls,
            |tool_call| {
                let stop_requested = stop_requested.clone();
                async move {
                    self.execute_tool_call(&tool_call, request_tool_names, run_id, stop_requested)
                        .await
                }
            },
        )
        .await
    }

    async fn add_synthetic_user_message(
        &mut self,
        message: Message,
        synthetic_by: &str,
    ) -> Result<()> {
        self.context.lock().add_user_message(message.clone())?;
        self.conversation_store
            .log_message(
                message,
                self.epoch,
                Some(synthetic_by.to_string()),
                false,
                None,
            )
            .await?;
        Ok(())
    }
}

fn is_stop_requested(stop_requested: &Option<CancellationToken>) -> bool {
    stop_requested
        .as_ref()
        .map(|flag| flag.is_cancelled())
        .unwrap_or(false)
}

async fn run_batched_ordered<T, R, F, Fut>(items: &[T], max_parallel: usize, run: F) -> Vec<R>
where
    T: Clone,
    F: Fn(T) -> Fut,
    Fut: Future<Output = R>,
{
    let max_parallel = max_parallel;
    let mut out = Vec::with_capacity(items.len());
    for chunk in items.chunks(max_parallel) {
        out.extend(join_all(chunk.iter().cloned().map(&run)).await);
    }
    out
}

fn reported_usage(usage: Usage) -> Option<Usage> {
    usage.has_values().then_some(usage)
}

fn soft_context_limit_error(usage: Usage, profile: &ModelProfile) -> Option<AgentRunError> {
    let usage = reported_usage(usage)?;
    soft_context_limit_error_from_total_tokens(usage.total_tokens as usize, profile)
}

fn soft_context_limit_error_from_total_tokens(
    total_tokens: usize,
    profile: &ModelProfile,
) -> Option<AgentRunError> {
    let max_context_tokens = profile.max_context_tokens?;
    if total_tokens <= max_context_tokens {
        return None;
    }
    Some(AgentRunError::context_limit(
        Some(total_tokens),
        Some(max_context_tokens),
        "model_profile",
        format!(
            "model_id={}, total_tokens={} exceeded configured max_context_tokens={}",
            profile.model_id, total_tokens, max_context_tokens
        ),
    ))
}

fn map_rig_stream_error(context: &str, err: &impl std::fmt::Display) -> Option<AgentRunError> {
    let message = format!("{context}: {err}");
    if looks_like_context_limit_error(&message) {
        Some(AgentRunError::context_limit(
            None, None, "provider", message,
        ))
    } else {
        None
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

fn assistant_message_ext_data(
    tool_calls: &[ToolCall],
    mut presentation_for_tool: impl FnMut(&str) -> Option<(&'static str, crate::tools::ToolOrigin)>,
) -> Value {
    let mut metadata = Map::new();
    for call in tool_calls {
        let presentation = presentation_for_tool(&call.function.name);
        let emoji = presentation
            .as_ref()
            .map(|(emoji, _)| *emoji)
            .filter(|emoji| !emoji.trim().is_empty())
            .unwrap_or("⚡");
        let mut call_metadata = Map::new();
        call_metadata.insert("emoji".to_string(), json!(emoji));
        if let Some((_, origin)) = presentation {
            call_metadata.insert("origin".to_string(), json!(origin));
        }
        metadata.insert(call.id.clone(), Value::Object(call_metadata));
    }
    json!({
        "is_end_assistant_message": true,
        "tool_calls": metadata,
    })
}

fn is_final_model_response(assistant_content: &str, tool_calls: &[ToolCall]) -> bool {
    tool_calls.is_empty() && has_visible_assistant_text(assistant_content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rig_core::message::ToolFunction;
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
    fn assistant_metadata_snapshots_each_tool_emoji_with_fallback() {
        let tool_calls = vec![
            ToolCall::new(
                "call_read".into(),
                ToolFunction::new("read_file".into(), json!({ "path": "README.md" })),
            ),
            ToolCall::new(
                "call_empty".into(),
                ToolFunction::new("empty_icon".into(), json!({})),
            ),
            ToolCall::new(
                "call_unknown".into(),
                ToolFunction::new("unknown".into(), json!({})),
            ),
        ];

        let metadata = assistant_message_ext_data(&tool_calls, |name| match name {
            "read_file" => Some((
                "📖",
                crate::tools::ToolOrigin::BuiltIn {
                    tool_name: "read_file".into(),
                },
            )),
            "empty_icon" => Some((
                "  ",
                crate::tools::ToolOrigin::BuiltIn {
                    tool_name: "empty_icon".into(),
                },
            )),
            _ => None,
        });

        assert_eq!(metadata["is_end_assistant_message"], json!(true));
        assert_eq!(metadata["tool_calls"]["call_read"]["emoji"], json!("📖"));
        assert_eq!(
            metadata["tool_calls"]["call_read"]["origin"],
            json!({ "kind": "built_in", "tool_name": "read_file" })
        );
        assert_eq!(metadata["tool_calls"]["call_empty"]["emoji"], json!("⚡"));
        assert_eq!(metadata["tool_calls"]["call_unknown"]["emoji"], json!("⚡"));
        assert!(metadata["tool_calls"]["call_unknown"]["origin"].is_null());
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

    #[test]
    fn soft_context_limit_uses_model_profile_max_context_tokens() {
        let profile = ModelProfile::new(
            "test-model".to_string(),
            Default::default(),
            Some(10_000),
            Some(1_000),
            1,
            0.7,
            10,
            json!({}),
        )
        .unwrap();

        assert!(soft_context_limit_error_from_total_tokens(10_000, &profile).is_none());
        let error = soft_context_limit_error_from_total_tokens(10_001, &profile).unwrap();
        assert!(error.is_context_limit());
        assert!(error.to_string().contains("test-model"));
    }
}
