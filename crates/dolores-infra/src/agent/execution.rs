use crate::Result;
use crate::agent::ConversationStore;
use crate::agent::cache::{StreamCache, StreamContent};
use crate::agent::error::AgentRunError;
use crate::agent::tool::ToolExecution;
use crate::agent::usage::UsageProfile;
use crate::context::{AgentContext, CompletionInput};
use crate::database::model::SessionData;
use crate::events::notify::ServiceNotification;
use crate::model::{ApiProtocol, ModelProfile, RigCompletionModel};
use crate::storage::PrivateDir;
use crate::tools::{Invocation, RequestPlan, Scope, ToolExecutionMode, ToolOutput, context_reset};
use futures_util::StreamExt;
use futures_util::future::join_all;
use rig_core::completion::{CompletionRequest, CompletionResponse};
use rig_core::message::{
    AssistantContent, Message, Text, ToolCall, ToolChoice, ToolResult, ToolResultContent,
    UserContent,
};
use rig_core::streaming::{Item, StreamEvent};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::SqlitePool;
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
    BudgetExhausted,
}

pub enum ExecutionRunOut {
    RunFinished(AgentRunResult),
    ContextResetRequested { summary: String },
}

struct CollectedResponse {
    response: CompletionResponse,
    unknown: Vec<rig_core::streaming::UnknownPayload>,
    invocation_id: String,
}

pub struct ExecutionAgentServices {
    pub scope: Arc<Scope>,
    pub private_dir: PrivateDir,
    pub conversation_store: ConversationStore,
    pub workspace_root: PathBuf,
    pub model_profile: ModelProfile,
    pub epoch: i64,
    pub data_home_pool: SqlitePool,
}

pub struct ExecutionAgent {
    id: String,
    epoch: i64,
    cache: Arc<StreamCache>,
    context: Arc<parking_lot::Mutex<AgentContext>>,
    model: RigCompletionModel,
    scope: Arc<Scope>,
    private_dir: PrivateDir,
    conversation_store: ConversationStore,
    workspace_root: PathBuf,
    model_profile: ModelProfile,
    data_home_pool: SqlitePool,
}

impl ExecutionAgent {
    pub fn new(
        id: String,
        context: Arc<parking_lot::Mutex<AgentContext>>,
        model: RigCompletionModel,
        services: ExecutionAgentServices,
    ) -> Self {
        Self {
            id,
            epoch: services.epoch,
            cache: Arc::new(StreamCache::new(128)),
            context,
            model,
            scope: services.scope,
            private_dir: services.private_dir,
            conversation_store: services.conversation_store,
            workspace_root: services.workspace_root,
            model_profile: services.model_profile,
            data_home_pool: services.data_home_pool,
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
        let result = self
            .run_turns(user_input, max_turns, stop_requested, run_id)
            .await;
        self.conversation_store
            .flush()
            .await
            .map_err(|error| AgentRunError::LogMessageError(error.to_string()))?;
        result
    }

    async fn run_turns(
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
                content: user_input,
            };
            self.context
                .lock()
                .add_user_message(user_message.clone())
                .map_err(|e| AgentRunError::AddUserMessageError(e.to_string()))?;
            self.conversation_store
                .log_message(user_message, self.epoch, run_id, None, false, None)
                .await
                .map_err(|e| AgentRunError::LogMessageError(e.to_string()))?;
        }

        let mut final_answer = String::new();
        let mut status = AgentRunStatus::MaxTurns;
        let mut provider_continuation = false;

        for _ in 0..max_turns {
            if is_stop_requested(&stop_requested) || self.scope.is_cancelled() {
                status = AgentRunStatus::StopRequested;
                break;
            }

            let completion_input = self.context.lock().build_completion_input();
            let request_plan = self
                .scope
                .prepare(&self.model_profile, &self.model)
                .map_err(|error| AgentRunError::CompletionError(error.to_string()))?;
            let mut retry_count = 0;
            let response = 'outer: loop {
                match self
                    .collect_rig_stream(
                        completion_input.clone(),
                        &request_plan,
                        &stop_requested,
                        run_id,
                        provider_continuation,
                    )
                    .await
                {
                    Ok(a) => {
                        self.cache.clear().await;
                        break 'outer a;
                    }
                    Err(AgentRunError::CompletionError(error))
                        if !request_plan.has_provider_execution()
                            && retry_count < self.model_profile.max_retries
                            && !is_stop_requested(&stop_requested) =>
                    {
                        retry_count += 1;
                        crate::warn!(
                            "model request failed; retrying {retry_count}/{}: {error}",
                            self.model_profile.max_retries
                        );
                        self.cache.clear().await;
                        crate::events::notify::service_notify(
                            ServiceNotification::stream_cache_cleaned(self.id.as_str()),
                        );
                        crate::events::notify::service_notify(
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
            crate::events::notify::service_notify(ServiceNotification::stream_cache_cleaned(
                self.id.as_str(),
            ));

            let CollectedResponse {
                mut response,
                unknown,
                invocation_id,
            } = response;
            let outcome = crate::model::tools::turn_outcome(&response);
            if outcome == crate::model::tools::TurnOutcome::Continue {
                response = response.accept_unknown_finish_reasons(true);
            }
            provider_continuation = outcome == crate::model::tools::TurnOutcome::Continue;
            let usage = response.usage;
            let total_tokens = usage.context_tokens().unwrap_or(0);
            let choice = response.choice.clone();
            let assistant_content = assistant_text_from_choice(&choice);
            let tool_calls = tool_calls_from_choice(&choice);
            let assistant_message = response.message().unwrap_or_else(|| {
                Message::Assistant(rig_core::message::AssistantMessage::new(choice))
            });
            let is_final = outcome == crate::model::tools::TurnOutcome::Completed;
            let mut assistant_ext_data = {
                assistant_message_ext_data(&tool_calls, |name| {
                    request_plan
                        .get(name)
                        .map(|tool| (tool.emoji(), tool.origin()))
                })
            };
            assistant_ext_data["protocol"] = json!({"version": 1, "endpoint": self.model.base_url,
                "model": self.model.api_model, "api": self.model.api_protocol(), "request_revision": request_plan.revision(),
                "request_id":request_plan.id(),"invocation_id":invocation_id,
                "work":self.scope.domain.work(&invocation_id),
                "response": response, "unknown_events": unknown});
            self.context.lock().push_message(assistant_message.clone());
            self.conversation_store
                .log_message(
                    assistant_message,
                    self.epoch,
                    run_id,
                    None,
                    is_final,
                    Some(assistant_ext_data),
                )
                .await
                .map_err(|e| AgentRunError::LogMessageError(e.to_string()))?;
            if usage.is_reported() {
                let usage_snapshot = super::usage::Usage {
                    usage,
                    profile: UsageProfile {
                        max_context_tokens: self.model_profile.max_context_tokens,
                        max_completion_tokens: self.model_profile.max_completion_tokens,
                    },
                };
                SessionData::update_latest_usage_json(
                    &self.data_home_pool,
                    self.id.as_str(),
                    &usage_snapshot,
                )
                .await
                .map_err(|e| AgentRunError::UpdateSessionUsageError(e.to_string()))?;
                crate::events::notify::service_notify(ServiceNotification::session_changed(
                    self.id.as_str(),
                ));
            }

            match outcome {
                crate::model::tools::TurnOutcome::Failed(error) => {
                    return Err(AgentRunError::ProtocolError(error));
                }
                crate::model::tools::TurnOutcome::Cancelled => {
                    return Err(AgentRunError::StreamCancel);
                }
                crate::model::tools::TurnOutcome::Budget => {
                    final_answer = assistant_content;
                    status = AgentRunStatus::BudgetExhausted;
                    break;
                }
                _ => {}
            }
            let tool_executions = self
                .execute_tool_call_batches(
                    &tool_calls,
                    &request_plan,
                    run_id,
                    stop_requested.clone(),
                )
                .await;
            let mut pending_synthetic_messages = Vec::new();
            let mut context_resets = None;
            for (tc, execution) in tool_calls.iter().zip(tool_executions.iter()) {
                let result = execution.output.result();
                let tool_res_msg = tool_result_message(tc, result, execution.ok);
                self.context.lock().add_tool_message(tool_res_msg.clone());
                self.conversation_store
                    .log_message(
                        tool_res_msg,
                        self.epoch,
                        run_id,
                        None,
                        false,
                        Some({
                            let mut data = tool_execution_ext_data(execution.ok);
                            data["invocation_id"] = json!(execution.invocation_id);
                            data["request_id"] = json!(execution.request_id);
                            data["runtime"] = json!(execution.runtime);
                            data
                        }),
                    )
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
                self.add_synthetic_user_message(synthetic_message, func_name, run_id)
                    .await
                    .map_err(|e| AgentRunError::AddSyntheticUserMessageError(e.to_string()))?;
            }
            self.conversation_store
                .update_last_ext_data(json!({
                    "is_end": true,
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
            if total_tokens > max_context_tokens as u64 {
                self.scope.view.lock().enable(context_reset::NAME);
            }

            if is_stop_requested(&stop_requested) || self.scope.is_cancelled() {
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

    pub(super) fn reload_context_history(
        &mut self,
        mut rows: Vec<crate::database::model::ConversationData>,
    ) {
        crate::model::tools::replay::for_endpoint(&mut rows, &self.model);
        self.epoch = rows.first().map_or(0, |row| row.epoch);
        self.context
            .lock()
            .reset_history(Some(rows.into_iter().map(|row| row.message).collect()));
    }

    pub fn set_model(&mut self, model: RigCompletionModel, model_profile: ModelProfile) {
        if self.model.base_url.trim_end_matches('/') != model.base_url.trim_end_matches('/') {
            self.context.lock().project_protocol_history();
        }
        self.model = model;
        self.model_profile = model_profile;
    }

    async fn collect_rig_stream(
        &self,
        input: CompletionInput,
        plan: &RequestPlan,
        stop_requested: &Option<CancellationToken>,
        run_id: &str,
        provider_continuation: bool,
    ) -> Result<CollectedResponse, AgentRunError> {
        let mut history = input.history;
        let prompt = if provider_continuation {
            history.pop().ok_or_else(|| {
                AgentRunError::ProtocolError("provider continuation has no assistant turn".into())
            })?
        } else {
            input.prompt
        };
        let mut request = CompletionRequest::new(prompt)
            .messages(history)
            .temperature(self.model_profile.temperature);
        if let Some(max_tokens) = self
            .model_profile
            .max_completion_tokens
            .and_then(|value| u64::try_from(value).ok())
        {
            request = request.max_tokens(max_tokens);
        }
        let mut params = self.model_profile.additional_params.clone();
        crate::model::tools::validate_additional_params(&params)
            .map_err(|error| AgentRunError::ProtocolError(error.to_string()))?;
        if !plan.declarations().is_empty() {
            request = request
                .tools(plan.declarations().to_vec())
                .tool_choice(ToolChoice::Auto);
            apply_parallel_tool_call_hint(
                &mut params,
                self.model.api_protocol(),
                self.model_profile.max_parallel_tool_calls,
            );
        }
        if params.as_object().is_some_and(|params| !params.is_empty()) {
            request = request.additional_params(params);
        }
        request = request.provider_tools(plan.provider_declarations().to_vec());
        let cancel = stop_requested.clone().unwrap_or_default();
        let mut invocation = Invocation {
            invocation_id: uuid::Uuid::now_v7().to_string(),
            request_id: String::new(),
            agent_id: self.id.clone(),
            run_id: run_id.into(),
            tool_call_id: String::new(),
            tool_name: "model_request".into(),
            workspace_root: self.workspace_root.clone(),
            private_dir: self.private_dir.clone(),
            scope: self.scope.clone(),
            binding: None,
            leases: Arc::new(vec![]),
            stop_requested: Some(cancel.clone()),
        };
        invocation.request_id = plan.id().to_string();
        let work = self
            .scope
            .domain
            .admit(&invocation)
            .map_err(|error| AgentRunError::CompletionError(error.to_string()))?;
        let mut received = false;
        let mut observed = vec![];
        let mut partial_text = String::new();
        let reading = async {
            invocation.leases = Arc::new(
                plan.leases()
                    .await
                    .map_err(|error| AgentRunError::ProtocolError(error.to_string()))?,
            );
            let _io = self
                .scope
                .domain
                .io
                .clone()
                .acquire_owned()
                .await
                .map_err(|error| AgentRunError::ProtocolError(error.to_string()))?;
            self.scope
                .domain
                .begin_authorized(
                    &work,
                    &invocation,
                    plan.provider_bindings().map(|tool| tool.name()),
                )
                .map_err(|error| AgentRunError::ProtocolError(error.to_string()))?;
            let mut unknown = vec![];
            let mut stream = self
                .model
                .inner
                .stream(request)
                .map_err(|error| AgentRunError::CompletionError(error.to_string()))?;
            while let Some(item) = stream.next().await {
                let item = item.map_err(|error| {
                    map_rig_stream_error("model stream failed", &error)
                        .unwrap_or_else(|| AgentRunError::CompletionError(error.to_string()))
                })?;
                received = true;
                observed.push(serde_json::to_value(&item).unwrap_or(Value::Null));
                match item {
                    Item::Event(StreamEvent::Text { text, .. }) => {
                        partial_text.push_str(&text);
                        self.cache.push(StreamContent::Text(Text::from(text))).await;
                    }
                    Item::Event(StreamEvent::Reasoning { part, text }) => {
                        self.cache
                            .push(StreamContent::ReasoningDelta {
                                id: Some(part.index().to_string()),
                                reasoning: text,
                            })
                            .await;
                    }
                    Item::Unknown(value) => unknown.push(value),
                    Item::Event(_) => {}
                }
                crate::events::notify::service_notify(
                    ServiceNotification::conversation_delta_changed(&self.id),
                );
            }
            let response = stream
                .finish()
                .await
                .map_err(|error| AgentRunError::CompletionError(error.to_string()))?;
            Ok(CollectedResponse {
                response,
                unknown,
                invocation_id: invocation.invocation_id.clone(),
            })
        };
        let result = tokio::select! {
            _ = self.scope.cancelled() => Err(AgentRunError::StreamCancel),
            _ = cancel.cancelled() => Err(AgentRunError::StreamCancel),
            result = reading => result,
        };
        if let Err(error) = &result
            && received
        {
            let mut assistant =
                rig_core::message::AssistantMessage::new(vec![AssistantContent::Text(Text::new(
                    partial_text,
                ))]);
            assistant.stop = Some(if matches!(error, AgentRunError::StreamCancel) {
                rig_core::message::StopReason::Aborted("cancelled; external result unknown".into())
            } else {
                rig_core::message::StopReason::Error("stream failed after partial output".into())
            });
            let message = Message::Assistant(assistant);
            self.context.lock().push_message(message.clone());
            self.conversation_store.log_message(message,self.epoch,run_id,None,false,Some(json!({"protocol":{"version":1,"endpoint":self.model.base_url,"model":self.model.api_model,"api":self.model.api_protocol(),"request_id":plan.id(),"partial":true,"events":observed}}))).await.map_err(|error|AgentRunError::LogMessageError(error.to_string()))?;
        }
        drop(invocation);
        drop(work);
        match result {
            Err(AgentRunError::CompletionError(error)) if received => {
                Err(AgentRunError::PartialCompletionError(error))
            }
            other => other,
        }
    }

    async fn execute_tool_call(
        &self,
        tool_call: &ToolCall,
        request_plan: &RequestPlan,
        run_id: &str,
        stop_requested: Option<CancellationToken>,
    ) -> ToolExecution {
        let invocation_context = Invocation {
            invocation_id: uuid::Uuid::now_v7().to_string(),
            request_id: String::new(),
            agent_id: self.id.clone(),
            tool_call_id: tool_call.id.to_string(),
            tool_name: tool_call.function.name.to_string(),
            run_id: run_id.to_string(),
            workspace_root: self.workspace_root.clone(),
            private_dir: self.private_dir.clone(),
            scope: self.scope.clone(),
            binding: None,
            leases: Arc::new(vec![]),
            stop_requested,
        };
        let invocation_id = invocation_context.invocation_id.clone();
        let request_id = request_plan.id().to_string();
        match request_plan
            .dispatch(
                tool_call.function.name.as_str(),
                invocation_context,
                Value::Object(tool_call.function.arguments.clone()),
            )
            .await
        {
            Ok(output) => ToolExecution {
                tool_call: tool_call.clone(),
                runtime: self.scope.domain.work(&invocation_id),
                invocation_id,
                request_id,
                output,
                ok: true,
            },
            Err(exc) => {
                let result = exc.to_string();
                ToolExecution {
                    tool_call: tool_call.clone(),
                    runtime: self.scope.domain.work(&invocation_id),
                    invocation_id,
                    request_id,
                    ok: false,
                    output: ToolOutput::Text(result),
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
        request_plan: &RequestPlan,
        run_id: &str,
        stop_requested: Option<CancellationToken>,
    ) -> Vec<ToolExecution> {
        let mut results = Vec::with_capacity(tool_calls.len());
        let mut concurrent_start = 0;
        for (index, tool_call) in tool_calls.iter().enumerate() {
            // 这里只短暂读取调度元数据；真正执行时会重新从 Registry 获取 handler。
            let is_barrier = request_plan
                .get(tool_call.function.name.as_str())
                .is_some_and(|tool| tool.execution_mode() == ToolExecutionMode::Barrier);
            if !is_barrier {
                continue;
            }
            // 屏障开始前，必须先完成它左侧尚未提交的并发区间。
            if concurrent_start < index {
                results.extend(
                    self.execute_concurrent_tool_calls(
                        &tool_calls[concurrent_start..index],
                        request_plan,
                        run_id,
                        stop_requested.clone(),
                    )
                    .await,
                );
            }
            // 屏障调用单独执行；只有它完成后，右侧工具才有机会进入调度器。
            results.push(
                self.execute_tool_call(tool_call, request_plan, run_id, stop_requested.clone())
                    .await,
            );
            concurrent_start = index + 1;
        }
        // 最后一个屏障之后（或整轮没有屏障时）的调用构成尾部并发区间。
        if concurrent_start < tool_calls.len() {
            results.extend(
                self.execute_concurrent_tool_calls(
                    &tool_calls[concurrent_start..],
                    request_plan,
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
        request_plan: &RequestPlan,
        run_id: &str,
        stop_requested: Option<CancellationToken>,
    ) -> Vec<ToolExecution> {
        run_batched_ordered(
            tool_calls,
            self.model_profile.max_parallel_tool_calls,
            |tool_call| {
                let stop_requested = stop_requested.clone();
                async move {
                    self.execute_tool_call(&tool_call, request_plan, run_id, stop_requested)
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
        run_id: &str,
    ) -> Result<()> {
        self.context.lock().add_user_message(message.clone())?;
        self.conversation_store
            .log_message(
                message,
                self.epoch,
                run_id,
                Some(synthetic_by.to_string()),
                false,
                None,
            )
            .await?;
        Ok(())
    }
}

fn apply_parallel_tool_call_hint(
    params: &mut Value,
    api_protocol: ApiProtocol,
    max_parallel_tool_calls: usize,
) {
    if api_protocol != ApiProtocol::AnthropicMessages
        && max_parallel_tool_calls > 1
        && params.get("parallel_tool_calls").is_none()
    {
        params["parallel_tool_calls"] = json!(true);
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

fn assistant_text_from_choice(choice: &[AssistantContent]) -> String {
    let mut assistant = String::new();
    for item in choice.iter() {
        if let AssistantContent::Text(Text { text, .. }) = item {
            assistant.push_str(text.as_str());
        }
    }
    assistant
}

fn tool_calls_from_choice(choice: &[AssistantContent]) -> Vec<ToolCall> {
    let mut tool_calls = Vec::new();
    for item in choice.iter() {
        if let AssistantContent::ToolCall(tool_call) = item {
            tool_calls.push(tool_call.clone());
        }
    }
    tool_calls
}

fn tool_result_message(tool_call: &ToolCall, content: Vec<ToolResultContent>, ok: bool) -> Message {
    Message::User {
        content: vec![UserContent::ToolResult(ToolResult {
            call: tool_call.id.clone(),
            name: tool_call.function.name.clone(),
            content,
            is_error: !ok,
        })],
    }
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
        metadata.insert(call.id.to_string(), Value::Object(call_metadata));
    }
    json!({
        "is_end_assistant_message": true,
        "tool_calls": metadata,
    })
}

fn tool_execution_ext_data(ok: bool) -> Value {
    json!({
        "tool_execution": {
            "ok": ok,
        },
    })
}

#[cfg(test)]
mod protocol_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use rig_core::message::{ToolFunction, ToolName};
    use tokio::time::{Duration, Instant, sleep};

    #[test]
    fn parallel_tool_hint_requires_a_parallel_limit_and_compatible_protocol() {
        for limit in [0, 1] {
            let mut params = json!({});
            apply_parallel_tool_call_hint(&mut params, ApiProtocol::OpenAiChatCompletions, limit);
            assert!(params.get("parallel_tool_calls").is_none());
        }

        for protocol in [
            ApiProtocol::OpenAiChatCompletions,
            ApiProtocol::OpenAiResponses,
        ] {
            let mut params = json!({});
            apply_parallel_tool_call_hint(&mut params, protocol, 4);
            assert_eq!(params["parallel_tool_calls"], true);
        }

        let mut anthropic_params = json!({});
        apply_parallel_tool_call_hint(&mut anthropic_params, ApiProtocol::AnthropicMessages, 4);
        assert!(anthropic_params.get("parallel_tool_calls").is_none());

        let mut explicit = json!({ "parallel_tool_calls": false });
        apply_parallel_tool_call_hint(&mut explicit, ApiProtocol::OpenAiResponses, 4);
        assert_eq!(explicit["parallel_tool_calls"], false);
    }

    #[test]
    fn tool_result_preserves_responses_call_id() {
        let tool_call = ToolCall::from_wire(
            "call_123",
            ToolFunction::new(
                ToolName::new("read_file").unwrap(),
                json!({"path": "README.md"}),
            ),
        );

        let message = tool_result_message(
            &tool_call,
            vec![ToolResultContent::Text(Text::new("contents"))],
            true,
        );
        let Message::User { content } = message else {
            panic!("expected a user tool-result message")
        };
        let Some(UserContent::ToolResult(result)) = content.first() else {
            panic!("expected a tool result")
        };
        assert_eq!(result.call.wire().as_ref(), "call_123");
        assert_eq!(result.call.wire().as_ref(), "call_123");
        assert!(!result.is_error);
    }

    #[test]
    fn assistant_metadata_snapshots_each_tool_emoji_with_fallback() {
        let tool_calls = vec![
            ToolCall::from_wire(
                "call_read",
                ToolFunction::new(
                    ToolName::new("read_file").unwrap(),
                    json!({ "path": "README.md" }),
                ),
            ),
            ToolCall::from_wire(
                "call_empty",
                ToolFunction::new(
                    rig_core::message::ToolName::new("empty_icon").unwrap(),
                    json!({}),
                ),
            ),
            ToolCall::from_wire(
                "call_unknown",
                ToolFunction::new(
                    rig_core::message::ToolName::new("unknown").unwrap(),
                    json!({}),
                ),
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

    #[test]
    fn tool_execution_metadata_records_the_outcome() {
        assert_eq!(tool_execution_ext_data(true)["tool_execution"]["ok"], true);
        assert_eq!(
            tool_execution_ext_data(false)["tool_execution"]["ok"],
            false
        );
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
}
