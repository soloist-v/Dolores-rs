use super::*;

pub(super) fn tool_call_status(result: Option<&ConversationData>) -> &'static str {
    match result {
        None => "pending",
        Some(row)
            if row
                .ext_data
                .as_ref()
                .and_then(|metadata| metadata.pointer("/tool_execution/ok"))
                .and_then(Value::as_bool)
                == Some(false) =>
        {
            "error"
        }
        Some(_) => "completed",
    }
}

pub(super) fn collect_tool_call_queries(
    rows: &[ConversationData],
) -> Vec<(i64, String, i64, String)> {
    rows.iter()
        .flat_map(|row| {
            let Message::Assistant(rig_core::message::AssistantMessage { content, .. }) =
                &row.message
            else {
                return Vec::new();
            };
            content
                .iter()
                .filter_map(|piece| match piece {
                    AssistantContent::ToolCall(call) => {
                        Some((row.id, call.id.to_string(), row.epoch, row.run_id.clone()))
                    }
                    _ => None,
                })
                .collect()
        })
        .collect()
}

pub(super) async fn load_tool_results_for_rows(
    service: &CoreService,
    session_id: &str,
    rows: &[ConversationData],
) -> anyhow::Result<ToolResultMap> {
    service
        .get_tool_call_results(session_id, &collect_tool_call_queries(rows))
        .await
}

pub(super) fn project_conversation_rows(
    rows: &[ConversationData],
    session_id: &str,
    tool_results: &ToolResultMap,
) -> Vec<SidecarChatItem> {
    rows.iter()
        .flat_map(|item| {
            let mut expanded = split_conversation_to_chat_items(item, tool_results);
            for chat_item in &mut expanded {
                chat_item.session_id = session_id.to_string();
            }
            expanded
        })
        .collect()
}

pub(super) fn split_conversation_to_chat_items(
    item: &ConversationData,
    tool_results: &ToolResultMap,
) -> Vec<SidecarChatItem> {
    let ts = item.ts.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let status = if item.is_final_response {
        "completed"
    } else {
        "ready"
    }
    .to_string();
    let metadata = presentation_metadata(item);

    let Message::Assistant(rig_core::message::AssistantMessage { content, .. }) = &item.message
    else {
        // Drop user messages that exist purely to carry a `ToolResult`
        // payload back to the model — there is nothing useful for the
        // human reader here, and rendering them as a user bubble just
        // dumps raw `[tool result ...]` text into the timeline. System
        // messages are kept as before so anything they carry (e.g.
        // recovery markers) still surfaces.
        if matches!(item.message_type, MessageType::User)
            && message_is_only_tool_results(&item.message)
        {
            return Vec::new();
        }
        let (kind, role) = match item.message_type {
            MessageType::System => ("system", Some("system".to_string())),
            MessageType::User => ("user", Some("user".to_string())),
            MessageType::Assistant => ("assistant", Some("assistant".to_string())),
        };
        return vec![SidecarChatItem {
            id: item.id,
            session_id: String::new(),
            item_seq: item.id,
            ts,
            kind: kind.to_string(),
            role,
            content: render_message_text(&item.message),
            reasoning: extract_reasoning_text(&item.message),
            status: status.clone(),
            tool_call_id: None,
            tool_call_db_id: None,
            metadata: metadata.clone(),
        }];
    };

    let text_segment = render_assistant_text_for_chat(content);
    let reasoning = extract_reasoning_text(&item.message);
    let has_visible_text = text_segment
        .as_deref()
        .map(|value| !value.trim().is_empty())
        .unwrap_or(false)
        || reasoning
            .as_deref()
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false);

    let mut out: Vec<SidecarChatItem> = Vec::new();
    if has_visible_text {
        out.push(SidecarChatItem {
            id: item.id,
            session_id: String::new(),
            item_seq: item.id,
            ts: ts.clone(),
            kind: "assistant".to_string(),
            role: Some("assistant".to_string()),
            content: text_segment.unwrap_or_default(),
            reasoning,
            status: status.clone(),
            tool_call_id: None,
            tool_call_db_id: None,
            metadata: metadata.clone(),
        });
    }

    // Append a `tool` card per ToolCall in the order they appear in the
    // assistant message. `tool_call_db_id` points back at the parent
    // assistant row so `load_tool_call` can re-hydrate the details.
    let mut tool_index: i64 = 0;
    for piece in content.iter() {
        if let AssistantContent::ToolCall(call) = piece {
            let label = tool_call_label(call);
            out.push(SidecarChatItem {
                id: item.id,
                session_id: String::new(),
                // 1000 tool-call slots per parent is well above the
                // maximum the model produces in practice and keeps the
                // sort stable within the parent message.
                item_seq: item.id.saturating_mul(1_000).saturating_add(tool_index),
                ts: ts.clone(),
                kind: "tool".to_string(),
                role: Some("tool".to_string()),
                content: label,
                reasoning: None,
                status: tool_call_status(tool_results.get(&(item.id, call.id.to_string())))
                    .to_string(),
                tool_call_id: Some(call.id.to_string()),
                tool_call_db_id: Some(item.id),
                metadata: metadata.clone(),
            });
            tool_index += 1;
        }
    }

    if out.is_empty() {
        // Edge case: an assistant message with only Image / non-text
        // content we don't surface yet. Fall back to a single assistant
        // row so the renderer still shows *something*.
        out.push(SidecarChatItem {
            id: item.id,
            session_id: String::new(),
            item_seq: item.id,
            ts,
            kind: "assistant".to_string(),
            role: Some("assistant".to_string()),
            content: render_message_text(&item.message),
            reasoning: extract_reasoning_text(&item.message),
            status,
            tool_call_id: None,
            tool_call_db_id: None,
            metadata,
        });
    }

    out
}

/// Render the assistant Text content (without ToolCall or Reasoning) so
/// the assistant "speech" doesn't leak reasoning or tool-call bookkeeping
/// into the bubble. Reasoning text is surfaced separately through
/// `extract_reasoning_text` / `SidecarChatItem::reasoning`.
pub(super) fn render_assistant_text_for_chat(content: &[AssistantContent]) -> Option<String> {
    let joined = content
        .iter()
        .filter_map(|piece| match piece {
            AssistantContent::Text(text) => {
                let value = text.text.clone();
                if value.trim().is_empty() {
                    None
                } else {
                    Some(value)
                }
            }
            // Reasoning belongs in its own field; surfacing it here
            // would duplicate the chain-of-thought into the visible
            // reply bubble.
            AssistantContent::Reasoning(_)
            | AssistantContent::ToolCall(_)
            | AssistantContent::Image(_) => None,
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    if joined.trim().is_empty() {
        None
    } else {
        Some(joined)
    }
}

/// Short human-readable label for a tool call (used as the collapsed
/// summary line on the tool card).
pub(super) fn tool_call_label(call: &rig_core::message::ToolCall) -> String {
    let name = call.function.name.trim();
    if name.is_empty() {
        format!(
            "[tool call] {}",
            truncate_chars(
                &Value::Object(call.function.arguments.clone()).to_string(),
                120
            )
        )
    } else {
        format!("[tool call] {name}")
    }
}

/// Render an assistant `Message` to the textual reply shown in chat,
/// excluding any thinking / reasoning parts (those are surfaced separately
/// via `extract_reasoning_text`). Only `Text` content contributes to the
/// visible reply.
pub(super) fn render_message_text(message: &Message) -> String {
    match message {
        Message::System { content } => content.clone(),
        Message::User { content } => content
            .iter()
            .filter_map(render_user_content_text)
            .filter(|text| !text.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        Message::Assistant(rig_core::message::AssistantMessage { content, .. }) => content
            .iter()
            .filter(|piece| !matches!(piece, AssistantContent::Reasoning(_)))
            .filter_map(render_assistant_content_text)
            .filter(|text| !text.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

/// Extract the thinking / reasoning text from an assistant `Message`, if
/// any. Concatenates every `AssistantContent::Reasoning` segment with a
/// single newline so multi-segment thinking blocks flow together. Returns
/// `None` when there is no reasoning content (so the UI can omit the
/// collapsible "thinking" block entirely instead of rendering an empty one).
pub(super) fn extract_reasoning_text(message: &Message) -> Option<String> {
    let Message::Assistant(rig_core::message::AssistantMessage { content, .. }) = message else {
        return None;
    };
    let mut combined = String::new();
    for piece in content.iter() {
        if let AssistantContent::Reasoning(reasoning) = piece {
            let text = reasoning.text.clone();
            if text.trim().is_empty() {
                continue;
            }
            if !combined.is_empty() {
                combined.push('\n');
            }
            combined.push_str(&text);
        }
    }
    if combined.trim().is_empty() {
        None
    } else {
        Some(combined)
    }
}

/// True when the message is a `Message::User` whose every `UserContent`
/// is a `ToolResult` (i.e. it exists only to deliver tool output back to
/// the model). We hide these from the timeline because they are pure
/// internal bookkeeping with no value to the human reader.
pub(super) fn message_is_only_tool_results(message: &Message) -> bool {
    let Message::User { content, .. } = message else {
        return false;
    };
    let mut saw_any = false;
    for piece in content.iter() {
        saw_any = true;
        if !matches!(piece, UserContent::ToolResult(_)) {
            return false;
        }
    }
    saw_any
}

/// Render a single `UserContent` to a display string. `ToolResult`
/// payloads are intentionally suppressed — they are the agent's internal
/// tool echoes (the model's response to a tool call) and showing them as
/// raw `[tool result ...] ...` blocks inside a user bubble is just noise
/// for the human reader. The actual tool output is reachable through the
/// tool card's inspector, so dropping it here is purely a UI cleanup.
pub(super) fn render_user_content_text(content: &UserContent) -> Option<String> {
    match content {
        UserContent::Text(text) => Some(text.text.clone()),
        UserContent::ToolResult(_) => None,
        UserContent::Image(_) => Some("[image]".to_string()),
        UserContent::Audio(_) => Some("[audio]".to_string()),
        UserContent::Video(_) => Some("[video]".to_string()),
        UserContent::Document(_) => Some("[document]".to_string()),
    }
}

pub(super) fn render_assistant_content_text(content: &AssistantContent) -> Option<String> {
    match content {
        AssistantContent::Text(text) => Some(text.text.clone()),
        AssistantContent::Reasoning(reasoning) => Some(reasoning.text.clone()),
        AssistantContent::ToolCall(call) => Some(format!(
            "[tool call {name}({args})]",
            name = call.function.name,
            args = Value::Object(call.function.arguments.clone())
        )),
        AssistantContent::Image(_) => Some("[image]".to_string()),
        _ => None,
    }
}

pub(super) fn extract_tool_call_for_db_id(
    item: &ConversationData,
    tool_call_db_id: i64,
    tool_call_id: Option<&str>,
) -> Option<SidecarToolCall> {
    let Message::Assistant(rig_core::message::AssistantMessage { content, .. }) = &item.message
    else {
        return None;
    };
    // When the renderer supplies a `tool_call_id` (the call's stable id
    // assigned by the model), match that exact ToolCall so parallel
    // tool calls in the same assistant message don't collide. Without
    // it we fall back to the first ToolCall in the message, which keeps
    // the legacy single-call behaviour working.
    let matched = tool_call_id
        .and_then(|needle| {
            content.iter().find_map(|c| match c {
                AssistantContent::ToolCall(call) if call.id.wire().as_ref() == needle => Some(call),
                _ => None,
            })
        })
        .or_else(|| {
            content.iter().find_map(|c| match c {
                AssistantContent::ToolCall(call) => Some(call),
                _ => None,
            })
        })?;
    build_sidecar_tool_call(item, tool_call_db_id, matched, None)
}

pub(super) fn append_tool_result_content(out: &mut String, content: &[ToolResultContent]) {
    for piece in content.iter() {
        match piece {
            ToolResultContent::Text(text) => {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&text.text);
            }
            ToolResultContent::Image(_) => {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str("[image]");
            }
            ToolResultContent::Json { value } => {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(
                    &serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string()),
                );
            }
        }
    }
}

/// Final assembly for the renderer's tool-call DTO once we've located
/// the matching `ToolCall` and (optionally) hydrated its result text.
///
/// Pulled out of `extract_tool_call_for_db_id` so the helper path can
/// reuse it with a `result_text` already hydrated from the database.
pub(super) fn build_sidecar_tool_call(
    item: &ConversationData,
    tool_call_db_id: i64,
    call: &ToolCall,
    result_text: Option<String>,
) -> Option<SidecarToolCall> {
    let args = Value::Object(call.function.arguments.clone());
    Some(SidecarToolCall {
        id: tool_call_db_id,
        session_id: String::new(),
        run_id: String::new(),
        item_id: item.id,
        tool_call_id: call.id.to_string(),
        turn: Some(item.epoch),
        tool_name: call.function.name.to_string(),
        args,
        metadata: presentation_metadata(item),
        result_text,
        status: "pending".to_string(),
        started_at: item.ts.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        finished_at: None,
    })
}

pub(super) async fn preview_messages(
    service: &CoreService,
    session_id: &str,
    limit: usize,
) -> anyhow::Result<Vec<SidecarChatItem>> {
    let resp = service.query_latest_conversation(session_id, limit).await?;
    let tool_results = load_tool_results_for_rows(service, session_id, &resp.items).await?;
    let mut items = project_conversation_rows(&resp.items, session_id, &tool_results);
    // Reverse so the caller can walk newest-first.
    items.reverse();
    Ok(items)
}

pub(super) fn fallback_session_title(session: &SessionData) -> String {
    if !session.name.trim().is_empty() && session.name != "New session" {
        return session.name.clone();
    }
    truncate_chars(&session.name, 64)
}

pub(super) fn truncate_chars(value: &str, max_chars: usize) -> String {
    value.chars().take(max_chars).collect()
}

/// Protocol records are durable model history, never renderer metadata.
fn presentation_metadata(item: &ConversationData) -> Value {
    let mut metadata = Value::Object(
        item.ext_data
            .as_ref()
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default(),
    );
    if let Some(object) = metadata.as_object_mut() {
        object.remove("protocol");
    }
    if let Message::Assistant(message) = &item.message {
        let mut sources = Vec::new();
        for block in &message.content {
            if let AssistantContent::Text(text) = block {
                for citation in text.citations() {
                    for source in &citation.sources {
                        if let rig_core::message::SourceLocation::Url { url } = &source.location {
                            if url::Url::parse(url)
                                .is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
                            {
                                let value = json!({"url":url,"title":source.title.as_deref().unwrap_or(url),"span":citation.span});
                                if !sources.contains(&value) {
                                    sources.push(value);
                                }
                            }
                        }
                    }
                }
            }
        }
        if !sources.is_empty() {
            metadata["citations"] = json!(sources);
        }
    }
    metadata
}

#[cfg(test)]
mod runtime_projection_tests {
    use super::*;
    use rig_core::message::{AssistantMessage, Citation, Source, SourceLocation, Text};

    #[test]
    fn citations_are_projected_without_exposing_protocol_records() {
        let text = Text::new("Rust source").with_citations([
            Citation::new([Source::new(SourceLocation::Url {
                url: "https://www.rust-lang.org/".into(),
            })]),
            Citation::new([Source::new(SourceLocation::Url {
                url: "javascript:alert(1)".into(),
            })]),
        ]);
        let row = ConversationData::from_message(
            chrono::Utc::now(),
            0,
            "run-1",
            Message::Assistant(AssistantMessage::new(vec![AssistantContent::Text(text)])),
            None,
            true,
            Some(json!({"protocol":{"opaque":"private-protocol-record"},"tool_icons":{}})),
        );
        let projected = presentation_metadata(&row);
        assert!(projected.get("protocol").is_none());
        assert!(projected.get("tool_icons").is_some());
        assert_eq!(projected["citations"].as_array().unwrap().len(), 1);
        assert_eq!(
            projected["citations"][0]["url"],
            "https://www.rust-lang.org/"
        );
        assert!(row.ext_data.unwrap().get("protocol").is_some());
    }
}
