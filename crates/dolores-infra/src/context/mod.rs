//! Stateless construction of initial Journal instructions.
use crate::utils::AsPosixPath;
use std::path::Path;

pub fn render_system(system: &str, identity: &str, rules: &[String], workspace: &Path) -> String {
    let mut parts = vec![system.trim().to_string()];
    if !identity.trim().is_empty() {
        parts.push(format!("Identity:\n{}", identity.trim()));
    }
    let rules = rules
        .iter()
        .map(|r| r.trim())
        .filter(|r| !r.is_empty())
        .map(|r| format!("- {r}"))
        .collect::<Vec<_>>();
    if !rules.is_empty() {
        parts.push(format!("Rules:\n{}", rules.join("\n")));
    }
    parts.push(format!("Runtime:\n- os: {}\n- arch: {}\n- workspace: {}\n- execute_script: default interpreter=brush (embedded Bash-compatible syntax); lua is embedded; python, powershell, javascript and typescript use the selected default managed environment. External commands depend on the host.", std::env::consts::OS, std::env::consts::ARCH, workspace.as_posix_path()));
    parts.join("\n\n")
}
#[cfg(test)]
use rig_core::message::{AssistantContent, Message, Text, UserContent};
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
        Message::Assistant(rig_core::message::AssistantMessage { content, .. }) => content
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
        AssistantContent::Reasoning(reasoning) => reasoning.text.clone(),
        AssistantContent::ToolCall(tool_call) => {
            serde_json::to_string(tool_call).unwrap_or_else(|_| "[tool_call]".into())
        }
        AssistantContent::Image(_) => "[image]".to_string(),
        _ => "[provider item]".to_string(),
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
