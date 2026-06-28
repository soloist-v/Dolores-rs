use crate::input::{
    image_mime, image_source_summary, parse_image_attachment_meta, render_image_attachment_meta,
    render_image_placeholder, ImageAttachmentMeta,
};
use crate::utils::AsPosixPath;
use anyhow::{bail, Result};
#[cfg(test)]
use rig_core::message::AssistantContent;
use rig_core::message::{Message, Text, UserContent};
use rig_core::OneOrMany;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use tracing::error;

pub(crate) const MAX_REVEALED_IMAGES_PER_TURN: usize = 3;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CompletionInput {
    pub(crate) prompt: Message,
    pub(crate) history: OneOrMany<Message>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct AgentContext {
    system_prompt: String,
    identity: String,
    rules: Vec<String>,
    workspace: String,
    session_log: Option<String>,
    history: OneOrMany<Message>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prompt: Option<Message>,
    #[serde(skip)]
    visible_image_ids: HashSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RevealImagesResult {
    pub(crate) accepted: Vec<String>,
    pub(crate) ignored: Vec<String>,
}

impl AgentContext {
    pub(crate) fn new(
        system_prompt: impl Into<String>,
        identity: impl Into<String>,
        rules: Vec<String>,
    ) -> Self {
        Self::new_with_workspace(
            system_prompt,
            identity,
            rules,
            fallback_workspace("AgentContext::new"),
        )
    }

    pub(crate) fn new_with_workspace(
        system_prompt: impl Into<String>,
        identity: impl Into<String>,
        rules: Vec<String>,
        workspace: impl Into<String>,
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
            workspace: normalize_workspace(workspace, "AgentContext::new_with_workspace"),
            session_log: None,
            history: OneOrMany::one(Message::system(String::new())),
            prompt: None,
            visible_image_ids: HashSet::new(),
        };
        *ctx.history.first_mut() = Message::system(ctx.render_system());
        ctx
    }

    pub(crate) fn set_session_log(&mut self, path: impl Into<String>) {
        let path = path.into().trim().to_string();
        self.session_log = if path.is_empty() { None } else { Some(path) };
    }

    pub(crate) fn set_workspace(&mut self, workspace: impl Into<String>) {
        self.workspace = normalize_workspace(workspace, "AgentContext::set_workspace");
    }

    pub(crate) fn history(&self) -> &OneOrMany<Message> {
        &self.history
    }

    pub(crate) fn prompt(&self) -> Option<&Message> {
        self.prompt.as_ref()
    }

    pub(crate) fn add_user_message(&mut self, message: Message) -> Result<()> {
        if !matches!(message, Message::User { .. }) {
            bail!("add_user_message only accepts Message::User");
        }
        self.set_prompt(message);
        Ok(())
    }

    pub(crate) fn add_tool_message(
        &mut self,
        tool_call_id: impl Into<String>,
        content: impl Into<String>,
    ) {
        self.set_prompt(Message::tool_result(tool_call_id, content));
    }

    pub(crate) fn push_message(&mut self, message: Message) {
        self.promote_prompt();
        self.history.push(message);
    }

    pub(crate) fn reset_history(&mut self) {
        self.history = OneOrMany::one(Message::system(self.render_system()));
        self.prompt = None;
        self.visible_image_ids.clear();
    }

    pub(crate) fn reveal_images(&mut self, image_ids: Vec<String>) -> Result<RevealImagesResult> {
        let mut requested = Vec::new();
        for image_id in image_ids {
            let image_id = image_id.trim().to_string();
            if image_id.is_empty() || requested.contains(&image_id) {
                continue;
            }
            requested.push(image_id);
        }
        if requested.is_empty() {
            bail!("reveal_image requires at least one non-empty image_id");
        }
        let ignored_by_limit =
            requested.split_off(requested.len().min(MAX_REVEALED_IMAGES_PER_TURN));
        let known = self.history_image_ids();
        let mut accepted = Vec::new();
        let mut ignored = ignored_by_limit;
        for image_id in requested {
            if known.contains(&image_id) {
                self.visible_image_ids.insert(image_id.clone());
                accepted.push(image_id);
            } else {
                ignored.push(image_id);
            }
        }
        Ok(RevealImagesResult { accepted, ignored })
    }

    pub(crate) fn build_completion_input(&mut self) -> CompletionInput {
        *self.history.first_mut() = Message::system(self.render_system());
        let visible_image_ids = std::mem::take(&mut self.visible_image_ids);
        let history = project_history_images(&self.history, &visible_image_ids);
        CompletionInput {
            prompt: self
                .prompt
                .clone()
                .unwrap_or_else(|| Message::user(String::new())),
            history,
        }
    }

    pub(crate) fn snapshot(&self) -> Value {
        serde_json::to_value(self).unwrap_or_else(|_| json!({}))
    }

    pub(crate) fn from_snapshot(value: &Value) -> Result<Self> {
        let raw: AgentContextRaw = serde_json::from_value(value.clone())?;
        let mut ctx = Self {
            system_prompt: raw.system_prompt,
            identity: raw.identity,
            rules: raw.rules,
            workspace: normalize_workspace(raw.workspace, "AgentContext::from_snapshot"),
            session_log: raw.session_log,
            history: OneOrMany::one(Message::system(String::new())),
            prompt: raw.prompt,
            visible_image_ids: HashSet::new(),
        };
        *ctx.history.first_mut() = Message::system(ctx.render_system());
        ctx.apply_history_value(raw.history)?;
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

    fn history_image_ids(&self) -> HashSet<String> {
        let mut ids = HashSet::new();
        for message in self.history.iter() {
            if let Message::User { content } = message {
                collect_image_ids(content, &mut ids);
            }
        }
        ids
    }

    fn render_system(&self) -> String {
        let workspace = normalize_workspace(self.workspace.clone(), "AgentContext::render_system");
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
        parts.push(format!(
            "Runtime:\n- os: {}\n- arch: {}\n- workspace: {}\n- shell_command: {}",
            std::env::consts::OS,
            std::env::consts::ARCH,
            workspace,
            shell_command_runtime_description()
        ));
        if let Some(path) = &self.session_log {
            parts.push(format!(
                "Session log:\n- conversation_jsonl: {path}\n- format: append-only JSONL, one message per line with seq, timestamp, and rig_core message."
            ));
        }
        parts.join("\n\n")
    }
}

fn normalize_workspace(workspace: impl Into<String>, source: &str) -> String {
    let workspace = workspace.into().trim().to_string();
    if !workspace.is_empty() {
        return workspace;
    }
    error!(
        source,
        "AgentContext workspace is empty; falling back to current working directory"
    );
    fallback_workspace(source)
}

fn fallback_workspace(source: &str) -> String {
    match std::env::current_dir() {
        Ok(path) => path.as_posix_path(),
        Err(error) => {
            error!(
                source,
                error = %error,
                "failed to resolve current working directory for AgentContext workspace fallback; using '.'"
            );
            ".".to_string()
        }
    }
}

fn collect_image_ids(content: &OneOrMany<UserContent>, ids: &mut HashSet<String>) {
    for part in content.iter() {
        if let UserContent::Text(Text { text, .. }) = part {
            if let Some(meta) = parse_image_attachment_meta(text) {
                ids.insert(meta.image_id);
            }
        }
    }
}

fn project_history_images(
    history: &OneOrMany<Message>,
    visible_image_ids: &HashSet<String>,
) -> OneOrMany<Message> {
    let messages = history
        .iter()
        .map(|message| match message {
            Message::User { content } => Message::User {
                content: project_user_images(content, visible_image_ids),
            },
            _ => message.clone(),
        })
        .collect::<Vec<_>>();
    OneOrMany::many(messages).unwrap_or_else(|_| OneOrMany::one(Message::system(String::new())))
}

fn project_user_images(
    content: &OneOrMany<UserContent>,
    visible_image_ids: &HashSet<String>,
) -> OneOrMany<UserContent> {
    let mut projected = Vec::new();
    let mut pending_meta: Option<ImageAttachmentMeta> = None;
    for part in content.iter().cloned() {
        match part {
            UserContent::Text(Text { text, .. }) => {
                if let Some(meta) = parse_image_attachment_meta(&text) {
                    flush_pending_image_meta(&mut projected, &mut pending_meta);
                    pending_meta = Some(meta);
                } else {
                    flush_pending_image_meta(&mut projected, &mut pending_meta);
                    projected.push(UserContent::text(text));
                }
            }
            UserContent::Image(image) => {
                let meta = pending_meta.take().unwrap_or_else(|| {
                    ImageAttachmentMeta::new(
                        "(unknown)",
                        "image",
                        image_mime(&image),
                        image_source_summary(&image.data),
                    )
                });
                if visible_image_ids.contains(&meta.image_id) {
                    let meta = meta.with_status("visible");
                    projected.push(UserContent::text(render_image_attachment_meta(&meta)));
                    projected.push(UserContent::Image(image));
                } else {
                    let meta = meta.with_status("hidden");
                    projected.push(UserContent::text(render_image_attachment_meta(&meta)));
                    projected.push(UserContent::text(render_image_placeholder(&meta)));
                }
            }
            other => {
                flush_pending_image_meta(&mut projected, &mut pending_meta);
                projected.push(other);
            }
        }
    }
    flush_pending_image_meta(&mut projected, &mut pending_meta);
    OneOrMany::many(projected).unwrap_or_else(|_| OneOrMany::one(UserContent::text("")))
}

fn flush_pending_image_meta(
    projected: &mut Vec<UserContent>,
    pending_meta: &mut Option<ImageAttachmentMeta>,
) {
    if let Some(meta) = pending_meta.take() {
        projected.push(UserContent::text(render_image_attachment_meta(&meta)));
    }
}

#[derive(Debug, Deserialize)]
struct AgentContextRaw {
    system_prompt: String,
    identity: String,
    rules: Vec<String>,
    workspace: String,
    session_log: Option<String>,
    history: Value,
    #[serde(default)]
    prompt: Option<Message>,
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
        AssistantContent::Text(Text { text, .. }) => text.clone(),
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
        UserContent::Text(Text { text, .. }) => text.clone(),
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
    use crate::input::{
        normalize_image_content, parse_image_attachment_meta, IMAGE_PLACEHOLDER_PREFIX,
    };
    use rig_core::message::{DocumentSourceKind, Image, ImageDetail, ImageMediaType};

    fn text_input(text: &str) -> OneOrMany<UserContent> {
        OneOrMany::one(UserContent::text(text))
    }

    fn user_message(text: &str) -> Message {
        Message::User {
            content: text_input(text),
        }
    }

    fn image_message() -> Message {
        Message::User {
            content: OneOrMany::many(normalize_image_content(vec![
                UserContent::text("look"),
                UserContent::Image(Image {
                    data: DocumentSourceKind::Base64("abc".to_string()),
                    media_type: Some(ImageMediaType::PNG),
                    detail: Some(ImageDetail::Auto),
                    additional_params: None,
                }),
            ]))
            .unwrap(),
        }
    }

    fn first_user_content(input: &CompletionInput) -> &OneOrMany<UserContent> {
        input
            .history
            .iter()
            .find_map(|message| match message {
                Message::User { content } => Some(content),
                _ => None,
            })
            .unwrap()
    }

    fn first_image_id(message: &Message) -> String {
        let Message::User { content } = message else {
            panic!("expected user message")
        };
        content
            .iter()
            .find_map(|part| match part {
                UserContent::Text(Text { text, .. }) => {
                    parse_image_attachment_meta(text).map(|meta| meta.image_id)
                }
                _ => None,
            })
            .unwrap()
    }

    #[test]
    fn snapshot_roundtrip() {
        let mut ctx = AgentContext::new("sys", "id", vec!["rule".into()]);
        ctx.add_user_message(user_message("hello")).unwrap();
        let restored = AgentContext::from_snapshot(&ctx.snapshot()).unwrap();
        assert_eq!(restored.history().len(), 1);
        assert_eq!(message_text(restored.prompt().unwrap()), "hello");
    }

    #[test]
    fn session_log_is_rendered_only_after_set() {
        let mut ctx = AgentContext::new("sys", "id", vec![]);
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
        let mut ctx = AgentContext::new("sys", "id", vec![]);
        ctx.set_workspace("D:/workspace");
        let request = ctx.build_completion_input();
        let system = message_text(request.history.first_ref());
        assert!(system.contains("Runtime:"));
        assert!(system.contains("workspace: D:/workspace"));
        assert!(system.contains("shell_command:"));
    }

    #[test]
    fn reset_history_keeps_runtime_state_and_clears_prompt() {
        let mut ctx =
            AgentContext::new_with_workspace("sys", "id", vec!["rule".into()], "D:/workspace");
        ctx.set_session_log("D:/sessions/sid/conversation.jsonl");
        ctx.add_user_message(user_message("old prompt")).unwrap();
        ctx.push_message(Message::assistant("old answer"));
        let old_history_len = ctx.history().len();

        ctx.reset_history();

        assert!(old_history_len > 1);
        assert_eq!(ctx.history().len(), 1);
        assert!(ctx.prompt().is_none());

        let input = ctx.build_completion_input();
        let system = message_text(input.history.first_ref());
        assert!(system.contains("workspace: D:/workspace"));
        assert!(system.contains("conversation_jsonl"));
    }

    #[test]
    fn legacy_history_array_restores_last_message_as_prompt() {
        let history = vec![Message::user("hello"), Message::assistant("hi")];
        let snapshot = json!({
            "system_prompt": "sys",
            "identity": "id",
            "rules": [],
            "workspace": "",
            "session_log": null,
            "history": history,
        });

        let restored = AgentContext::from_snapshot(&snapshot).unwrap();
        assert_eq!(message_text(restored.prompt().unwrap()), "hi");
        assert_eq!(restored.history().len(), 2);
        assert_eq!(
            message_text(restored.history().iter().nth(1).unwrap()),
            "hello"
        );
    }

    #[test]
    fn current_prompt_image_stays_visible() {
        let mut ctx = AgentContext::new("sys", "id", vec![]);
        ctx.add_user_message(image_message()).unwrap();

        let input = ctx.build_completion_input();
        let Message::User { content } = input.prompt else {
            panic!("expected prompt user message")
        };
        assert!(
            content
                .iter()
                .any(|part| matches!(part, UserContent::Image(_)))
        );
    }

    #[test]
    fn history_image_is_hidden_by_default() {
        let mut ctx = AgentContext::new("sys", "id", vec![]);
        ctx.add_user_message(image_message()).unwrap();
        ctx.push_message(Message::assistant("ok"));

        let input = ctx.build_completion_input();
        let content = first_user_content(&input);
        assert_eq!(content.len(), 3);
        assert!(
            !content
                .iter()
                .any(|part| matches!(part, UserContent::Image(_)))
        );
        assert!(content.iter().any(|part| {
            matches!(part, UserContent::Text(Text { text, .. }) if text.starts_with(IMAGE_PLACEHOLDER_PREFIX))
        }));
        assert!(content.iter().any(|part| {
            matches!(part, UserContent::Text(Text { text, .. }) if parse_image_attachment_meta(text).is_some_and(|meta| meta.status == "hidden"))
        }));
    }

    #[test]
    fn reveal_image_is_one_shot_history_projection() {
        let message = image_message();
        let image_id = first_image_id(&message);
        let mut ctx = AgentContext::new("sys", "id", vec![]);
        ctx.add_user_message(message).unwrap();
        ctx.push_message(Message::assistant("ok"));

        let result = ctx.reveal_images(vec![image_id]).unwrap();
        assert_eq!(result.accepted.len(), 1);
        let revealed = ctx.build_completion_input();
        assert_eq!(first_user_content(&revealed).len(), 3);
        assert!(
            first_user_content(&revealed)
                .iter()
                .any(|part| matches!(part, UserContent::Image(_)))
        );

        let hidden_again = ctx.build_completion_input();
        assert!(
            !first_user_content(&hidden_again)
                .iter()
                .any(|part| matches!(part, UserContent::Image(_)))
        );
    }
}
