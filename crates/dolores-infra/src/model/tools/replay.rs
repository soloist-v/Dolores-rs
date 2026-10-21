//! A boundary affects only future model input; the original log stays intact.
use crate::database::model::ConversationData;
use crate::model::RigCompletionModel;
use rig_core::message::{AssistantContent, Message};

/// Opaque items may be replayed only to the endpoint that produced them.
/// API/provider/model and tool-context compatibility within an endpoint is
/// additionally checked by Rig's replay compiler using the stored Origin.
pub fn for_endpoint(rows: &mut [ConversationData], target: &RigCompletionModel) {
    for row in rows {
        let endpoint = row
            .ext_data
            .as_ref()
            .and_then(|data| data.pointer("/protocol/endpoint"))
            .and_then(serde_json::Value::as_str);
        if endpoint.is_some_and(|endpoint| {
            endpoint.trim_end_matches('/') != target.base_url.trim_end_matches('/')
        }) {
            project_message(&mut row.message);
        }
    }
}

pub fn project_message(message: &mut Message) {
    if let Message::Assistant(assistant) = message {
        assistant.origin = None;
        assistant.content = assistant
            .content
            .iter()
            .filter_map(|block| match block {
                AssistantContent::Opaque(_) => None,
                _ => Some(block.canonical()),
            })
            .collect();
    }
}
