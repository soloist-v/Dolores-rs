use super::{codec, resources, schema};
use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use dolores_core::agent::RecordedMessage;
use rig_core::message::{AssistantContent, Message, UserContent};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Row, SqliteConnection, SqlitePool};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MessageType {
    System,
    User,
    Assistant,
}
/// A read model. Metadata is assembled from typed relations, never a column in
/// the immutable message log. `id` is the public message sequence cursor.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConversationData {
    pub id: i64,
    pub message_id: String,
    pub ts: DateTime<Utc>,
    pub epoch: i64,
    pub run_id: String,
    pub message: Message,
    pub message_type: MessageType,
    pub synthetic_by: Option<String>,
    pub is_final_response: bool,
    pub ext_data: Option<Value>,
    pub tool_presentations: std::collections::HashMap<i64, super::snapshots::ToolPresentation>,
}
impl ConversationData {
    pub fn from_message(
        ts: DateTime<Utc>,
        epoch: i64,
        run_id: impl Into<String>,
        message: Message,
        synthetic_by: Option<String>,
        is_final_response: bool,
        ext_data: Option<Value>,
    ) -> Self {
        let role = role(&message);
        Self {
            id: 0,
            message_id: dolores_core::agent::new_id(),
            ts,
            epoch,
            run_id: run_id.into(),
            message,
            message_type: role,
            synthetic_by,
            is_final_response,
            ext_data,
            tool_presentations: Default::default(),
        }
    }
    pub fn recorded(&self) -> RecordedMessage {
        RecordedMessage {
            id: self.message_id.clone(),
            message: self.message.clone(),
            metadata: self.ext_data.clone().unwrap_or(Value::Null),
            synthetic_by: self.synthetic_by.clone(),
            final_response: self.is_final_response,
        }
    }
    pub(crate) async fn insert_on(&self, connection: &mut SqliteConnection) -> Result<i64> {
        let mut record = self.recorded();
        if record.id.is_empty() {
            record.id = dolores_core::agent::new_id();
        }
        schema::ensure_epoch(connection, self.epoch, "import").await?;
        let commit:i64=sqlx::query_scalar("UPDATE session_meta SET last_commit_seq=last_commit_seq+1 WHERE singleton=1 RETURNING last_commit_seq").fetch_one(&mut *connection).await?;
        sqlx::query("INSERT INTO commits VALUES(?,?,?,1,'[]',?)")
            .bind(commit)
            .bind(format!("import:{}", record.id))
            .bind(
                blake3::hash(&serde_json::to_vec(
                    &serde_json::json!({"message":record,"epoch":self.epoch,"run_id":self.run_id}),
                )?)
                .to_hex()
                .to_string(),
            )
            .bind(Utc::now().to_rfc3339())
            .execute(&mut *connection)
            .await?;
        let seq = insert(
            connection,
            &record,
            self.epoch,
            &self.run_id,
            Some(commit),
            Some(self.ts),
        )
        .await?;
        sqlx::query("INSERT INTO outbox(commit_seq) VALUES(?)")
            .bind(commit)
            .execute(&mut *connection)
            .await?;
        Ok(seq)
    }
}
pub fn role(message: &Message) -> MessageType {
    match message {
        Message::System { .. } => MessageType::System,
        Message::User { .. } => MessageType::User,
        Message::Assistant(_) => MessageType::Assistant,
    }
}

pub async fn insert(
    connection: &mut SqliteConnection,
    record: &RecordedMessage,
    epoch: i64,
    run: &str,
    commit: Option<i64>,
    time: Option<DateTime<Utc>>,
) -> Result<i64> {
    ensure!(!record.id.is_empty(), "message identity must not be empty");
    if let Some(seq) = sqlx::query_scalar::<_, i64>("SELECT seq FROM messages WHERE message_id=?")
        .bind(&record.id)
        .fetch_optional(&mut *connection)
        .await?
    {
        let previous = load_record_on(connection, &record.id).await?;
        ensure!(
            codec::encode(connection, &previous.message).await?.0
                == codec::encode(connection, &record.message).await?.0,
            "message identity reused with different content"
        );
        return Ok(seq);
    }
    if commit.is_none() {
        schema::ensure_epoch(connection, epoch, "import").await?;
    }
    let metadata = &record.metadata;

    let input = metadata.get("runtime_input_id").and_then(Value::as_str);
    let work = metadata.get("runtime_work_id").and_then(Value::as_str);
    let is_tool = matches!(&record.message,Message::User{content} if content.iter().any(|p|matches!(p,UserContent::ToolResult(_))));
    let (kind, source) = if let Some(input) = input {
        (
            if metadata
                .pointer("/input_origin/kind")
                .and_then(Value::as_str)
                .is_none_or(|kind| kind == "user")
            {
                "user_input"
            } else {
                "runtime"
            },
            input,
        )
    } else if work.is_some() && matches!(record.message, Message::Assistant(_)) {
        ("model", work.unwrap())
    } else if is_tool {
        ("tool", work.unwrap_or(&record.id))
    } else if work.is_some() || record.synthetic_by.is_some() {
        ("runtime", work.unwrap_or(&record.id))
    } else {
        ("import", record.id.as_str())
    };
    let invalid = metadata
        .pointer("/protocol/invalid")
        .and_then(Value::as_bool)
        == Some(true)
        || metadata["integrity"] == "rejected";
    let integrity = if invalid {
        "rejected"
    } else if metadata.get("partial").and_then(Value::as_bool) == Some(true)
        || metadata
            .pointer("/protocol/partial")
            .and_then(Value::as_bool)
            == Some(true)
        || metadata["integrity"] == "partial"
    {
        "partial"
    } else {
        "complete"
    };
    let (content, refs) = codec::encode(connection, &record.message).await?;
    let seq:i64=sqlx::query_scalar("UPDATE session_meta SET last_message_seq=last_message_seq+1 WHERE singleton=1 RETURNING last_message_seq").fetch_one(&mut *connection).await?;
    let role = match role(&record.message) {
        MessageType::System => "system",
        MessageType::User => "user",
        MessageType::Assistant => "assistant",
    };
    sqlx::query("INSERT INTO messages(seq,message_id,epoch,run_id,role,source_kind,source_id,injected_by,integrity,content_codec,format_version,content_json,recorded_at,commit_seq) VALUES(?,?,?,?,?,?,?,?,?,'rig.message',2,?,?,?)")
        .bind(seq).bind(&record.id).bind(epoch).bind(if run.is_empty(){None}else{Some(run)}).bind(role).bind(kind).bind(source).bind(&record.synthetic_by).bind(integrity).bind(serde_json::to_string(&content)?).bind(time.unwrap_or_else(Utc::now).to_rfc3339()).bind(commit).execute(&mut *connection).await?;
    if let Some(source) = metadata.get("_input_source") {
        let source: dolores_core::agent::InputSource = serde_json::from_value(source.clone())?;
        let hash = super::input_sources::publish(connection, &source).await?;
        sqlx::query("INSERT OR IGNORE INTO message_input_sources VALUES(?,?)")
            .bind(&record.id)
            .bind(hash)
            .execute(&mut *connection)
            .await?;
    }

    for (slot, hash) in refs {
        sqlx::query("INSERT INTO message_file_refs VALUES(?,?,?)")
            .bind(&record.id)
            .bind(slot)
            .bind(hash)
            .execute(&mut *connection)
            .await?;
    }
    if metadata.get("protocol").is_some() || matches!(record.message, Message::Assistant(_)) {
        let mut protocol = metadata.get("protocol").cloned().unwrap_or(json!({}));
        if let Some(response) = protocol.get_mut("response").and_then(Value::as_object_mut) {
            response.remove("choice");
            if let Some(raw) = response.remove("raw") {
                protocol["wire"] = raw;
            }
        }
        let mut diagnostics = vec![];
        for kind in ["wire", "unknown_events", "events"] {
            if let Some(payload) = protocol.as_object_mut().and_then(|p| p.remove(kind)) {
                let hash = resources::put_json(connection, &payload).await?;
                sqlx::query(
                    "INSERT INTO protocol_records(message_id,kind,payload_hash) VALUES(?,?,?)",
                )
                .bind(&record.id)
                .bind(kind)
                .bind(&hash)
                .execute(&mut *connection)
                .await?;
                diagnostics.push(hash.clone());
                protocol["diagnostic_refs"][kind] = json!(hash);
            }
        }
        let hash = resources::put_json(connection, &protocol).await?;
        for dependency in diagnostics {
            resources::link(connection, &hash, &dependency).await?;
        }

        sqlx::query("INSERT INTO model_message_data(message_id,endpoint,api,model,request_id,usage_json,protocol_hash,complete,invalid) VALUES(?,?,?,?,?,?,?,?,?)")
            .bind(&record.id).bind(protocol["endpoint"].as_str()).bind(protocol["api"].as_str()).bind(protocol["model"].as_str()).bind(protocol["request_id"].as_str()).bind(metadata.get("usage").map(serde_json::to_string).transpose()?).bind(hash).bind(record.final_response).bind(invalid).execute(&mut *connection).await?;
    }
    if is_tool {
        sqlx::query("INSERT INTO tool_feedback_data VALUES(?,?,?,?,?,?,?,?,?)")
            .bind(&record.id)
            .bind(work)
            .bind(metadata["request_id"].as_str())
            .bind(
                metadata
                    .pointer("/tool_execution/ok")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
            )
            .bind(
                metadata
                    .get("runtime")
                    .map(serde_json::to_string)
                    .transpose()?,
            )
            .bind(
                metadata
                    .get("runtime_error")
                    .map(serde_json::to_string)
                    .transpose()?,
            )
            .bind(metadata["process_lost"].as_bool().unwrap_or(false))
            .bind(
                metadata
                    .pointer("/call_ref/message_id")
                    .and_then(Value::as_str),
            )
            .bind(
                metadata
                    .pointer("/call_ref/content_index")
                    .and_then(Value::as_i64),
            )
            .execute(&mut *connection)
            .await?;
    }
    let request = metadata
        .pointer("/protocol/request_id")
        .and_then(Value::as_str);
    if let Message::Assistant(a) = &record.message {
        for (index, part) in a.content.iter().enumerate() {
            if let AssistantContent::ToolCall(call) = part {
                sqlx::query("INSERT INTO call_index VALUES(?,?,?,?,?)")
                    .bind(&record.id)
                    .bind(index as i64)
                    .bind(call.id.to_string())
                    .bind(call.function.name.as_str())
                    .bind(request)
                    .execute(&mut *connection)
                    .await?;
            }
        }
    }
    if let Message::User { content } = &record.message {
        for (index, part) in content.iter().enumerate() {
            if let UserContent::ToolResult(result) = part {
                let explicit = metadata.get("call_ref").and_then(|v| {
                    Some((
                        v["message_id"].as_str()?.to_owned(),
                        v["content_index"].as_i64()?,
                    ))
                });
                let call = if explicit.is_some() {
                    explicit
                } else if let Some(request) = metadata["request_id"].as_str() {
                    let rows=sqlx::query("SELECT message_id,content_index FROM call_index WHERE request_id=? AND wire_call_id=?").bind(request).bind(result.call.to_string()).fetch_all(&mut *connection).await?;
                    ensure!(rows.len() <= 1, "ambiguous tool result correlation");
                    rows.first().map(|r| (r.get(0), r.get(1)))
                } else {
                    None
                };
                if let Some((message, index_call)) = call {
                    let wire:String=sqlx::query_scalar("SELECT wire_call_id FROM call_index WHERE message_id=? AND content_index=?").bind(&message).bind(index_call).fetch_one(&mut *connection).await?;
                    ensure!(
                        wire == result.call.to_string(),
                        "tool feedback contradicts its exact call reference"
                    );
                    sqlx::query("INSERT INTO tool_result_index VALUES(?,?,?,?)")
                        .bind(message)
                        .bind(index_call)
                        .bind(&record.id)
                        .bind(index as i64)
                        .execute(&mut *connection)
                        .await?;
                }
            }
        }
    }
    sqlx::query("INSERT INTO message_search VALUES(?,?)")
        .bind(&record.id)
        .bind(codec::text(&record.message))
        .execute(&mut *connection)
        .await?;
    Ok(seq)
}

pub async fn load_record_on(
    connection: &mut SqliteConnection,
    id: &str,
) -> Result<RecordedMessage> {
    load_record_with(connection, id, false).await
}
async fn load_record_with(
    connection: &mut SqliteConnection,
    id: &str,
    history: bool,
) -> Result<RecordedMessage> {
    if !history
        && let Some(hash) = sqlx::query_scalar::<_, String>(
            "SELECT payload_hash FROM legacy_archive WHERE kind='record' AND identity=?",
        )
        .bind(id)
        .fetch_optional(&mut *connection)
        .await?
    {
        return resources::json_on(connection, &hash).await;
    }
    let row = sqlx::query("SELECT * FROM messages WHERE message_id=?")
        .bind(id)
        .fetch_one(&mut *connection)
        .await?;
    let content = serde_json::from_str(row.get("content_json"))?;
    let message = if history {
        codec::decode_history(
            connection,
            content,
            row.get("content_codec"),
            row.get("format_version"),
        )
        .await?
    } else {
        codec::decode(
            connection,
            content,
            row.get("content_codec"),
            row.get("format_version"),
        )
        .await?
    };
    let mut metadata = json!({"is_end":true,"integrity":row.get::<String,_>("integrity")});
    let source: String = row.get("source_kind");
    let source_id: String = row.get("source_id");
    let input_source: Option<(String, String)> =
        sqlx::query_as("SELECT origin_json,effect FROM input_sources WHERE input_id=?")
            .bind(&source_id)
            .fetch_optional(&mut *connection)
            .await?;
    if let Some((origin, effect)) = &input_source {
        metadata["input_origin"] = serde_json::from_str(origin)?;
        metadata["input_effect"] = json!(effect);
    }
    let document: Option<Option<String>> =
        sqlx::query_scalar("SELECT source_hash FROM message_input_sources WHERE message_id=?")
            .bind(id)
            .fetch_optional(&mut *connection)
            .await?;
    if let Some(Some(hash)) = document {
        let evidence: Value = resources::json_on(connection, &hash).await?;
        if evidence["format"] == "dolores.user_document" {
            metadata["input_document"] = evidence["value"]["document"].clone();
            if !history {
                metadata["_input_source"] = serde_json::to_value(
                    super::input_sources::restore(connection, evidence).await?,
                )?;
            }
        }
    }
    if source == "user_input" || input_source.is_some() {
        metadata["runtime_input_id"] = json!(source_id);
        let status: Option<String> =
            sqlx::query_scalar("SELECT status FROM inputs WHERE input_id=?")
                .bind(&source_id)
                .fetch_optional(&mut *connection)
                .await?;
        if let Some(status) = status {
            metadata["runtime_input_status"] = json!(status);
        }
    } else if source == "model" || source == "runtime" || source == "tool" {
        metadata["runtime_work_id"] = json!(source_id);
    }
    let mut complete = false;
    if let Some(model) = sqlx::query("SELECT * FROM model_message_data WHERE message_id=?")
        .bind(id)
        .fetch_optional(&mut *connection)
        .await?
    {
        if !history && let Some(hash) = model.get::<Option<String>, _>("protocol_hash") {
            metadata["protocol"] = resources::json_on(connection, &hash).await?;
        }
        if let Some(usage) = model.get::<Option<String>, _>("usage_json") {
            metadata["usage"] = serde_json::from_str(&usage)?;
        }
        complete = model.get("complete");
        metadata["is_end_assistant_message"] = json!(true);
    }
    if let Some(tool) = sqlx::query("SELECT * FROM tool_feedback_data WHERE message_id=?")
        .bind(id)
        .fetch_optional(&mut *connection)
        .await?
    {
        metadata["tool_execution"] = json!({"ok":tool.get::<bool,_>("ok")});
        if let Some(work) = tool.get::<Option<String>, _>("work_id") {
            metadata["invocation_id"] = json!(work);
        }
        if let Some(request) = tool.get::<Option<String>, _>("request_id") {
            metadata["request_id"] = json!(request);
        }
        for field in ["runtime", "runtime_error"] {
            if let Some(value) = tool.get::<Option<String>, _>(format!("{field}_json").as_str()) {
                metadata[field] = serde_json::from_str(&value)?;
            }
        }
        if tool.get::<bool, _>("process_lost") {
            metadata["process_lost"] = json!(true);
        }
        if let Some(message) = tool.get::<Option<String>, _>("call_message_id") {
            metadata["call_ref"] = json!({"message_id":message,"content_index":tool.get::<Option<i64>,_>("call_content_index")});
        }
    }
    Ok(RecordedMessage {
        id: id.to_string(),
        message,
        metadata,
        synthetic_by: row.get("injected_by"),
        final_response: complete,
    })
}
pub async fn load_on(connection: &mut SqliteConnection, id: &str) -> Result<ConversationData> {
    let record = load_record_with(connection, id, true).await?;
    let row = sqlx::query("SELECT seq,epoch,run_id,recorded_at FROM messages WHERE message_id=?")
        .bind(id)
        .fetch_one(&mut *connection)
        .await?;
    let answer: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM message_answers WHERE message_id=?)")
            .bind(id)
            .fetch_one(&mut *connection)
            .await?;
    let mut data = ConversationData::from_message(
        row.get::<String, _>("recorded_at").parse()?,
        row.get("epoch"),
        row.get::<Option<String>, _>("run_id").unwrap_or_default(),
        record.message,
        record.synthetic_by,
        answer,
        Some(record.metadata),
    );
    data.id = row.get("seq");
    data.message_id = id.to_string();
    let session: String =
        sqlx::query_scalar("SELECT session_id FROM session_meta WHERE singleton=1")
            .fetch_one(&mut *connection)
            .await?;
    data.tool_presentations = super::snapshots::for_message_on(connection, &session, id).await?;
    Ok(data)
}
pub async fn load(pool: &SqlitePool, id: &str) -> Result<ConversationData> {
    load_on(&mut *pool.acquire().await?, id).await
}
