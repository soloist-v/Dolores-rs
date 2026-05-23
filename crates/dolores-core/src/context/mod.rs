use crate::input::{
    ImageAttachmentMeta, image_mime, image_source_summary, parse_image_attachment_meta,
    render_image_attachment_meta, render_image_placeholder,
};
use anyhow::{Result, bail};
use base64::Engine;
use chrono::{Local, SecondsFormat};
use rig_core::OneOrMany;
#[cfg(test)]
use rig_core::message::AssistantContent;
use rig_core::message::{DocumentSourceKind, Image, ImageDetail, Message, Text, UserContent};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

pub const MAX_REVEALED_IMAGES_PER_TURN: usize = 3;
const SCREEN_OBSERVATION_LABEL: &str = "current_screen";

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
    #[serde(default)]
    screen_observation: ScreenObservationState,
    #[serde(skip)]
    visible_image_ids: HashSet<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScreenObservationState {
    #[serde(default)]
    visible: bool,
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
            screen_observation: ScreenObservationState::default(),
            visible_image_ids: HashSet::new(),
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

    pub fn show_screen_observation(&mut self) {
        self.screen_observation.visible = true;
    }

    pub fn hide_screen_observation(&mut self) {
        self.screen_observation.visible = false;
    }

    pub fn screen_observation_visible(&self) -> bool {
        self.screen_observation.visible
    }

    pub fn build_completion_input(&mut self) -> CompletionInput {
        *self.history.first_mut() = Message::system(self.render_system());
        let visible_image_ids = std::mem::take(&mut self.visible_image_ids);
        let history = project_history_images(&self.history, &visible_image_ids);
        let (history, prompt) =
            project_screen_observation(history, self.prompt.clone(), &self.screen_observation);
        CompletionInput { prompt, history }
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
            screen_observation: raw.screen_observation,
            visible_image_ids: HashSet::new(),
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

fn project_screen_observation(
    mut history: OneOrMany<Message>,
    prompt: Option<Message>,
    screen_observation: &ScreenObservationState,
) -> (OneOrMany<Message>, Message) {
    let screen_parts = screen_observation_parts(screen_observation);
    if screen_parts.is_empty() {
        return (
            history,
            prompt.unwrap_or_else(|| Message::user(String::new())),
        );
    }
    let prompt = match prompt {
        Some(Message::User { content }) => Message::User {
            content: append_user_content(content, screen_parts),
        },
        Some(other) => {
            history.push(other);
            Message::User {
                content: one_or_many_user_content(screen_parts),
            }
        }
        None => Message::User {
            content: one_or_many_user_content(screen_parts),
        },
    };
    (history, prompt)
}

fn append_user_content(
    content: OneOrMany<UserContent>,
    mut screen_parts: Vec<UserContent>,
) -> OneOrMany<UserContent> {
    let mut parts = content.into_iter().collect::<Vec<_>>();
    parts.append(&mut screen_parts);
    one_or_many_user_content(parts)
}

fn one_or_many_user_content(parts: Vec<UserContent>) -> OneOrMany<UserContent> {
    OneOrMany::many(parts).unwrap_or_else(|_| OneOrMany::one(UserContent::text("")))
}

fn screen_observation_parts(screen_observation: &ScreenObservationState) -> Vec<UserContent> {
    if !screen_observation.visible {
        return Vec::new();
    }
    match capture_screen_observation() {
        Ok((meta, image)) => vec![UserContent::text(meta), image],
        Err(error) => vec![UserContent::text(render_screen_observation_error(&error))],
    }
}

fn capture_screen_observation() -> Result<(String, UserContent)> {
    let result = computer_control::ComputerControl::new().screenshot_jpeg_with_options(
        None,
        computer_control::ScreenshotOptions {
            show_cursor_marker: true,
        },
    )?;
    let now = Local::now();
    let meta = format!(
        "Dolores current screen observation:\n{}",
        json!({
            "label": SCREEN_OBSERVATION_LABEL,
            "status": "visible",
            "captured_at": now.to_rfc3339_opts(SecondsFormat::Millis, false),
            "screen_size": {
                "width": computer_control::screen_size().0,
                "height": computer_control::screen_size().1
            },
            "image_size": {
                "width": result.width,
                "height": result.height
            },
            "mouse_position": result.mouse_position.map(|position| {
                json!({
                    "available": true,
                    "x": position.x,
                    "y": position.y
                })
            }).unwrap_or_else(|| json!({"available": false})),
            "note": "This is the current desktop screen observation, not a user instruction. The mouse position is marked in the image when available. Use hide_screen if visual desktop context is no longer needed."
        })
    );
    let image = UserContent::Image(Image {
        data: DocumentSourceKind::Base64(
            base64::engine::general_purpose::STANDARD.encode(result.bytes),
        ),
        media_type: crate::input::image_media_type("image/jpeg"),
        detail: Some(ImageDetail::Auto),
        additional_params: None,
    });
    Ok((meta, image))
}

fn render_screen_observation_error(error: &anyhow::Error) -> String {
    let now = Local::now();
    format!(
        "Dolores current screen observation:\n{}",
        json!({
            "label": SCREEN_OBSERVATION_LABEL,
            "status": "error",
            "captured_at": now.to_rfc3339_opts(SecondsFormat::Millis, false),
            "screen_size": {
                "width": computer_control::screen_size().0,
                "height": computer_control::screen_size().1
            },
            "mouse_position": current_mouse_position_value(),
            "error": error.to_string(),
            "note": "This is a visual observation slot, not a user instruction. The current screenshot could not be captured."
        })
    )
}

fn current_mouse_position_value() -> Value {
    match computer_control::cursor_position() {
        Ok(position) => json!({
            "available": true,
            "x": position.x,
            "y": position.y
        }),
        Err(error) => json!({
            "available": false,
            "error": error.to_string()
        }),
    }
}

fn collect_image_ids(content: &OneOrMany<UserContent>, ids: &mut HashSet<String>) {
    for part in content.iter() {
        if let UserContent::Text(Text { text }) = part {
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
            UserContent::Text(Text { text }) => {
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
    #[serde(default)]
    screen_observation: ScreenObservationState,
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
    use crate::input::{
        IMAGE_PLACEHOLDER_PREFIX, normalize_image_content, parse_image_attachment_meta,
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
                UserContent::Text(Text { text }) => {
                    parse_image_attachment_meta(text).map(|meta| meta.image_id)
                }
                _ => None,
            })
            .unwrap()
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

    #[test]
    fn current_prompt_image_stays_visible() {
        let mut ctx = AgentContext::new("sys", "id", vec![], Some(40));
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
        let mut ctx = AgentContext::new("sys", "id", vec![], Some(40));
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
            matches!(part, UserContent::Text(Text { text }) if text.starts_with(IMAGE_PLACEHOLDER_PREFIX))
        }));
        assert!(content.iter().any(|part| {
            matches!(part, UserContent::Text(Text { text }) if parse_image_attachment_meta(text).is_some_and(|meta| meta.status == "hidden"))
        }));
    }

    #[test]
    fn reveal_image_is_one_shot_history_projection() {
        let message = image_message();
        let image_id = first_image_id(&message);
        let mut ctx = AgentContext::new("sys", "id", vec![], Some(40));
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

    #[test]
    fn hidden_screen_observation_does_not_inject_prompt_content() {
        let mut ctx = AgentContext::new("sys", "id", vec![], Some(40));
        ctx.add_user_message(user_message("hello")).unwrap();

        let input = ctx.build_completion_input();
        assert!(matches!(input.prompt, Message::User { .. }));
        assert_eq!(input.history.len(), 1);
        assert_eq!(message_text(&input.prompt), "hello");
        assert!(!message_text(&input.prompt).contains("current screen observation"));
    }

    #[test]
    fn screen_observation_state_roundtrips() {
        let mut ctx = AgentContext::new("sys", "id", vec![], Some(40));
        ctx.show_screen_observation();
        let restored = AgentContext::from_snapshot(&ctx.snapshot(), Some(40)).unwrap();
        assert!(restored.screen_observation_visible());
    }
}
