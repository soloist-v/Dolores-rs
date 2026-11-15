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

pub(super) fn collect_tool_call_queries(rows: &[ConversationData]) -> Vec<(i64, usize)> {
    rows.iter()
        .flat_map(|row| {
            let Message::Assistant(rig_core::message::AssistantMessage { content, .. }) =
                &row.message
            else {
                return Vec::new();
            };
            content
                .iter()
                .enumerate()
                .filter_map(|(index, piece)| match piece {
                    AssistantContent::ToolCall(_) => Some((row.id, index)),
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
            let positions=expanded.iter().map(|i|i.part_index as usize).collect::<Vec<_>>();
            for (index,chat_item) in expanded.iter_mut().enumerate() {
                chat_item.session_id = session_id.to_string();
                chat_item.metadata["run_id"] = json!(item.run_id);
                let media = match chat_item.role.as_deref() {
                    Some("assistant") => conversation_images(&item.message,session_id,Some(positions[index]..positions.get(index+1).copied().unwrap_or(usize::MAX))),
                    Some("user") => conversation_images(&item.message,session_id,None),
                    _=>vec![],
                };
                if !media.is_empty() {
                    chat_item.metadata["files"] = json!(media);
                }
                if let Message::User { content } = &item.message {
                    // Keep user text plus lazy resource URLs. Protocol/native bytes never enter a DTO.
                    let mut input = vec![];
                    for part in content {
                        match part {
                            UserContent::Text(t) => {
                                input.push(json!({"type":"text","text":t.text}))
                            }
                            UserContent::Image(_)
                            | UserContent::Audio(_)
                            | UserContent::Video(_)
                            | UserContent::Document(_) => {
                                let value = serde_json::to_value(part).unwrap_or(Value::Null);
                                if let Some(url) = value
                                    .pointer("/data/value")
                                    .and_then(Value::as_str)
                                    .and_then(|url| scoped_file_url(url, session_id))
                                {
                                    input.push(json!({"type":value["type"],"data":{"type":"url","value":url},"media_type":value["media_type"]}));
                                }
                            }
                            _ => {}
                        }
                    }
                    chat_item.metadata["input"] = json!(input);
                }
                chat_item.tool_presentation =
                    item.tool_presentations.get(&chat_item.part_index).cloned();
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
            tool_presentation: None,
            id: item.id,
            session_id: String::new(),
            part_index: 0,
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

    // Content position is the stable identity. Never gather all reasoning or
    // text ahead of tools: provider-native turns can interleave these blocks.
    let mut out = Vec::new();
    let mut pending = Vec::new();
    let mut pending_index = 0;
    let assistant_row = |parts: &[AssistantContent], index: usize| {
        let message = Message::Assistant(rig_core::message::AssistantMessage::new(parts.to_vec()));
        SidecarChatItem {
            tool_presentation: None,
            id: item.id,
            session_id: String::new(),
            part_index: index as i64,
            ts: ts.clone(),
            kind: "assistant".into(),
            role: Some("assistant".into()),
            content: render_assistant_text_for_chat(parts).unwrap_or_default(),
            reasoning: extract_reasoning_text(&message),
            status: status.clone(),
            tool_call_id: None,
            tool_call_db_id: None,
            metadata: presentation_metadata_for(item, parts),
        }
    };
    for (index, piece) in content.iter().enumerate() {
        let boundary = matches!(
            piece,
            AssistantContent::ToolCall(_) | AssistantContent::Image(_)
        ) || (matches!(piece, AssistantContent::Reasoning(_))
            && pending
                .iter()
                .any(|part| matches!(part, AssistantContent::Text(_))));
        if boundary && !pending.is_empty() {
            out.push(assistant_row(&pending, pending_index));
            pending.clear();
        }
        match piece {
            AssistantContent::ToolCall(call) => {
                let rejected = item
                    .ext_data
                    .as_ref()
                    .and_then(|metadata| metadata.pointer("/protocol/invalid"))
                    .and_then(Value::as_bool)
                    == Some(true)
                    || item
                        .ext_data
                        .as_ref()
                        .is_some_and(|m| m["integrity"] == "rejected");
                out.push(SidecarChatItem {
                    tool_presentation: item.tool_presentations.get(&(index as i64)).cloned(),
                    id: item.id,
                    session_id: String::new(),
                    part_index: index as i64,
                    ts: ts.clone(),
                    kind: "tool".into(),
                    role: Some("tool".into()),
                    content: tool_call_label(call),
                    reasoning: None,
                    status: if rejected {
                        "error"
                    } else {
                        tool_call_status(tool_results.get(&(item.id, index)))
                    }
                    .into(),
                    tool_call_id: Some(call.id.to_string()),
                    tool_call_db_id: Some(item.id),
                    metadata: metadata.clone(),
                });
            }
            AssistantContent::Image(_) => {
                out.push(assistant_row(std::slice::from_ref(piece), index))
            }
            AssistantContent::Text(text) if !text.text.trim().is_empty() => {
                if pending.is_empty() {
                    pending_index = index;
                }
                pending.push(piece.clone());
            }
            AssistantContent::Reasoning(reasoning) if !reasoning.text.trim().is_empty() => {
                if pending.is_empty() {
                    pending_index = index;
                }
                pending.push(piece.clone());
            }
            _ => {}
        }
    }
    if !pending.is_empty() {
        out.push(assistant_row(&pending, pending_index));
    }
    if out.is_empty() {
        out.push(assistant_row(content, 0));
    }
    out
}

/// Present only managed attachment identities and scoped URLs; never bytes or host paths.
fn image_file(image: &rig_core::message::Image, session: &str) -> Option<Value> {
    let rig_core::message::DocumentSourceKind::Url(url) = &image.data else {
        return None;
    };
    let path = scoped_file_url(url, session)?;
    let id = path.rsplit('/').next()?;
    Some(
        json!({"fileId":id,"url":path,"mediaType":image.media_type.as_ref().map(rig_core::message::MimeType::to_mime_type).unwrap_or("image/png")}),
    )
}
pub(super) fn scoped_file_url(url: &str, session: &str) -> Option<String> {
    let path = url::Url::parse(url).ok()?.to_file_path().ok()?;
    let id = path.file_name()?.to_str()?;
    if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("/api/sessions/{session}/files/{id}"))
}

pub(super) fn conversation_images(
    message: &Message,
    session: &str,
    range: Option<std::ops::Range<usize>>,
) -> Vec<Value> {
    match message {
        Message::User { content } => content
            .iter()
            .flat_map(|p| match p {
                UserContent::Image(image) => image_file(image, session).into_iter().collect(),
                UserContent::ToolResult(result) => result
                    .content
                    .iter()
                    .filter_map(|p| match p {
                        rig_core::message::ToolResultContent::Image(image) => {
                            image_file(image, session)
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>(),
                _ => vec![],
            })
            .collect(),
        Message::Assistant(assistant) => assistant
            .content
            .iter()
            .enumerate()
            .skip(range.as_ref().map(|r| r.start).unwrap_or(0))
            .take(
                range
                    .map(|r| r.end.saturating_sub(r.start))
                    .unwrap_or(usize::MAX),
            )
            .filter_map(|(_, p)| match p {
                AssistantContent::Image(image) => image_file(image, session),
                _ => None,
            })
            .collect(),
        _ => vec![],
    }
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
/// Shared tool-call projection so the helper path can
/// reuse it with a `result_text` already hydrated from the database.
pub(super) fn build_sidecar_tool_call(
    item: &ConversationData,
    tool_call_db_id: i64,
    call: &ToolCall,
    result_text: Option<String>,
) -> Option<SidecarToolCall> {
    let args = Value::Object(call.function.arguments.clone());
    Some(SidecarToolCall {
        actual_executions: vec![],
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
    let tool_results = resp.tool_results;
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
    let content = match &item.message {
        Message::Assistant(message) => message.content.as_slice(),
        _ => &[],
    };
    presentation_metadata_for(item, content)
}

fn presentation_metadata_for(item: &ConversationData, content: &[AssistantContent]) -> Value {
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
    {
        let mut sources = Vec::new();
        for block in content {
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
    fn image_rows_preserve_content_positions_and_rejected_calls_keep_their_status() {
        use rig_core::message::{DocumentSourceKind, Image, ToolFunction, ToolName};
        let image = Image {
            data: DocumentSourceKind::Url(format!(
                "file:///session/files/aa/{}#base64",
                "a".repeat(64)
            )),
            media_type: None,
            detail: None,
            native: None,
        };
        let mut row = ConversationData::from_message(
            chrono::Utc::now(),
            0,
            "run",
            Message::Assistant(AssistantMessage::new(vec![
                AssistantContent::Text(Text::new("before")),
                AssistantContent::Image(image.clone()),
                AssistantContent::Reasoning(rig_core::message::Reasoning::new("thinking")),
                AssistantContent::Image(image),
            ])),
            None,
            false,
            None,
        );
        let items = project_conversation_rows(&[row.clone()], "session", &ToolResultMap::new());
        assert_eq!(
            items.iter().map(|i| i.part_index).collect::<Vec<_>>(),
            vec![0, 1, 2, 3]
        );
        assert!(items[0].metadata.get("files").is_none());
        assert_eq!(items[1].metadata["files"].as_array().unwrap().len(), 1);
        assert!(items[2].metadata.get("files").is_none());
        assert_eq!(items[3].metadata["files"].as_array().unwrap().len(), 1);
        row.message = Message::Assistant(AssistantMessage::new(vec![AssistantContent::ToolCall(
            ToolCall::from_wire(
                "call",
                ToolFunction::new(ToolName::new("inspect").unwrap(), json!({})),
            ),
        )]));
        row.ext_data = Some(json!({"integrity":"rejected"}));
        assert_eq!(
            project_conversation_rows(&[row], "session", &ToolResultMap::new())[0].status,
            "error"
        );
    }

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

#[cfg(test)]
mod interleaved_projection_tests {
    use super::*;
    use rig_core::message::{AssistantMessage, Reasoning, Text, ToolFunction, ToolName};
    #[test]
    fn content_order_and_identity_are_preserved_without_exposing_native_records() {
        let call = |id: &str| {
            AssistantContent::ToolCall(rig_core::message::ToolCall::from_wire(
                id,
                ToolFunction::new(ToolName::new("inspect").unwrap(), json!({})),
            ))
        };
        let row = ConversationData::from_message(
            chrono::Utc::now(),
            0,
            "run",
            Message::Assistant(AssistantMessage::new(vec![
                AssistantContent::Text(Text::new("progress")),
                AssistantContent::Reasoning(Reasoning::new("before")),
                call("one"),
                AssistantContent::Reasoning(Reasoning::new("after")),
                AssistantContent::Text(Text::new("answer")),
                AssistantContent::Reasoning(Reasoning::new("verify")),
                call("two"),
            ])),
            None,
            false,
            Some(json!({"protocol":{"private":"cipher"}})),
        );
        let original = serde_json::to_value(&row.message).unwrap();
        let items = split_conversation_to_chat_items(&row, &ToolResultMap::new());
        assert_eq!(
            items.iter().map(|item| item.part_index).collect::<Vec<_>>(),
            [0, 1, 2, 3, 5, 6]
        );
        assert_eq!(
            items
                .iter()
                .map(|item| item.kind.as_str())
                .collect::<Vec<_>>(),
            [
                "assistant",
                "assistant",
                "tool",
                "assistant",
                "assistant",
                "tool"
            ]
        );
        assert_eq!(items[0].content, "progress");
        assert_eq!(items[1].reasoning.as_deref(), Some("before"));
        assert_eq!(items[3].reasoning.as_deref(), Some("after"));
        assert_eq!(items[3].content, "answer");
        assert!(
            items
                .iter()
                .all(|item| item.metadata.get("protocol").is_none())
        );
        assert_eq!(serde_json::to_value(&row.message).unwrap(), original);
    }
}
