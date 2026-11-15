//! Explicit, offline, per-session migration. The source is backed up before any
//! conversion; only a fully verified temporary database replaces it.
use super::{facts, legacy_codec, records, resources, schema};
use anyhow::{Context, Result, ensure};
use dolores_core::agent::{RecordedMessage, journal::Fact};
use fs2::FileExt;
use futures_util::TryStreamExt;
use rig_core::message::{AssistantContent, Message};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Row, SqlitePool};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

#[derive(Debug, Serialize, Deserialize)]
pub struct MigrationReport {
    pub session_id: String,
    pub backup: PathBuf,
    pub messages: usize,
    pub archived_records: usize,
    pub archived_encodings: usize,
    pub commits: usize,
}
fn signature(message: &Message) -> Result<String> {
    Ok(blake3::hash(&serde_json::to_vec(message)?)
        .to_hex()
        .to_string())
}
fn source(metadata: &Value) -> &str {
    metadata["runtime_input_id"]
        .as_str()
        .or_else(|| metadata["runtime_work_id"].as_str())
        .unwrap_or("legacy")
}
fn identity(session: &str, key: &str) -> String {
    uuid::Uuid::new_v5(
        &uuid::Uuid::NAMESPACE_URL,
        format!("dolores:{session}:{key}").as_bytes(),
    )
    .to_string()
}

fn restore_media(value: &mut Value, media: &HashMap<i64, Vec<u8>>) -> Result<()> {
    use base64::Engine;
    if value["type"] == "media_ref" && value.get("data_id").is_some() {
        let id = value["data_id"]
            .as_i64()
            .ok_or_else(|| anyhow::anyhow!("invalid legacy media reference"))?;
        let data = media
            .get(&id)
            .ok_or_else(|| anyhow::anyhow!("missing legacy media {id}"))?;
        *value =
            json!({"type":"base64","value":base64::engine::general_purpose::STANDARD.encode(data)});
        return Ok(());
    }
    match value {
        Value::Object(values) => {
            for value in values.values_mut() {
                restore_media(value, media)?;
            }
        }
        Value::Array(values) => {
            for value in values {
                restore_media(value, media)?;
            }
        }
        _ => {}
    }
    Ok(())
}
async fn media_for(pool: &SqlitePool, value: &Value) -> Result<HashMap<i64, Vec<u8>>> {
    fn collect(value: &Value, ids: &mut std::collections::BTreeSet<i64>) {
        if value["type"] == "media_ref" {
            if let Some(id) = value["data_id"].as_i64() {
                ids.insert(id);
                return;
            }
        }
        match value {
            Value::Object(object) => {
                for v in object.values() {
                    collect(v, ids)
                }
            }
            Value::Array(values) => {
                for v in values {
                    collect(v, ids)
                }
            }
            _ => {}
        }
    }
    let mut ids = std::collections::BTreeSet::new();
    collect(value, &mut ids);
    let mut data = HashMap::new();
    for id in ids {
        data.insert(
            id,
            sqlx::query_scalar("SELECT data FROM message_media WHERE id=?")
                .bind(id)
                .fetch_one(pool)
                .await?,
        );
    }
    Ok(data)
}
fn message(value: &mut Value, media: &HashMap<i64, Vec<u8>>) -> Result<Message> {
    restore_media(value, media)?;
    legacy_codec::migrate_message_value(value);
    Ok(serde_json::from_value(value.clone())?)
}
struct Mapping {
    session: String,
    ids: HashMap<(String, String), Vec<String>>,
    archives: HashMap<String, RecordedMessage>,
    epochs: HashMap<String, i64>,
    epoch: i64,
}
impl Mapping {
    fn record(
        &mut self,
        value: &mut Value,
        counts: &mut HashMap<(String, String), usize>,
        media: &HashMap<i64, Vec<u8>>,
    ) -> Result<()> {
        let sdk = message(&mut value["message"], media)?;
        let metadata = value.get("metadata").cloned().unwrap_or(Value::Null);
        let key = (source(&metadata).to_string(), signature(&sdk)?);
        let position = counts.entry(key.clone()).or_default();
        let ordinal = *position;
        *position += 1;
        let candidates = self
            .ids
            .get(&key)
            .map(|ids| {
                if ids.len() > 1 {
                    ids.iter()
                        .filter(|id| self.epochs.get(*id) == Some(&self.epoch))
                        .collect::<Vec<_>>()
                } else {
                    ids.iter().collect()
                }
            })
            .unwrap_or_default();
        let known = candidates.get(ordinal).copied();
        let id = known.cloned().unwrap_or_else(|| {
            identity(
                &self.session,
                &format!("archived:{}:{}:{ordinal}", key.0, key.1),
            )
        });
        let record = RecordedMessage {
            id: id.clone(),
            message: sdk,
            metadata,
            synthetic_by: value
                .get("synthetic_by")
                .and_then(Value::as_str)
                .map(str::to_owned),
            final_response: value["final_response"].as_bool().unwrap_or(false),
        };
        if known.is_none() {
            self.archives.insert(id, record.clone());
        }
        *value = serde_json::to_value(record)?;
        Ok(())
    }
    fn records(&mut self, value: &mut Value, media: &HashMap<i64, Vec<u8>>) -> Result<()> {
        if let Some(values) = value.as_array_mut() {
            let mut counts = HashMap::new();
            for value in values {
                self.record(value, &mut counts, media)?;
            }
        }
        Ok(())
    }
    fn observation(&mut self, value: &mut Value, media: &HashMap<i64, Vec<u8>>) -> Result<()> {
        if let Some(values) = value.as_array_mut() {
            self.epoch += 1;
            for item in values {
                if item.get("role").is_some() {
                    let sdk = message(item, media)?;
                    *item = json!({"message":sdk,"metadata":null,"synthetic_by":"recovery"});
                }
            }
            self.records(value, media)?;
            self.epoch -= 1;
            return Ok(());
        }
        if value
            .get("message")
            .is_some_and(|v| v.get("message").is_some())
        {
            self.record(&mut value["message"], &mut HashMap::new(), media)?;
        }
        for key in ["messages", "observations"] {
            if let Some(values) = value.get_mut(key) {
                self.records(values, media)?;
            }
        }
        for key in ["new_context", "reset_context"] {
            if let Some(values) = value.get_mut(key).and_then(Value::as_array_mut) {
                for item in values {
                    if item.get("role").is_some() {
                        self.epoch += 1;
                        let sdk = message(item, media)?;
                        let mut envelope = json!({"message":sdk,"metadata":null,"synthetic_by":"new_context","final_response":false});
                        self.record(&mut envelope, &mut HashMap::new(), media)?;
                        *item = envelope;
                        self.epoch -= 1;
                    }
                }
            }
        }
        Ok(())
    }
    fn fact(&mut self, value: &mut Value, media: &HashMap<i64, Vec<u8>>) -> Result<()> {
        match value["fact"].as_str().unwrap_or("") {
            "messages_applied" => {
                if value["reset"].as_bool() == Some(true) {
                    self.epoch += 1;
                }
                self.records(&mut value["messages"], media)?;
            }
            "work_settled" => self.observation(&mut value["observation"], media)?,
            "input_accepted" => {
                let sdk = message(&mut value["message"], media)?;
                let id = value["receipt"]["input_id"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("legacy input has no identity"))?
                    .to_string();
                if !self.ids.values().any(|ids| ids.contains(&id))
                    && !matches!(&sdk,Message::User{content} if content.is_empty())
                {
                    let mut record = RecordedMessage::from(sdk);
                    record.id = id.clone();
                    record.metadata = json!({"runtime_input_id":id});
                    self.archives.insert(id, record);
                }
            }
            _ => {}
        }
        Ok(())
    }
}

pub async fn migrate(path: &Path, session: &str) -> Result<Option<MigrationReport>> {
    if !path.exists() {
        return Ok(None);
    }
    let source_pool = crate::database::crud::open_sqlite_pool(path).await?;
    let version = schema::version(&source_pool).await?;
    if version == schema::VERSION {
        schema::validate(&source_pool, session).await?;
        source_pool.close().await;
        return Ok(None);
    }
    if matches!(version, 3 | 4 | 5) {
        let ownership = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("runtime.lock"))?;
        ownership
            .try_lock_exclusive()
            .context("conversation is still owned by a running agent")?;
        let backup = path.with_extension(format!("v{version}-{}.db", uuid::Uuid::now_v7()));
        sqlx::query("VACUUM INTO ?")
            .bind(backup.to_string_lossy().as_ref())
            .execute(&source_pool)
            .await?;
        std::fs::OpenOptions::new()
            .write(true)
            .open(&backup)?
            .sync_all()?;
        if version == 3 {
            super::schema::upgrade_cooperation(&source_pool).await?;
        }
        if version <= 4 {
            super::schema::upgrade_file_changes(&source_pool).await?;
        }
        super::schema::upgrade_input_documents(&source_pool).await?;
        schema::validate(&source_pool, session).await?;
        source_pool.close().await;
        return Ok(None);
    }
    if version == 2 {
        source_pool.close().await;
        return super::migrate_files::migrate(path, session).await.map(Some);
    }
    ensure!(
        version == 0,
        "unsupported historical conversation version {version}"
    );
    let ownership = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("runtime.lock"))?;
    ownership
        .try_lock_exclusive()
        .context("conversation is still owned by a running agent")?;
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='messages')")
            .fetch_one(&source_pool)
            .await?;
    ensure!(exists, "unrecognized historical conversation database");
    let checkpoint = sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .fetch_one(&source_pool)
        .await?;
    ensure!(
        checkpoint.get::<i64, _>(0) == 0,
        "conversation has active readers; retry maintenance after they close"
    );
    let backup = path.with_extension(format!("legacy-{}.db", uuid::Uuid::now_v7()));
    sqlx::query("VACUUM INTO ?")
        .bind(backup.to_string_lossy().as_ref())
        .execute(&source_pool)
        .await?;
    std::fs::OpenOptions::new()
        .write(true)
        .open(&backup)?
        .sync_all()?;
    source_pool.close().await;
    let source_pool = SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&backup)
            .read_only(true),
    )
    .await?;
    let target_path = path.with_extension(format!("migrating-{}.db", uuid::Uuid::now_v7()));
    let target = crate::database::crud::open_sqlite_pool(&target_path).await?;
    schema::initialize(&target, session).await?;
    crate::database::model::create_agent_schema(&target).await?;
    let tables: Vec<String> =
        sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type='table'")
            .fetch_all(&source_pool)
            .await?;
    if tables.iter().any(|t| t == "message_media") {
        let mut rows = sqlx::query("SELECT id,data FROM message_media").fetch(&source_pool);
        while let Some(row) = rows.try_next().await? {
            let mut tx = target.begin().await?;
            let hash = resources::put(&mut tx, &row.get::<Vec<u8>, _>(1)).await?;
            sqlx::query("INSERT INTO legacy_archive VALUES('media',?,?)")
                .bind(row.get::<i64, _>(0).to_string())
                .bind(hash)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
        }
    }
    let catalog: Vec<(Value, String, Vec<crate::tools::ToolIcon>)> =
        if tables.iter().any(|t| t == "tool_catalog") {
            sqlx::query("SELECT origin_json,emoji,icons_json FROM tool_catalog")
                .fetch_all(&source_pool)
                .await?
                .into_iter()
                .map(|r| {
                    Ok((
                        serde_json::from_str(r.get(0))?,
                        r.get(1),
                        serde_json::from_str(r.get(2))?,
                    ))
                })
                .collect::<Result<_>>()?
        } else {
            vec![]
        };
    let old_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM messages")
        .fetch_one(&source_pool)
        .await?;
    let mut expected = vec![];
    let mut archived_encodings = 0;
    let max_commit: i64 = if tables.iter().any(|t| t == "agent_commits") {
        sqlx::query_scalar("SELECT COALESCE(MAX(sequence),0) FROM agent_commits")
            .fetch_one(&source_pool)
            .await?
    } else {
        0
    };
    let import_commit = max_commit + 1;
    sqlx::query("INSERT INTO commits VALUES(?,'legacy-snapshot','import',1,'[]',?)")
        .bind(import_commit)
        .bind(chrono::Utc::now().to_rfc3339())
        .execute(&target)
        .await?;
    let mut mapping = Mapping {
        session: session.into(),
        ids: HashMap::new(),
        archives: HashMap::new(),
        epochs: HashMap::new(),
        epoch: 0,
    };
    let mut old = sqlx::query("SELECT * FROM messages ORDER BY id").fetch(&source_pool);
    while let Some(row) = old.try_next().await? {
        let seq: i64 = row.get("id");
        let epoch: i64 = row.get("epoch");
        let mut raw: Value = serde_json::from_str(row.get("message_json"))?;
        let original = raw.clone();
        let media = media_for(&source_pool, &raw).await?;
        let sdk = message(&mut raw, &media)?;
        let changed_encoding = serde_json::to_value(&sdk)? != raw;
        expected.push((seq, epoch, signature(&sdk)?));
        let metadata: Value = row
            .try_get::<Option<String>, _>("ext_data")
            .ok()
            .flatten()
            .map(|v| serde_json::from_str(&v))
            .transpose()?
            .unwrap_or(Value::Null);
        let id = metadata["runtime_input_id"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| identity(session, &format!("message:{seq}")));
        mapping
            .ids
            .entry((source(&metadata).to_string(), signature(&sdk)?))
            .or_default()
            .push(id.clone());
        mapping.epochs.insert(id.clone(), epoch);
        let mut record = RecordedMessage {
            id: id.clone(),
            message: sdk,
            metadata: metadata.clone(),
            synthetic_by: row.try_get("synthetic_by").ok().flatten(),
            final_response: row.try_get::<bool, _>("is_final_response").unwrap_or(false),
        };
        if let Message::Assistant(assistant) = &record.message {
            let request = metadata
                .pointer("/protocol/request_id")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("legacy-request:{id}"));
            let mut bindings = vec![];
            let mut from_catalog = false;
            for part in &assistant.content {
                if let AssistantContent::ToolCall(call) = part {
                    let presentation = &metadata["tool_calls"][call.id.to_string()];
                    let origin = presentation.get("origin").cloned().unwrap_or_else(
                        || json!({"kind":"built_in","tool_name":call.function.name.as_str()}),
                    );
                    let found = catalog.iter().find(|(key, _, _)| *key == origin);
                    let icons = found.map(|(_, _, icons)| icons.clone()).unwrap_or_default();
                    from_catalog |= found.is_some();
                    bindings.push(super::snapshots::ToolBinding {
                        wire_name: call.function.name.to_string(),
                        origin: serde_json::from_value(origin)?,
                        schema: crate::tools::ToolSchema {
                            name: call.function.name.to_string(),
                            description:
                                "Imported historical tool; original definition unavailable".into(),
                            parameters: json!({}),
                            strict: None,
                        },
                        emoji: presentation["emoji"]
                            .as_str()
                            .map(str::to_owned)
                            .or_else(|| found.map(|(_, emoji, _)| emoji.clone()))
                            .unwrap_or_else(|| "⚡".into()),
                        icons,
                        execution_site: "client".into(),
                    });
                }
            }
            if !bindings.is_empty() {
                super::snapshots::freeze_imported(
                    &target,
                    &request,
                    bindings,
                    if from_catalog {
                        "imported_current_catalog"
                    } else {
                        "imported_description"
                    },
                )
                .await?;
                if !record.metadata.is_object() {
                    record.metadata = json!({});
                }
                if !record.metadata["protocol"].is_object() {
                    record.metadata["protocol"] = json!({});
                }
                record.metadata["protocol"]["request_id"] = json!(request);
            }
        }
        let mut tx = target.begin().await?;
        sqlx::query("UPDATE session_meta SET last_message_seq=? WHERE singleton=1")
            .bind(seq - 1)
            .execute(&mut *tx)
            .await?;
        schema::ensure_epoch(&mut tx, epoch, "import").await?;
        records::insert(
            &mut tx,
            &record,
            epoch,
            row.try_get::<&str, _>("run_id").unwrap_or(""),
            Some(import_commit),
            Some(row.get::<String, _>("ts").parse()?),
        )
        .await?;
        if changed_encoding {
            let hash = resources::put_json(&mut tx, &original).await?;
            sqlx::query("INSERT INTO legacy_archive VALUES('message_encoding',?,?)")
                .bind(&id)
                .bind(hash)
                .execute(&mut *tx)
                .await?;
            archived_encodings += 1;
        }
        if record.final_response {
            sqlx::query("INSERT OR IGNORE INTO message_answers VALUES(?,?)")
                .bind(row.try_get::<&str, _>("run_id").unwrap_or(""))
                .bind(&id)
                .execute(&mut *tx)
                .await?;
        }
        let mut unrecognized = metadata.clone();
        if let Some(object) = unrecognized.as_object_mut() {
            for key in [
                "runtime_input_id",
                "runtime_input_status",
                "runtime_work_id",
                "request_id",
                "invocation_id",
                "protocol",
                "usage",
                "runtime",
                "runtime_error",
                "process_lost",
                "tool_execution",
                "is_end",
                "is_end_assistant_message",
            ] {
                object.remove(key);
            }
            if let Some(calls) = object.get_mut("tool_calls").and_then(Value::as_object_mut) {
                calls.retain(|_, value| {
                    if let Some(fields) = value.as_object_mut() {
                        fields.remove("emoji");
                        fields.remove("origin");
                        !fields.is_empty()
                    } else {
                        true
                    }
                });
                if calls.is_empty() {
                    object.remove("tool_calls");
                }
            }
        }
        if unrecognized.as_object().is_some_and(|v| !v.is_empty()) {
            let hash = resources::put_json(&mut tx, &unrecognized).await?;
            sqlx::query("INSERT INTO legacy_archive VALUES('metadata',?,?)")
                .bind(&id)
                .bind(hash)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
    }
    // Copy only product-owned tables. Dialogue rows and runtime journals are
    // converted by the typed codec, never copied into parallel live schemas.
    {
        let mut connection = target.acquire().await?;
        sqlx::query("ATTACH DATABASE ? AS historical")
            .bind(backup.to_string_lossy().as_ref())
            .execute(&mut *connection)
            .await?;
        for table in ["agent_input_request", "agent_plan", "tool_catalog"] {
            if !tables.iter().any(|t| t == table) {
                continue;
            }
            let names = sqlx::query(sqlx::AssertSqlSafe(format!(
                "PRAGMA main.table_info({table})"
            )))
            .fetch_all(&mut *connection)
            .await?
            .into_iter()
            .map(|r| r.get::<String, _>("name"))
            .collect::<Vec<_>>();
            let old_names = sqlx::query(sqlx::AssertSqlSafe(format!(
                "PRAGMA historical.table_info({table})"
            )))
            .fetch_all(&mut *connection)
            .await?
            .into_iter()
            .map(|r| r.get::<String, _>("name"))
            .collect::<Vec<_>>();
            let common = names
                .into_iter()
                .filter(|n| old_names.contains(n))
                .collect::<Vec<_>>()
                .join(",");
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "INSERT INTO {table}({common}) SELECT {common} FROM historical.{table}"
            )))
            .execute(&mut *connection)
            .await?;
        }
        sqlx::query("DETACH DATABASE historical")
            .execute(&mut *connection)
            .await?;
    }
    if tables.iter().any(|t| t == "tool_invocations") {
        let mut tx = target.begin().await?;
        for row in sqlx::query(
            "SELECT invocation_id,request_id,tool_call_id,record_json FROM tool_invocations",
        )
        .fetch_all(&source_pool)
        .await?
        {
            let value: Value = serde_json::from_str(row.get("record_json"))?;
            let hash = resources::put_json(&mut tx, &value).await?;
            sqlx::query("INSERT INTO tool_invocations VALUES(?,?,?,?,?)")
                .bind(row.get::<&str, _>("invocation_id"))
                .bind(row.get::<&str, _>("request_id"))
                .bind(row.get::<&str, _>("tool_call_id"))
                .bind(hash)
                .bind(import_commit)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
    }
    let commit_count: i64 = if tables.iter().any(|t| t == "agent_commits") {
        sqlx::query_scalar("SELECT COUNT(*) FROM agent_commits")
            .fetch_one(&source_pool)
            .await?
    } else {
        0
    };
    let query = if commit_count > 0 {
        "SELECT sequence,commit_key,facts FROM agent_commits ORDER BY sequence"
    } else {
        "SELECT 0 AS sequence,'' AS commit_key,'[]' AS facts WHERE 0"
    };
    let mut commits = sqlx::query(query).fetch(&source_pool);
    while let Some(row) = commits.try_next().await? {
        let sequence: i64 = row.get("sequence");
        let key: String = row.get("commit_key");
        let mut values: Value = serde_json::from_str(row.get("facts"))?;
        let media = media_for(&source_pool, &values).await?;
        for value in values
            .as_array_mut()
            .ok_or_else(|| anyhow::anyhow!("invalid legacy commit"))?
        {
            mapping.fact(value, &media)?;
            if value["fact"] == "step_planned" {
                if let Some(hash) = value
                    .pointer("/specification/request_options_ref")
                    .and_then(Value::as_str)
                {
                    let raw: String = sqlx::query_scalar(
                        "SELECT sdk_options FROM agent_plan_objects WHERE digest=?",
                    )
                    .bind(hash)
                    .fetch_one(&source_pool)
                    .await?;
                    let options: Value = serde_json::from_str(&raw)?;
                    value["specification"]
                        .as_object_mut()
                        .unwrap()
                        .remove("request_options_ref");
                    value["specification"]["request_options"] = options;
                }
            }
        }
        let mut values: Vec<Fact> = serde_json::from_value(values)?;
        let mut tx = target.begin().await?;
        for (id, record) in mapping.archives.drain() {
            let hash = resources::put_json(&mut tx, &record).await?;
            sqlx::query("INSERT INTO legacy_archive VALUES('record',?,?) ON CONFLICT(kind,identity) DO NOTHING").bind(id).bind(hash).execute(&mut *tx).await?;
        }
        let hash = facts::fingerprint(&values)?;
        sqlx::query("INSERT INTO commits VALUES(?,?,?,1,'[]',?)")
            .bind(sequence)
            .bind(&key)
            .bind(hash)
            .bind(chrono::Utc::now().to_rfc3339())
            .execute(&mut *tx)
            .await?;
        let stored = facts::replay_legacy(&mut tx, &mut values, sequence).await?;
        sqlx::query("UPDATE commits SET facts_json=? WHERE commit_seq=?")
            .bind(serde_json::to_string(&stored)?)
            .bind(sequence)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE session_meta SET last_commit_seq=? WHERE singleton=1")
            .bind(sequence)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO outbox(commit_seq) VALUES(?)")
            .bind(sequence)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
    }
    drop(commits);
    drop(old);
    let legacy_epoch: Option<i64> = if tables.iter().any(|t| t == "agent_context_state") {
        sqlx::query_scalar("SELECT epoch FROM agent_context_state WHERE id=1")
            .fetch_optional(&source_pool)
            .await?
    } else {
        None
    };
    if commit_count == 0 {
        let epoch: i64 = if let Some(epoch) = legacy_epoch {
            epoch
        } else {
            sqlx::query_scalar("SELECT COALESCE(MAX(epoch),0) FROM messages")
                .fetch_one(&target)
                .await?
        };
        schema::ensure_epoch(&mut *target.acquire().await?, epoch, "import").await?;
        let ids: Vec<String> =
            sqlx::query_scalar("SELECT message_id FROM messages WHERE epoch=? ORDER BY seq")
                .bind(epoch)
                .fetch_all(&target)
                .await?;
        let mut tx = target.begin().await?;
        sqlx::query("INSERT INTO context_checkpoint VALUES(1,1,1,?,?)")
            .bind(epoch)
            .bind(serde_json::to_string(&ids)?)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE session_meta SET current_epoch=?,context_revision=1,last_commit_seq=1 WHERE singleton=1").bind(epoch).execute(&mut *tx).await?;
        tx.commit().await?;
    }
    if let Some(epoch) = legacy_epoch {
        let mut tx = target.begin().await?;
        schema::ensure_epoch(&mut tx, epoch, "import").await?;
        sqlx::query("UPDATE session_meta SET current_epoch=?")
            .bind(epoch)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE context_checkpoint SET epoch=?")
            .bind(epoch)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
    }
    sqlx::query("UPDATE session_meta SET last_commit_seq=? WHERE singleton=1")
        .bind(import_commit)
        .execute(&target)
        .await?;
    sqlx::query("INSERT INTO outbox(commit_seq) VALUES(?)")
        .bind(import_commit)
        .execute(&target)
        .await?;
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM messages")
        .fetch_one(&target)
        .await?;
    ensure!(
        count == old_count,
        "migration created or lost dialogue rows"
    );
    ensure!(
        sqlx::query("PRAGMA foreign_key_check")
            .fetch_all(&target)
            .await?
            .is_empty(),
        "migration left unresolved references"
    );
    facts::restored(&target).await?;
    for (seq, epoch, expected_hash) in expected {
        let actual = records::ConversationData::find_by_id(&target, &seq).await?;
        ensure!(
            expected_hash == signature(&actual.message)?,
            "message {seq} failed semantic roundtrip"
        );
        ensure!(actual.epoch == epoch, "message {seq} changed epoch");
    }
    let archived_records: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM legacy_archive WHERE kind='record'")
            .fetch_one(&target)
            .await?;
    let report = MigrationReport {
        session_id: session.into(),
        backup,
        messages: old_count as usize,
        archived_records: archived_records as usize,
        archived_encodings,
        commits: commit_count as usize,
    };
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(&target)
        .await?;
    source_pool.close().await;
    target.close().await;
    std::fs::OpenOptions::new()
        .write(true)
        .open(&target_path)?
        .sync_all()?;
    let marker = path.with_extension("migration-state.json");
    let prepared = json!({"phase":"prepared","source":path,"target":target_path,"report":&report});
    tokio::fs::write(&marker, serde_json::to_vec_pretty(&prepared)?).await?;
    std::fs::OpenOptions::new()
        .write(true)
        .open(&marker)?
        .sync_all()?;
    tokio::fs::rename(&target_path, path).await?;
    if let Some(parent) = path.parent() {
        #[cfg(unix)]
        std::fs::File::open(parent)?.sync_all()?;
    }
    tokio::fs::write(
        path.with_extension("migration.json"),
        serde_json::to_vec_pretty(&report)?,
    )
    .await?;
    tokio::fs::remove_file(marker).await?;
    FileExt::unlock(&ownership)?;
    Ok(Some(report))
}

/// Old journals stored only a wire call in WorkPlanned. Their controller
/// dispatches from the latest adopted assistant turn; use that recorded order,
/// never the last nearby row or today's tool catalog, to recover CallRef.
pub(super) async fn correlate_work(
    connection: &mut sqlx::SqliteConnection,
    input: &mut Value,
) -> Result<()> {
    if input.get("call_ref").is_some() {
        return Ok(());
    }
    let mut part = input.get("call").cloned().unwrap_or_else(|| input.clone());
    if part.get("function").is_none() {
        return Ok(());
    }
    part["type"] = json!("toolcall");
    let mut wrapper = json!({"role":"assistant","content":[part]});
    legacy_codec::migrate_message_value(&mut wrapper);
    let Message::Assistant(assistant) = serde_json::from_value::<Message>(wrapper)? else {
        return Ok(());
    };
    let Some(call) = assistant.tool_calls().next() else {
        return Ok(());
    };
    let candidates:Vec<(String,i64)>=sqlx::query_as("WITH source AS (SELECT c.message_id FROM context_checkpoint p,json_each(p.message_refs_json) j JOIN call_index c ON c.message_id=j.value WHERE c.wire_call_id=? ORDER BY CAST(j.key AS INTEGER) DESC LIMIT 1) SELECT c.message_id,c.content_index FROM call_index c JOIN source s ON s.message_id=c.message_id WHERE c.wire_call_id=?").bind(call.id.to_string()).bind(call.id.to_string()).fetch_all(connection).await?;
    ensure!(
        candidates.len() <= 1,
        "legacy work has ambiguous call occurrences"
    );
    if let Some((message, index)) = candidates.first() {
        input["call_ref"] = json!({"message_id":message,"content_index":index});
    }
    Ok(())
}
