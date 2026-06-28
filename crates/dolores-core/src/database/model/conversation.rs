use chrono::{DateTime, Utc};
use rig_core::completion::Message;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ConversationRecord {
    pub id: usize,
    pub ts: DateTime<Utc>,
    pub message: Message,
    pub message_type: MessageType,
    pub user_content_type: Option<UserContentType>,
    pub assistant_content_type: Option<AssistantContentType>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub enum MessageType {
    System,
    User,
    Assistant,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub enum UserContentType {
    /// Plain text user content.
    Text,
    /// Result of a tool call returned as user-visible context to the model.
    ToolResult,
    /// Image content.
    Image,
    /// Audio content.
    Audio,
    /// Video content.
    Video,
    /// Document content.
    Document,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub enum AssistantContentType {
    /// Plain assistant text.
    Text,
    /// Tool call requested by the assistant.
    ToolCall,
    /// Structured reasoning emitted by the assistant.
    Reasoning,
    /// Image content emitted by the assistant.
    Image,
}
