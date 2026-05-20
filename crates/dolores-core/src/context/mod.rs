use anyhow::{Result, bail};
use chrono::Local;
use rig_core::OneOrMany;
use rig_core::message::Message;
#[cfg(test)]
use rig_core::message::{AssistantContent, Text, UserContent};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompletionInput {
    pub prompt: Message,
    pub history: OneOrMany<Message>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentContext {
    system_prompt: String,
    identity: String,
    rules: Vec<String>,
    goal: String,
    progress: String,
    workspace: String,
    session_log: Option<String>,
    facts: BTreeMap<String, String>,
    working_memory: Vec<String>,
    history: OneOrMany<Message>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prompt: Option<Message>,
    max_facts: Option<usize>,
}

impl AgentContext {
    pub fn new(
        system_prompt: impl Into<String>,
        identity: impl Into<String>,
        rules: Vec<String>,
        max_facts: Option<usize>,
    ) -> Self {
        let system_prompt = system_prompt.into().trim().to_string();
        let identity = identity.into().trim().to_string();
        let rules = rules
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let mut ctx = Self {
            system_prompt,
            identity,
            rules,
            goal: String::new(),
            progress: String::new(),
            workspace: String::new(),
            session_log: None,
            facts: BTreeMap::new(),
            working_memory: Vec::new(),
            history: OneOrMany::one(Message::system(String::new())),
            prompt: None,
            max_facts,
        };
        *ctx.history.first_mut() = Message::system(ctx.render_system());
        ctx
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

    pub fn history(&self) -> &OneOrMany<Message> {
        &self.history
    }

    pub fn prompt(&self) -> Option<&Message> {
        self.prompt.as_ref()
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

    pub fn add_user_message(&mut self, message: Message) -> Result<()> {
        if !matches!(message, Message::User { .. }) {
            bail!("add_user_message only accepts Message::User");
        }
        self.set_prompt(message);
        Ok(())
    }

    pub fn add_tool_message(
        &mut self,
        tool_call_id: impl Into<String>,
        content: impl Into<String>,
    ) {
        self.set_prompt(Message::tool_result(tool_call_id, content));
    }

    pub fn push_message(&mut self, message: Message) {
        self.promote_prompt();
        self.history.push(message);
    }

    pub fn build_completion_input(&mut self) -> CompletionInput {
        *self.history.first_mut() = Message::system(self.render_system());
        CompletionInput {
            prompt: self
                .prompt
                .clone()
                .unwrap_or_else(|| Message::user(String::new())),
            history: self.history.clone(),
        }
    }

    pub fn snapshot(&self) -> Value {
        serde_json::to_value(self).unwrap_or_else(|_| json!({}))
    }

    pub fn from_snapshot(value: &Value, max_facts: Option<usize>) -> Result<Self> {
        let raw: AgentContextRaw = serde_json::from_value(value.clone())?;
        let mut ctx = Self {
            system_prompt: raw.system_prompt,
            identity: raw.identity,
            rules: raw.rules,
            goal: raw.goal,
            progress: raw.progress,
            workspace: raw.workspace,
            session_log: raw.session_log,
            facts: raw.facts,
            working_memory: raw.working_memory,
            history: OneOrMany::one(Message::system(String::new())),
            prompt: raw.prompt,
            max_facts: max_facts.or(raw.max_facts),
        };
        *ctx.history.first_mut() = Message::system(ctx.render_system());
        ctx.apply_history_value(raw.history)?;
        ctx.enforce_max_facts();
        Ok(ctx)
    }

    fn set_prompt(&mut self, message: Message) {
        self.promote_prompt();
        self.prompt = Some(message);
    }

    fn promote_prompt(&mut self) {
        if let Some(prompt) = self.prompt.take() {
            self.history.push(prompt);
        }
    }

    fn apply_history_value(&mut self, history: Value) -> Result<()> {
        if history.is_null() {
            return Ok(());
        }
        let messages: Vec<Message> = serde_json::from_value(history)?;
        if messages.is_empty() {
            return Ok(());
        }
        if matches!(messages.first(), Some(Message::System { .. })) {
            for message in messages.into_iter().skip(1) {
                self.history.push(message);
            }
            return Ok(());
        }
        for message in messages.iter().take(messages.len().saturating_sub(1)) {
            self.history.push(message.clone());
        }
        self.prompt = Some(messages.last().cloned().expect("messages is non-empty"));
        Ok(())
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
        if let Some(path) = &self.session_log {
            parts.push(format!(
                "Session log:\n- conversation_jsonl: {path}\n- format: append-only JSONL, one message per line with seq, timestamp, and rig_core message."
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

#[derive(Debug, Deserialize)]
struct AgentContextRaw {
    system_prompt: String,
    identity: String,
    rules: Vec<String>,
    goal: String,
    progress: String,
    workspace: String,
    session_log: Option<String>,
    facts: BTreeMap<String, String>,
    working_memory: Vec<String>,
    history: Value,
    #[serde(default)]
    prompt: Option<Message>,
    max_facts: Option<usize>,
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

#[cfg(test)]
pub(crate) fn message_text(message: &Message) -> String {
    match message {
        Message::System { content } => content.clone(),
        Message::User { content } => content
            .iter()
            .map(user_content_text)
            .filter(|text| !text.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        Message::Assistant { content, .. } => content
            .iter()
            .map(assistant_content_text)
            .filter(|text| !text.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

#[cfg(test)]
fn assistant_content_text(content: &AssistantContent) -> String {
    match content {
        AssistantContent::Text(Text { text }) => text.clone(),
        AssistantContent::Reasoning(reasoning) => reasoning.display_text(),
        AssistantContent::ToolCall(tool_call) => {
            serde_json::to_string(tool_call).unwrap_or_else(|_| "[tool_call]".into())
        }
        AssistantContent::Image(_) => "[image]".to_string(),
    }
}

#[cfg(test)]
fn user_content_text(content: &UserContent) -> String {
    match content {
        UserContent::Text(Text { text }) => text.clone(),
        UserContent::ToolResult(result) => serde_json::to_string(result).unwrap_or_default(),
        UserContent::Image(_) => "[image]".to_string(),
        UserContent::Audio(_) => "[audio]".to_string(),
        UserContent::Video(_) => "[video]".to_string(),
        UserContent::Document(_) => "[document]".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_input(text: &str) -> OneOrMany<UserContent> {
        OneOrMany::one(UserContent::text(text))
    }

    fn user_message(text: &str) -> Message {
        Message::User {
            content: text_input(text),
        }
    }

    #[test]
    fn snapshot_roundtrip() {
        let mut ctx = AgentContext::new("sys", "id", vec!["rule".into()], Some(40));
        ctx.set_goal("goal");
        ctx.set_progress("progress");
        ctx.add_user_message(user_message("hello")).unwrap();
        ctx.set_fact("x", "y").unwrap();
        let restored = AgentContext::from_snapshot(&ctx.snapshot(), Some(40)).unwrap();
        assert_eq!(restored.facts.get("x").unwrap(), "y");
        assert_eq!(restored.goal(), "goal");
        assert_eq!(restored.progress(), "progress");
        assert_eq!(restored.history().len(), 1);
        assert_eq!(message_text(restored.prompt().unwrap()), "hello");
    }

    #[test]
    fn session_log_is_rendered_only_after_set() {
        let mut ctx = AgentContext::new("sys", "id", vec![], Some(40));
        let without_log = ctx.build_completion_input();
        let system = message_text(without_log.history.first_ref());
        assert!(!system.contains("Session log:"));

        ctx.set_session_log("D:/work/sessions/sid/conversation.jsonl");
        let with_log = ctx.build_completion_input();
        let system = message_text(with_log.history.first_ref());
        assert!(system.contains("Session log:"));
        assert!(system.contains("conversation_jsonl"));
    }

    #[test]
    fn runtime_block_includes_system_info_and_workspace() {
        let mut ctx = AgentContext::new("sys", "id", vec![], Some(40));
        ctx.set_workspace("D:/workspace");
        let request = ctx.build_completion_input();
        let system = message_text(request.history.first_ref());
        assert!(system.contains("Runtime:"));
        assert!(system.contains("workspace: D:/workspace"));
        assert!(system.contains("shell_command:"));
    }

    #[test]
    fn inherit_memory_keeps_facts_and_working_memory_without_history() {
        let mut previous = AgentContext::new("old", "old", vec![], Some(40));
        previous.set_fact("language", "rust").unwrap();
        previous.remember("closure env is not passed into vm call_function");
        previous
            .add_user_message(user_message("old history"))
            .unwrap();

        let mut next = AgentContext::new("new", "new", vec![], Some(40));
        next.set_goal("finish lua interpreter");
        next.inherit_memory_from(&previous);

        assert_eq!(next.facts.get("language").unwrap(), "rust");
        assert_eq!(next.working_memory.len(), 1);
        assert_eq!(next.history().len(), 1);
        assert!(next.prompt().is_none());
        assert_eq!(next.goal(), "finish lua interpreter");
    }

    #[test]
    fn legacy_history_array_restores_last_message_as_prompt() {
        let history = vec![Message::user("hello"), Message::assistant("hi")];
        let snapshot = json!({
            "system_prompt": "sys",
            "identity": "id",
            "rules": [],
            "goal": "",
            "progress": "",
            "workspace": "",
            "session_log": null,
            "facts": {},
            "working_memory": [],
            "history": history,
        });

        let restored = AgentContext::from_snapshot(&snapshot, Some(40)).unwrap();
        assert_eq!(message_text(restored.prompt().unwrap()), "hi");
        assert_eq!(restored.history().len(), 2);
        assert_eq!(
            message_text(restored.history().iter().nth(1).unwrap()),
            "hello"
        );
    }
}
