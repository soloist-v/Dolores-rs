use crate::input::{
    ImageAttachmentMeta, image_mime, image_source_summary, parse_image_attachment_meta,
    render_image_attachment_meta, render_image_placeholder,
};
use crate::utils::AsPosixPath;
use anyhow::{Result, bail};
#[cfg(test)]
use rig_core::message::AssistantContent;
use rig_core::message::{Message, Text, UserContent};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::Path;

pub const MAX_REVEALED_IMAGES_PER_TURN: usize = 3;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompletionInput {
    pub prompt: Message,
    pub history: Vec<Message>,
}

#[derive(Debug, Clone)]
pub struct AgentContext {
    system_prompt: String,
    identity: String,
    rules: Vec<String>,
    workspace: String,
    history: Vec<Message>,
    prompt: Option<Message>,
    visible_image_ids: HashSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevealImagesResult {
    pub accepted: Vec<String>,
    pub ignored: Vec<String>,
}

impl AgentContext {
    pub fn new(
        system_prompt: impl Into<String>,
        identity: impl Into<String>,
        rules: Vec<String>,
        workspace: impl AsRef<Path>,
        history: Vec<Message>,
    ) -> Self {
        let (prompt, history) = into_history_message(history);
        let workspace = workspace.as_ref();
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
            workspace: workspace.as_posix_path(),
            history,
            prompt,
            visible_image_ids: HashSet::new(),
        };
        *ctx.history
            .first_mut()
            .expect("agent context always starts with a system message") =
            Message::system(ctx.render_system());
        ctx
    }

    pub fn add_user_message(&mut self, message: Message) -> Result<()> {
        if !matches!(message, Message::User { .. }) {
            bail!("add_user_message only accepts Message::User");
        }
        self.set_prompt(message);
        Ok(())
    }

    pub fn add_tool_message(&mut self, msg: Message) {
        self.set_prompt(msg);
    }

    pub fn push_message(&mut self, message: Message) {
        self.promote_prompt();
        self.history.push(message);
    }

    pub fn reset_history(&mut self, new: Option<Vec<Message>>) {
        match new {
            None => {
                self.history = vec![Message::system(self.render_system())];
                self.prompt = None;
            }
            Some(history) => {
                let (prompt, history) = into_history_message(history);
                self.history = history;
                self.prompt = prompt;
                *self
                    .history
                    .first_mut()
                    .expect("agent context always starts with a system message") =
                    Message::system(self.render_system());
            }
        }
        self.visible_image_ids.clear();
    }

    pub fn reveal_images(&mut self, image_ids: Vec<String>) -> Result<RevealImagesResult> {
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

    pub fn build_completion_input(&mut self) -> CompletionInput {
        // *self.history.first_mut() = Message::system(self.render_system());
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

    fn set_prompt(&mut self, message: Message) {
        self.promote_prompt();
        self.prompt = Some(message);
    }

    fn promote_prompt(&mut self) {
        if let Some(prompt) = self.prompt.take() {
            self.history.push(prompt);
        }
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
            self.workspace,
            shell_command_runtime_description()
        ));
        parts.join("\n\n")
    }
}

fn into_history_message(mut history: Vec<Message>) -> (Option<Message>, Vec<Message>) {
    let mut prompt = None;
    let mut full_history = vec![Message::system(String::new())];
    // 先取出最后的消息
    match history.pop() {
        None => return (prompt, full_history),
        Some(last) => {
            if let Message::User { .. } = &last {
                prompt = Some(last);
            } else {
                history.push(last);
            }
        }
    }
    for message in history {
        full_history.push(message);
    }
    (prompt, full_history)
}

fn collect_image_ids(content: &[UserContent], ids: &mut HashSet<String>) {
    for part in content.iter() {
        if let UserContent::Text(Text { text, .. }) = part {
            if let Some(meta) = parse_image_attachment_meta(text) {
                ids.insert(meta.image_id);
            }
        }
    }
}

fn project_history_images(
    history: &[Message],
    visible_image_ids: &HashSet<String>,
) -> Vec<Message> {
    let messages = history
        .iter()
        .map(|message| match message {
            Message::User { content } => Message::User {
                content: project_user_images(content, visible_image_ids),
            },
            _ => message.clone(),
        })
        .collect::<Vec<_>>();
    if messages.is_empty() {
        vec![Message::system(String::new())]
    } else {
        messages
    }
}

fn project_user_images(
    content: &[UserContent],
    visible_image_ids: &HashSet<String>,
) -> Vec<UserContent> {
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
    if projected.is_empty() {
        vec![UserContent::text("")]
    } else {
        projected
    }
}

fn flush_pending_image_meta(
    projected: &mut Vec<UserContent>,
    pending_meta: &mut Option<ImageAttachmentMeta>,
) {
    if let Some(meta) = pending_meta.take() {
        projected.push(UserContent::text(render_image_attachment_meta(&meta)));
    }
}

fn shell_command_runtime_description() -> &'static str {
    if cfg!(windows) {
        "PowerShell on Windows; use PowerShell syntax"
    } else {
        "bash -lc on Unix-like systems; use Bash syntax"
    }
}

#[cfg(test)]
pub fn message_text(message: &Message) -> String {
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
        IMAGE_PLACEHOLDER_PREFIX, normalize_image_content, parse_image_attachment_meta,
    };
    use rig_core::message::{
        AdditionalParams, DocumentSourceKind, Image, ImageDetail, ImageMediaType, Reasoning,
        ToolCall, ToolFunction,
    };

    fn image_message() -> Message {
        Message::User {
            content: normalize_image_content(vec![
                UserContent::text("look"),
                UserContent::Image(Image {
                    data: DocumentSourceKind::Base64("abc".to_string()),
                    media_type: Some(ImageMediaType::PNG),
                    detail: Some(ImageDetail::Auto),
                    additional_params: None,
                }),
            ]),
        }
    }

    fn first_user_content(input: &CompletionInput) -> &[UserContent] {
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

    fn replayable_assistant_message() -> Message {
        Message::Assistant {
            id: Some("msg_123".into()),
            content: vec![
                AssistantContent::Reasoning(
                    Reasoning::summaries(vec!["summary".into()]).with_id("rs_123".into()),
                ),
                AssistantContent::Text(Text {
                    text: "Hello".into(),
                    additional_params: AdditionalParams::try_from_value(serde_json::json!({
                        "citations": [{"type": "char_location", "start_char_index": 0}]
                    }))
                    .unwrap(),
                }),
                AssistantContent::ToolCall(
                    ToolCall::from_dual_wire(
                        "fc_123",
                        "call_123",
                        ToolFunction::new("lookup".into(), serde_json::json!({"q": "rig"})),
                    )
                    .with_additional_params(Some(serde_json::json!({"provider": "responses"}))),
                ),
            ],
        }
    }

    #[test]
    fn completion_input_preserves_assistant_history_exactly() {
        let assistant = replayable_assistant_message();
        let mut ctx = AgentContext::new(
            "sys",
            "id",
            vec![],
            "D:/workspace",
            vec![assistant.clone(), Message::user("continue")],
        );

        let input = ctx.build_completion_input();
        assert_eq!(&input.prompt, &Message::user("continue"));
        assert_eq!(input.history.iter().nth(1), Some(&assistant));
    }

    #[test]
    fn session_log_is_rendered_only_after_set() {
        let mut ctx = AgentContext::new("sys", "id", vec![], "D:/workspace", Vec::new());
        let without_log = ctx.build_completion_input();
        let system = message_text(without_log.history.first().unwrap());
        assert!(!system.contains("Session log:"));

        let with_log = ctx.build_completion_input();
        let system = message_text(with_log.history.first().unwrap());
        assert!(system.contains("Session log:"));
        assert!(system.contains("conversation_jsonl"));
    }

    #[test]
    fn runtime_block_includes_system_info_and_workspace() {
        let mut ctx = AgentContext::new("sys", "id", vec![], "D:/workspace", Vec::new());
        let request = ctx.build_completion_input();
        let system = message_text(request.history.first().unwrap());
        assert!(system.contains("Runtime:"));
        assert!(system.contains("workspace: D:/workspace"));
        assert!(system.contains("shell_command:"));
    }

    #[test]
    fn reset_history_rebuilds_the_rendered_system_prompt() {
        let mut ctx = AgentContext::new(
            "authoritative system",
            "identity",
            vec!["rule".to_string()],
            "D:/workspace",
            Vec::new(),
        );

        ctx.reset_history(Some(vec![
            Message::system("stale system prompt"),
            Message::user("checkpoint"),
        ]));
        let input = ctx.build_completion_input();
        let system = message_text(input.history.first().unwrap());

        assert!(system.contains("authoritative system"));
        assert!(system.contains("Identity:\nidentity"));
        assert!(system.contains("Rules:\n- rule"));
        assert!(!system.contains("stale system prompt"));
        assert_eq!(message_text(&input.prompt), "checkpoint");
    }

    #[test]
    fn current_prompt_image_stays_visible() {
        let mut ctx = AgentContext::new("sys", "id", vec![], "D:/workspace", Vec::new());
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
        let mut ctx = AgentContext::new("sys", "id", vec![], "D:/workspace", Vec::new());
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
        let mut ctx = AgentContext::new("sys", "id", vec![], "D:/workspace", Vec::new());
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
