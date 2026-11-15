use super::*;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarChatItem {
    pub id: i64,
    pub session_id: String,
    /// Ordered content position within this conversation record.
    pub part_index: i64,
    pub ts: String,
    /// "system" | "user" | "assistant"
    pub kind: String,
    pub role: Option<String>,
    pub content: String,
    /// Thinking / reasoning at this position in the ordered response.
    /// Rendered as a collapsible "thinking" block in the UI so
    /// it doesn't get concatenated into the visible reply.
    pub reasoning: Option<String>,
    /// "pending" | "completed" | "error" | ...
    pub status: String,
    pub tool_call_id: Option<String>,
    pub tool_call_db_id: Option<i64>,
    pub metadata: Value,
    pub tool_presentation:
        Option<dolores_infra::storage::conversation::snapshots::ToolPresentation>,
}

/// Minimal tool-call projection. `ToolCall` records no longer live in
/// their own table — they are part of `ConversationData::message`'s
/// `AssistantContent::ToolCall` variant. This DTO is the renderer's
/// "I have a tool call I want to display" shape; we hydrate it by
/// locating the assistant message and extracting the matching
/// `ToolCall` from `message_json`. For now we keep the table empty
/// and hydrate from the conversation log on demand.
#[derive(Debug, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SidecarToolCall {
    pub actual_executions: Vec<dolores_infra::database::model::ToolInvocationData>,
    pub id: i64,
    pub session_id: String,
    pub run_id: String,
    pub item_id: i64,
    pub tool_call_id: String,
    pub turn: Option<i64>,
    pub tool_name: String,
    pub args: Value,
    pub metadata: Value,
    pub result_text: Option<String>,
    pub status: String,
    pub started_at: String,
    pub finished_at: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarStreamPreview {
    /// Canonical timeline must reach this watermark before an old preview is removed.
    pub source: dolores_infra::storage::conversation::reader::ConversationWatermark,
    pub reset: bool,
    pub session_id: String,
    pub parts: Vec<SidecarStreamPart>,
    /// Opaque cursor bound to the database generation and model Work.
    pub cursor: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarConversationView {
    pub snapshot: dolores_infra::storage::conversation::reader::ConversationSnapshot,
    /// Omitted content when the caller already has this durable revision.
    pub timeline: Option<SidecarTimelinePage>,
    pub preview: SidecarStreamPreview,
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", content = "text", rename_all = "snake_case")]
pub enum SidecarStreamPart {
    Text(String),
    Reasoning(String),
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarChatPage {
    pub items: Vec<SidecarChatItem>,
    pub total: i64,
    pub page: i64,
    pub page_size: i64,
    pub has_more: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarTimelinePage {
    pub run: Option<dolores_infra::storage::conversation::run::ConversationRun>,
    pub snapshot: dolores_infra::storage::conversation::reader::ConversationSnapshot,
    pub items: Vec<SidecarChatItem>,
    pub older_cursor: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarTimelineEntry {
    pub run: Option<dolores_infra::storage::conversation::run::ConversationRun>,
    pub snapshot: dolores_infra::storage::conversation::reader::ConversationSnapshot,
    pub conversation_id: i64,
    pub items: Vec<SidecarChatItem>,
}

impl From<&ConversationData> for SidecarChatItem {
    /// Returns the first item of the split expansion. Use
    /// `split_conversation_to_chat_items` directly when you need every
    /// tool call on its own row.
    fn from(item: &ConversationData) -> Self {
        split_conversation_to_chat_items(item, &ToolResultMap::new())
            .into_iter()
            .next()
            .unwrap_or_else(|| SidecarChatItem {
                tool_presentation: None,
                id: item.id,
                session_id: String::new(),
                part_index: 0,
                ts: item.ts.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                kind: "assistant".to_string(),
                role: Some("assistant".to_string()),
                content: String::new(),
                reasoning: None,
                status: "ready".to_string(),
                tool_call_id: None,
                tool_call_db_id: None,
                metadata: item
                    .ext_data
                    .clone()
                    .unwrap_or_else(|| serde_json::Value::Object(Default::default())),
            })
    }
}
