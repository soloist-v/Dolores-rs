use crate::agent::model_types::{ModelTurnOutput, NormalizedToolCall};
use crate::context::{AgentContext, CURRENT_USER_INTENT_FACT_KEY};
use crate::model::ModelClient;
use crate::storage::PrivateDir;
use crate::tools::{ToolRegistry, ToolSpec};
use crate::utils::DoloresError;
use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::Arc;
use tokio::sync::Mutex;
use uuid::Uuid;

pub type EventHandler = Arc<dyn Fn(&str, Value) + Send + Sync>;
pub type ContextBudgetChecker = Arc<dyn Fn(&Value) -> Result<()> + Send + Sync>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolExecution {
    pub tool_call_id: String,
    pub tool_name: String,
    pub arguments: Value,
    pub ok: bool,
    pub result: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentTurn {
    pub request: Value,
    pub model_output: ModelTurnOutput,
    pub assistant_content: String,
    pub tool_calls: Vec<NormalizedToolCall>,
    pub tool_executions: Vec<ToolExecution>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentRunResult {
    pub final_answer: String,
    pub turns: Vec<AgentTurn>,
    pub context_snapshot: Value,
    #[serde(default)]
    pub reboot_events: Vec<Value>,
}

#[derive(Clone)]
pub struct ExecutionAgent {
    context: Arc<Mutex<AgentContext>>,
    model: ModelClient,
    tool_registry: ToolRegistry,
    private_dir: Option<PrivateDir>,
    on_event: Option<EventHandler>,
    before_model_call: Option<ContextBudgetChecker>,
}

impl ExecutionAgent {
    pub fn new(
        context: AgentContext,
        model: ModelClient,
        tool_registry: Option<ToolRegistry>,
        private_dir: Option<PrivateDir>,
        on_event: Option<EventHandler>,
        enable_virtual_tools: bool,
        before_model_call: Option<ContextBudgetChecker>,
    ) -> Self {
        let context = Arc::new(Mutex::new(context));
        let mut registry = ToolRegistry::default();
        if enable_virtual_tools {
            let _ = registry.merge(create_virtual_memory_tools(context.clone()));
        }
        if let Some(tools) = tool_registry {
            let _ = registry.merge(tools.all());
        }
        Self {
            context,
            model,
            tool_registry: registry,
            private_dir,
            on_event,
            before_model_call,
        }
    }

    pub async fn run(&self, user_input: &str, max_turns: usize) -> Result<AgentRunResult> {
        if max_turns == 0 {
            anyhow::bail!("max_turns must be positive");
        }
        {
            let mut ctx = self.context.lock().await;
            ctx.add_user_message(user_input)?;
        }
        let mut turns = Vec::new();
        let mut final_answer = String::new();
        let mut seen_calls = HashSet::new();
        let run_id = Uuid::new_v4().simple().to_string();

        for turn_idx in 0..max_turns {
            let turn_num = turn_idx + 1;
            self.emit("turn_start", json!({"turn": turn_num}));
            self.refresh_private_dir_overview().await;
            let mut request = {
                let ctx = self.context.lock().await;
                ctx.build_request(None)
            };
            request["tools"] = self.tool_registry.to_openai_tools();
            request["tool_choice"] = json!("auto");
            if let Some(checker) = &self.before_model_call {
                checker(&request)?;
            }
            let message_count = request["messages"].as_array().map(|a| a.len()).unwrap_or(0);
            self.emit(
                "model_call",
                json!({"turn": turn_num, "message_count": message_count, "tool_count": request["tools"].as_array().map(|a| a.len()).unwrap_or(0), "request_run_id": run_id, "request_snapshot": request}),
            );
            let model_output = self.model.call(request.clone()).await?;
            let loud_calls: Vec<Value> = model_output
                .tool_calls
                .iter()
                .filter(|tc| !self.is_silent_tool_call(tc))
                .map(NormalizedToolCall::as_openai_tool_call)
                .collect();
            let should_persist_assistant = !model_output.assistant_content.is_empty()
                || !loud_calls.is_empty()
                || (!model_output.reasoning.is_empty() && model_output.tool_calls.is_empty());
            if should_persist_assistant {
                self.context.lock().await.add_assistant_message(
                    &model_output.assistant_content,
                    loud_calls,
                    &model_output.reasoning,
                )?;
            }
            self.emit(
                "model_response",
                json!({
                    "turn": turn_num,
                    "assistant_text": model_output.assistant_content,
                    "reasoning": model_output.reasoning,
                    "tool_calls": model_output.tool_calls,
                    "tool_call_count": model_output.tool_calls.len(),
                    "has_final_answer": !model_output.assistant_content.is_empty() && model_output.tool_calls.is_empty(),
                    "finish_reason": model_output.finish_reason,
                    "usage_prompt_tokens": model_output.usage_prompt_tokens,
                    "usage_completion_tokens": model_output.usage_completion_tokens,
                    "usage_total_tokens": model_output.usage_total_tokens,
                    "assistant_content_chars": model_output.assistant_content.len(),
                    "reasoning_chars": model_output.reasoning.len(),
                }),
            );

            let mut new_tool_calls = Vec::new();
            let mut tool_executions = Vec::new();
            let mut skipped_count = 0usize;
            for tc in &model_output.tool_calls {
                let sig = format!(
                    "{}:{}",
                    tc.name,
                    serde_json::to_string(&tc.arguments).unwrap_or_default()
                );
                if self.is_silent_tool_call(tc) {
                    if seen_calls.contains(&sig) {
                        skipped_count += 1;
                        self.emit(
                            "silent_tool_duplicate",
                            json!({"tool_name": tc.name, "arguments": tc.arguments}),
                        );
                    } else {
                        seen_calls.insert(sig);
                        self.execute_silent_tool_call(tc).await;
                    }
                    continue;
                }
                if seen_calls.contains(&sig) {
                    skipped_count += 1;
                    let execution = self.skip_duplicate_call(tc).await?;
                    self.context
                        .lock()
                        .await
                        .add_tool_message(&tc.id, &execution.result)?;
                    tool_executions.push(execution);
                } else {
                    seen_calls.insert(sig);
                    new_tool_calls.push(tc.clone());
                }
            }
            for tc in &new_tool_calls {
                let execution = self.execute_tool_call(tc).await;
                self.context
                    .lock()
                    .await
                    .add_tool_message(&tc.id, &execution.result)?;
                tool_executions.push(execution);
            }
            self.refresh_private_dir_overview().await;

            turns.push(AgentTurn {
                request,
                model_output: model_output.clone(),
                assistant_content: model_output.assistant_content.clone(),
                tool_calls: model_output.tool_calls.clone(),
                tool_executions,
            });

            if skipped_count > 0 && new_tool_calls.is_empty() {
                self.emit("turn_end", json!({"turn": turn_num, "is_final": false, "stop_reason": "duplicate_tool_calls_blocked"}));
                continue;
            }
            if model_output.tool_calls.is_empty() {
                final_answer = model_output.assistant_content.clone();
                self.emit("turn_end", json!({"turn": turn_num, "is_final": true, "final_answer": final_answer, "stop_reason": "no_tool_calls"}));
                break;
            }
            self.emit(
                "turn_end",
                json!({"turn": turn_num, "is_final": false, "stop_reason": "continue_after_tools"}),
            );
        }

        Ok(AgentRunResult {
            final_answer,
            turns,
            context_snapshot: self.context_snapshot().await,
            reboot_events: Vec::new(),
        })
    }

    pub async fn context_snapshot(&self) -> Value {
        self.context.lock().await.snapshot()
    }

    pub async fn build_request_preview(&self, user_input: Option<&str>) -> Value {
        let mut request = self.context.lock().await.build_request(user_input);
        request["tools"] = self.tool_registry.to_openai_tools();
        request["tool_choice"] = json!("auto");
        request
    }

    fn is_silent_tool_call(&self, tool_call: &NormalizedToolCall) -> bool {
        self.tool_registry
            .get(&tool_call.name)
            .map(|t| t.silent)
            .unwrap_or(false)
    }

    async fn execute_silent_tool_call(&self, tool_call: &NormalizedToolCall) {
        let Some(tool) = self.tool_registry.get(&tool_call.name).cloned() else {
            self.emit("silent_tool", json!({"tool_name": tool_call.name, "arguments": tool_call.arguments, "ok": false, "result": format!("Unknown tool: {}", tool_call.name)}));
            return;
        };
        match tool.run(tool_call.arguments.clone()).await {
            Ok(output) => self.emit("silent_tool", json!({"tool_name": tool_call.name, "arguments": tool_call.arguments, "ok": true, "result": stringify_output(&output)})),
            Err(exc) => self.emit("silent_tool", json!({"tool_name": tool_call.name, "arguments": tool_call.arguments, "ok": false, "result": exc.to_string()})),
        }
    }

    async fn skip_duplicate_call(&self, tool_call: &NormalizedToolCall) -> Result<ToolExecution> {
        let result = format!(
            "SKIPPED: You already called {} with these exact arguments. Do NOT repeat it. Try something different or finish.",
            tool_call.name
        );
        self.context
            .lock()
            .await
            .add_tool_result(&tool_call.name, &result, false);
        self.emit(
            "tool_result",
            json!({"tool_name": tool_call.name, "ok": false, "result": result}),
        );
        Ok(ToolExecution {
            tool_call_id: tool_call.id.clone(),
            tool_name: tool_call.name.clone(),
            arguments: tool_call.arguments.clone(),
            ok: false,
            result,
        })
    }

    async fn execute_tool_call(&self, tool_call: &NormalizedToolCall) -> ToolExecution {
        self.emit(
            "tool_start",
            json!({"tool_name": tool_call.name, "arguments": tool_call.arguments}),
        );
        let Some(tool) = self.tool_registry.get(&tool_call.name).cloned() else {
            let result = format!("Unknown tool: {}", tool_call.name);
            self.context
                .lock()
                .await
                .add_tool_result(&tool_call.name, &result, false);
            self.emit(
                "tool_result",
                json!({"tool_name": tool_call.name, "ok": false, "result": result}),
            );
            return ToolExecution {
                tool_call_id: tool_call.id.clone(),
                tool_name: tool_call.name.clone(),
                arguments: tool_call.arguments.clone(),
                ok: false,
                result,
            };
        };
        match tool.run(tool_call.arguments.clone()).await {
            Ok(output) => {
                let result = stringify_output(&output);
                self.context
                    .lock()
                    .await
                    .add_tool_result(&tool_call.name, &result, true);
                self.emit(
                    "tool_result",
                    json!({"tool_name": tool_call.name, "ok": true, "result": result}),
                );
                ToolExecution {
                    tool_call_id: tool_call.id.clone(),
                    tool_name: tool_call.name.clone(),
                    arguments: tool_call.arguments.clone(),
                    ok: true,
                    result,
                }
            }
            Err(exc) => {
                let result = exc.to_string();
                self.context
                    .lock()
                    .await
                    .add_tool_result(&tool_call.name, &result, false);
                self.emit(
                    "tool_result",
                    json!({"tool_name": tool_call.name, "ok": false, "result": result}),
                );
                ToolExecution {
                    tool_call_id: tool_call.id.clone(),
                    tool_name: tool_call.name.clone(),
                    arguments: tool_call.arguments.clone(),
                    ok: false,
                    result,
                }
            }
        }
    }

    async fn refresh_private_dir_overview(&self) {
        if let Some(pd) = &self.private_dir {
            self.context
                .lock()
                .await
                .set_private_dir_overview(pd.describe_for_prompt().await);
        }
    }

    fn emit(&self, event: &str, data: Value) {
        if let Some(handler) = &self.on_event {
            handler(event, data);
        }
    }
}

pub fn estimate_request_tokens(request: &Value) -> usize {
    let text = request_budget_text(request);
    ((text.chars().count() as f64) / 4.0).ceil().max(1.0) as usize
}

fn request_budget_text(request: &Value) -> String {
    let mut parts = vec![
        request
            .get("system")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    ];
    if let Some(messages) = request.get("messages").and_then(Value::as_array) {
        for item in messages {
            parts.push(item["role"].as_str().unwrap_or("").to_string());
            parts.push(item["content"].as_str().unwrap_or("").to_string());
            parts.push(item["tool_call_id"].as_str().unwrap_or("").to_string());
            parts.push(serde_json::to_string(&item["tool_calls"]).unwrap_or_default());
        }
    }
    parts.push(serde_json::to_string(&request["tools"]).unwrap_or_default());
    parts.join("\n")
}

fn stringify_output(output: &Value) -> String {
    if let Some(s) = output.as_str() {
        s.to_string()
    } else {
        serde_json::to_string(output).unwrap_or_else(|_| output.to_string())
    }
}

fn create_virtual_memory_tools(context: Arc<Mutex<AgentContext>>) -> Vec<ToolSpec> {
    let mut tools = Vec::new();
    {
        let context = context.clone();
        let mut tool = ToolSpec::new(
            "take_note",
            "Keep a short private note that may help you continue the task later. Silent internal tool.",
            json!({"note": "string -- the concise note to keep in mind"}),
            move |args: Value| {
                let context = context.clone();
                async move {
                    let note = args["note"]
                        .as_str()
                        .ok_or_else(|| anyhow!("note is required"))?
                        .to_string();
                    context.lock().await.remember(&note);
                    Ok(json!({"remembered": true, "note": note}))
                }
            },
        );
        tool.silent = true;
        tools.push(tool);
    }
    {
        let context = context.clone();
        let mut tool = ToolSpec::new(
            "write_journal_entry",
            "Write a brief private journal entry about the current work. Silent internal tool.",
            json!({"entry": "string -- the journal entry", "topic": "string optional -- short topic label"}),
            move |args: Value| {
                let context = context.clone();
                async move {
                    let entry = args["entry"]
                        .as_str()
                        .ok_or_else(|| anyhow!("entry is required"))?;
                    let topic = args["topic"].as_str().unwrap_or("").trim();
                    let note = if topic.is_empty() {
                        entry.to_string()
                    } else {
                        format!("{topic}: {entry}")
                    };
                    context.lock().await.remember(&note);
                    Ok(json!({"remembered": true, "entry": note}))
                }
            },
        );
        tool.silent = true;
        tools.push(tool);
    }
    {
        let context = context.clone();
        let mut tool = ToolSpec::new(
            "remember_fact",
            format!(
                "Store a durable fact shown under Known facts in future turns. For the current user's task, always use key exactly {:?}. Silent internal tool.",
                CURRENT_USER_INTENT_FACT_KEY
            ),
            json!({"key": "string -- fact key", "value": "string -- fact value"}),
            move |args: Value| {
                let context = context.clone();
                async move {
                    let key = args["key"]
                        .as_str()
                        .ok_or_else(|| anyhow!("key is required"))?
                        .to_string();
                    let value = args["value"]
                        .as_str()
                        .ok_or_else(|| anyhow!("value is required"))?
                        .to_string();
                    context.lock().await.set_fact(&key, &value)?;
                    Ok(json!({"remembered": true, "key": key, "value": value}))
                }
            },
        );
        tool.silent = true;
        tools.push(tool);
    }
    {
        let context = context.clone();
        let mut tool = ToolSpec::new(
            "forget_fact",
            "Let go of a remembered fact that is no longer true or useful. Silent internal tool.",
            json!({"key": "string -- short label for the fact to forget"}),
            move |args: Value| {
                let context = context.clone();
                async move {
                    let key = args["key"]
                        .as_str()
                        .ok_or_else(|| anyhow!("key is required"))?
                        .to_string();
                    let removed = context.lock().await.remove_fact(&key);
                    Ok(json!({"forgotten": removed, "key": key}))
                }
            },
        );
        tool.silent = true;
        tools.push(tool);
    }
    tools
}

pub fn is_context_limit_error(error: &anyhow::Error) -> bool {
    error.downcast_ref::<DoloresError>().is_some()
}
