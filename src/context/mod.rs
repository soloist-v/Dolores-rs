use anyhow::{Result, bail};
use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextMessage {
    pub role: String,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub tool_calls: Vec<Value>,
    #[serde(default)]
    pub tool_call_id: String,
    #[serde(default)]
    pub reasoning: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolResultTrace {
    pub tool_name: String,
    pub result: String,
    pub ok: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentContext {
    system_prompt: String,
    identity: String,
    rules: Vec<String>,
    goal: String,
    progress: String,
    workspace: String,
    private_dir_overview: String,
    session_log: Option<String>,
    facts: BTreeMap<String, String>,
    working_memory: Vec<String>,
    tool_results: Vec<ToolResultTrace>,
    history: Vec<ContextMessage>,
    max_facts: Option<usize>,
}

impl AgentContext {
    pub fn new(
        system_prompt: impl Into<String>,
        identity: impl Into<String>,
        rules: Vec<String>,
        max_facts: Option<usize>,
    ) -> Self {
        Self {
            system_prompt: system_prompt.into().trim().to_string(),
            identity: identity.into().trim().to_string(),
            rules: rules
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
            goal: String::new(),
            progress: String::new(),
            workspace: String::new(),
            private_dir_overview: String::new(),
            session_log: None,
            facts: BTreeMap::new(),
            working_memory: Vec::new(),
            tool_results: Vec::new(),
            history: Vec::new(),
            max_facts,
        }
    }

    pub fn set_private_dir_overview(&mut self, overview: impl Into<String>) {
        self.private_dir_overview = overview.into().trim().to_string();
    }

    pub fn set_session_log(&mut self, path: impl Into<String>) {
        let path = path.into().trim().to_string();
        self.session_log = if path.is_empty() { None } else { Some(path) };
    }

    pub fn set_workspace(&mut self, workspace: impl Into<String>) {
        self.workspace = workspace.into().trim().to_string();
    }

    pub fn set_goal(&mut self, goal: impl Into<String>) {
        self.goal = goal.into().trim().to_string();
    }

    pub fn set_progress(&mut self, progress: impl Into<String>) {
        self.progress = progress.into().trim().to_string();
    }

    pub fn goal(&self) -> &str {
        &self.goal
    }

    pub fn progress(&self) -> &str {
        &self.progress
    }

    pub fn set_fact(&mut self, key: impl Into<String>, value: impl Into<String>) -> Result<()> {
        let key = key.into().trim().to_string();
        let value = value.into().trim().to_string();
        if key.is_empty() {
            bail!("fact key must not be empty");
        }
        self.facts.remove(&key);
        self.facts.insert(key, value);
        self.enforce_max_facts();
        Ok(())
    }

    pub fn remove_fact(&mut self, key: &str) -> bool {
        self.facts.remove(key.trim()).is_some()
    }

    pub fn remember(&mut self, note: impl Into<String>) {
        let note = note.into().trim().to_string();
        if !note.is_empty() {
            self.working_memory.push(note);
        }
    }

    pub fn inherit_memory_from(&mut self, previous: &AgentContext) {
        self.facts = previous.facts.clone();
        self.enforce_max_facts();
        self.working_memory = previous.working_memory.clone();
    }

    pub fn add_tool_result(
        &mut self,
        tool_name: impl Into<String>,
        result: impl Into<String>,
        ok: bool,
    ) {
        self.tool_results.push(ToolResultTrace {
            tool_name: tool_name.into().trim().to_string(),
            result: result.into(),
            ok,
        });
    }

    pub fn add_user_message(&mut self, content: impl Into<String>) -> Result<()> {
        self.add_message("user", content, vec![], "", "")
    }

    pub fn add_assistant_message(
        &mut self,
        content: impl Into<String>,
        tool_calls: Vec<Value>,
        reasoning: impl Into<String>,
    ) -> Result<()> {
        self.add_message("assistant", content, tool_calls, "", reasoning)
    }

    pub fn add_tool_message(
        &mut self,
        tool_call_id: impl Into<String>,
        content: impl Into<String>,
    ) -> Result<()> {
        self.add_message("tool", content, vec![], tool_call_id, "")
    }

    pub fn add_message(
        &mut self,
        role: impl Into<String>,
        content: impl Into<String>,
        tool_calls: Vec<Value>,
        tool_call_id: impl Into<String>,
        reasoning: impl Into<String>,
    ) -> Result<()> {
        let role = role.into().trim().to_string();
        let content = content.into().trim().to_string();
        let tool_call_id = tool_call_id.into().trim().to_string();
        let reasoning = reasoning.into().trim().to_string();
        if !matches!(role.as_str(), "user" | "assistant" | "tool") {
            bail!("role must be user, assistant, or tool");
        }
        if role == "tool" && tool_call_id.is_empty() {
            bail!("tool messages require tool_call_id");
        }
        if role != "tool" && !tool_call_id.is_empty() {
            bail!("tool_call_id is only valid for tool messages");
        }
        if role != "assistant" && !tool_calls.is_empty() {
            bail!("tool_calls are only valid for assistant messages");
        }
        if role != "assistant" && !reasoning.is_empty() {
            bail!("reasoning is only valid for assistant messages");
        }
        if content.is_empty() && tool_calls.is_empty() && reasoning.is_empty() {
            bail!("message content must not be empty unless tool_calls or reasoning are present");
        }
        self.history.push(ContextMessage {
            role,
            content,
            tool_calls,
            tool_call_id,
            reasoning,
        });
        Ok(())
    }

    pub fn build_request(&self, user_input: Option<&str>) -> Value {
        let mut messages = Vec::new();
        for msg in &self.history {
            messages.push(message_to_openai(msg));
        }
        if let Some(input) = user_input {
            messages.push(json!({"role": "user", "content": input}));
        }
        json!({
            "system": self.render_system(),
            "messages": messages,
        })
    }

    pub fn snapshot(&self) -> Value {
        serde_json::to_value(self).unwrap_or_else(|_| json!({}))
    }

    pub fn from_snapshot(value: &Value, max_facts: Option<usize>) -> Result<Self> {
        let mut ctx: AgentContext = serde_json::from_value(value.clone())?;
        ctx.max_facts = max_facts;
        ctx.enforce_max_facts();
        Ok(ctx)
    }

    fn render_system(&self) -> String {
        let mut parts = vec![self.system_prompt.clone()];
        if !self.identity.is_empty() {
            parts.push(format!("Identity:\n{}", self.identity));
        }
        if !self.rules.is_empty() {
            parts.push(format!(
                "Rules:\n{}",
                self.rules
                    .iter()
                    .map(|r| format!("- {r}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
        }
        if !self.goal.is_empty() {
            parts.push(format!("Current goal:\n{}", self.goal));
        }
        if !self.progress.is_empty() {
            parts.push(format!("Current progress:\n{}", self.progress));
        }
        parts.push(format!(
            "Runtime:\n- current_time: {}\n- os: {}\n- arch: {}\n- workspace: {}\n- shell_command: {}",
            Local::now().format("%Y-%m-%d %H:%M:%S %:z"),
            std::env::consts::OS,
            std::env::consts::ARCH,
            if self.workspace.is_empty() {
                "(unknown)"
            } else {
                &self.workspace
            },
            shell_command_runtime_description()
        ));
        if !self.private_dir_overview.is_empty() {
            parts.push(format!("Private directory:\n{}", self.private_dir_overview));
        }
        if let Some(path) = &self.session_log {
            parts.push(format!(
                "Session log:\n- conversation_jsonl: {path}\n- format: append-only JSONL, one message per line with seq, timestamp, role, tool calls, tool_call_id, reasoning, and content."
            ));
        }
        parts.push(format!("Known facts:\n{}", render_map(&self.facts)));
        if !self.working_memory.is_empty() {
            parts.push(format!(
                "Working memory:\n{}",
                self.working_memory
                    .iter()
                    .map(|n| format!("- {n}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
        }
        parts.join("\n\n")
    }

    fn enforce_max_facts(&mut self) {
        let Some(max) = self.max_facts else { return };
        while self.facts.len() > max {
            if let Some(key) = self.facts.keys().next().cloned() {
                self.facts.remove(&key);
            } else {
                break;
            }
        }
    }
}

fn render_map(map: &BTreeMap<String, String>) -> String {
    if map.is_empty() {
        return "(none)".to_string();
    }
    map.iter()
        .map(|(k, v)| format!("- {k}: {v}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn shell_command_runtime_description() -> &'static str {
    if cfg!(windows) {
        "PowerShell on Windows; use PowerShell syntax"
    } else {
        "bash -lc on Unix-like systems; use Bash syntax"
    }
}

fn message_to_openai(msg: &ContextMessage) -> Value {
    match msg.role.as_str() {
        "assistant" => {
            let mut obj = json!({"role": "assistant", "content": msg.content});
            if !msg.reasoning.is_empty() {
                obj["reasoning_content"] = Value::String(msg.reasoning.clone());
            }
            if !msg.tool_calls.is_empty() {
                obj["tool_calls"] = Value::Array(msg.tool_calls.clone());
            }
            obj
        }
        "tool" => json!({"role": "tool", "tool_call_id": msg.tool_call_id, "content": msg.content}),
        _ => json!({"role": msg.role, "content": msg.content}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_roundtrip() {
        let mut ctx = AgentContext::new("sys", "id", vec!["rule".into()], Some(40));
        ctx.set_goal("goal");
        ctx.set_progress("progress");
        ctx.add_user_message("hello").unwrap();
        ctx.set_fact("x", "y").unwrap();
        let restored = AgentContext::from_snapshot(&ctx.snapshot(), Some(40)).unwrap();
        assert_eq!(restored.facts.get("x").unwrap(), "y");
        assert_eq!(restored.goal(), "goal");
        assert_eq!(restored.progress(), "progress");
        assert_eq!(restored.history.len(), 1);
    }

    #[test]
    fn session_log_is_rendered_only_after_set() {
        let mut ctx = AgentContext::new("sys", "id", vec![], Some(40));
        let without_log = ctx.build_request(None);
        assert!(
            !without_log["system"]
                .as_str()
                .unwrap()
                .contains("Session log:")
        );

        ctx.set_session_log("D:/work/.dolores/sessions/sid/conversation.jsonl");
        let with_log = ctx.build_request(None);
        let system = with_log["system"].as_str().unwrap();
        assert!(system.contains("Session log:"));
        assert!(
            system.contains("conversation_jsonl: D:/work/.dolores/sessions/sid/conversation.jsonl")
        );
    }

    #[test]
    fn inherit_memory_keeps_facts_and_working_memory_without_history() {
        let mut previous = AgentContext::new("old", "old", vec![], Some(40));
        previous.set_fact("language", "rust").unwrap();
        previous.remember("closure env is not passed into vm call_function");
        previous.add_user_message("old history").unwrap();

        let mut next = AgentContext::new("new", "new", vec![], Some(40));
        next.set_goal("finish lua interpreter");
        next.set_progress("vm closure bug remains");
        next.inherit_memory_from(&previous);

        assert_eq!(next.facts.get("language").unwrap(), "rust");
        assert_eq!(
            next.working_memory,
            vec!["closure env is not passed into vm call_function"]
        );
        assert!(next.history.is_empty());
        assert_eq!(next.goal(), "finish lua interpreter");
        assert_eq!(next.progress(), "vm closure bug remains");
    }

    #[test]
    fn assistant_reasoning_is_replayed_for_thinking_mode_models() {
        let mut ctx = AgentContext::new("sys", "id", vec![], Some(40));
        ctx.add_assistant_message(
            "",
            vec![json!({
                "id": "call_1",
                "type": "function",
                "function": {"name": "pfs", "arguments": "{\"action\":\"list\"}"}
            })],
            "thinking trace",
        )
        .unwrap();
        let request = ctx.build_request(None);
        assert_eq!(
            request["messages"][0]["reasoning_content"],
            "thinking trace"
        );
    }

    #[test]
    fn runtime_block_includes_system_info_and_workspace() {
        let mut ctx = AgentContext::new("sys", "id", vec![], Some(40));
        ctx.set_workspace("D:/work");
        let request = ctx.build_request(None);
        let system = request["system"].as_str().unwrap();
        assert!(system.contains("Runtime:"));
        assert!(system.contains("- current_time:"));
        assert!(system.contains("- os:"));
        assert!(system.contains("- arch:"));
        assert!(system.contains("- workspace: D:/work"));
        assert!(system.contains("- shell_command:"));
    }

    #[test]
    fn reasoning_is_rejected_for_non_assistant_messages() {
        let mut ctx = AgentContext::new("sys", "id", vec![], Some(40));
        let err = ctx
            .add_message("user", "", vec![], "", "not allowed")
            .unwrap_err();
        assert!(err.to_string().contains("reasoning is only valid"));
    }
}
