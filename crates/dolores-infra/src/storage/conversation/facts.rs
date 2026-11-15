//! The journal persists references, not copies of messages. Only this adapter
//! translates between the core's in-memory observations and stored envelopes.
use super::{records, resources};
use anyhow::{Result, ensure};
use dolores_core::agent::{RecordedMessage, journal::Fact};
use rig_core::message::Message;
use serde_json::{Value, json};
use sqlx::{Row, SqliteConnection, SqlitePool};

pub fn fingerprint(facts: &[Fact]) -> Result<String> {
    let mut value = serde_json::to_value(facts)?;
    for fact in value.as_array_mut().unwrap() {
        if fact["fact"] == "input_accepted" {
            fact["receipt"]["sequence"] = json!(0);
        }
    }
    Ok(blake3::hash(&serde_json::to_vec(&value)?)
        .to_hex()
        .to_string())
}
async fn record_ref(
    connection: &mut SqliteConnection,
    record: &RecordedMessage,
    default_epoch: i64,
    run: &str,
    commit: i64,
) -> Result<Value> {
    if sqlx::query_scalar::<_, i64>(
        "SELECT 1 FROM legacy_archive WHERE kind='record' AND identity=?",
    )
    .bind(&record.id)
    .fetch_optional(&mut *connection)
    .await?
    .is_some()
    {
        return Ok(json!({"$archived_message":record.id}));
    }
    let epoch = if matches!(
        record.synthetic_by.as_deref(),
        Some("new_context" | "recovery")
    ) {
        default_epoch
    } else if let Some(message) = record
        .metadata
        .pointer("/call_ref/message_id")
        .and_then(Value::as_str)
    {
        sqlx::query_scalar("SELECT epoch FROM messages WHERE message_id=?")
            .bind(message)
            .fetch_one(&mut *connection)
            .await?
    } else if let Some(work) = record.metadata["runtime_work_id"].as_str() {
        sqlx::query_scalar("SELECT epoch FROM work_records WHERE work_id=?")
            .bind(work)
            .fetch_optional(&mut *connection)
            .await?
            .unwrap_or(default_epoch)
    } else {
        default_epoch
    };
    records::insert(connection, record, epoch, run, Some(commit), None).await?;
    Ok(json!({"$message":record.id}))
}
async fn pack_records(
    connection: &mut SqliteConnection,
    values: &mut Value,
    epoch: i64,
    run: &str,
    commit: i64,
) -> Result<()> {
    if let Some(values) = values.as_array_mut() {
        for value in values {
            let record: RecordedMessage = serde_json::from_value(value.clone())?;
            *value = record_ref(connection, &record, epoch, run, commit).await?;
        }
    }
    Ok(())
}
async fn pack_seed(
    connection: &mut SqliteConnection,
    values: &mut Value,
    source_epoch: i64,
    run: &str,
    commit: i64,
) -> Result<()> {
    let Some(records) = values.as_array() else {
        return Ok(());
    };
    if records.is_empty() {
        return Ok(());
    };
    let mut existing = true;
    for record in records {
        let id = record["id"].as_str().unwrap_or("");
        let found:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM messages WHERE message_id=? UNION ALL SELECT 1 FROM legacy_archive WHERE kind='record' AND identity=?)").bind(id).bind(id).fetch_one(&mut *connection).await?;
        existing &= found;
    }
    if existing {
        return pack_records(connection, values, source_epoch, run, commit).await;
    }
    let target: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(epoch),0)+1 FROM context_epochs")
        .fetch_one(&mut *connection)
        .await?;
    let revision: i64 =
        sqlx::query_scalar("SELECT context_revision FROM session_meta WHERE singleton=1")
            .fetch_one(&mut *connection)
            .await?;
    let ids = records
        .iter()
        .filter_map(|v| v["id"].as_str())
        .collect::<Vec<_>>();
    sqlx::query("INSERT INTO context_epochs VALUES(?,?,?,?,?,?,?)")
        .bind(target)
        .bind(source_epoch)
        .bind(revision)
        .bind("prepared_handoff")
        .bind(serde_json::to_string(&ids)?)
        .bind(commit)
        .bind(chrono::Utc::now().to_rfc3339())
        .execute(&mut *connection)
        .await?;
    pack_records(connection, values, target, run, commit).await
}
async fn pack_observation(
    connection: &mut SqliteConnection,
    value: &mut Value,
    epoch: i64,
    run: &str,
    commit: i64,
) -> Result<()> {
    if value.is_array() {
        return pack_seed(connection, value, epoch, run, commit).await;
    }
    if let Some(seed) = value.get_mut("new_context") {
        pack_seed(connection, seed, epoch, run, commit).await?;
    }
    if value
        .get("message")
        .is_some_and(|m| m.get("message").is_some())
    {
        let record: RecordedMessage = serde_json::from_value(value["message"].clone())?;
        value["message"] = record_ref(connection, &record, epoch, run, commit).await?;
    }
    for key in ["messages", "observations"] {
        if let Some(values) = value.get_mut(key) {
            pack_records(connection, values, epoch, run, commit).await?;
        }
    }
    Ok(())
}
pub async fn pack(
    connection: &mut SqliteConnection,
    facts: &mut [Fact],
    commit: i64,
) -> Result<Value> {
    pack_with_epoch_policy(connection, facts, commit, false).await
}
pub(super) async fn replay_legacy(
    connection: &mut SqliteConnection,
    facts: &mut [Fact],
    commit: i64,
) -> Result<Value> {
    pack_with_epoch_policy(connection, facts, commit, true).await
}
async fn pack_with_epoch_policy(
    connection: &mut SqliteConnection,
    facts: &mut [Fact],
    commit: i64,
    legacy_epoch: bool,
) -> Result<Value> {
    let mut epoch: i64 =
        sqlx::query_scalar("SELECT current_epoch FROM session_meta WHERE singleton=1")
            .fetch_one(&mut *connection)
            .await?;
    let mut stored = Vec::with_capacity(facts.len());
    for fact in facts {
        let mut value = serde_json::to_value(&*fact)?;
        match fact {
            Fact::Control { scope_id, event } => {
                let event = serde_json::to_value(event)?;
                let hash = resources::put_json(connection, &event).await?;
                sqlx::query("INSERT OR IGNORE INTO agent_control_records VALUES(?,?,?,?,?,?)")
                    .bind(scope_id.as_str())
                    .bind(event["event"].as_str().unwrap_or("unknown"))
                    .bind(event["agent_id"].as_str())
                    .bind(event["message_id"].as_str())
                    .bind(&hash)
                    .bind(commit)
                    .execute(&mut *connection)
                    .await?;
                value["event"] = json!({"$object":hash});
            }
            Fact::RunQueued { run_id } => {
                sqlx::query("INSERT INTO runs(run_id,queued_commit_seq) VALUES(?,?) ON CONFLICT(run_id) DO NOTHING").bind(run_id.as_str()).bind(commit).execute(&mut *connection).await?;
            }
            Fact::InputAccepted {
                receipt,
                message,
                source,
            } => {
                if let Some(source) = source.as_ref() {
                    super::input_sources::validate_message(source, &receipt.input_id, message)?;
                }
                receipt.sequence = commit as u64;
                value["receipt"] = serde_json::to_value(&*receipt)?;
                let empty = matches!(message,Message::User{content} if content.is_empty());
                if empty {
                    value["message"] = json!({"$empty_input":true});
                } else {
                    let mut record = RecordedMessage::from(message.clone());
                    record.id = receipt.input_id.clone();
                    record.metadata = json!({"runtime_input_id":receipt.input_id,"input_origin":receipt.origin,"input_effect":receipt.effect});
                    value["message"] =
                        record_ref(connection, &record, epoch, &receipt.run_id, commit).await?;
                }
                let logged: Option<String> =
                    sqlx::query_scalar("SELECT message_id FROM messages WHERE message_id=?")
                        .bind(&receipt.input_id)
                        .fetch_optional(&mut *connection)
                        .await?;
                sqlx::query("INSERT INTO inputs(input_id,command_key,run_id,accepted_commit_seq,message_id,accepted_epoch,status) VALUES(?,?,?,?,?,?,'accepted')")
                    .bind(&receipt.input_id).bind(&receipt.command_key).bind(&receipt.run_id).bind(commit).bind(&logged).bind(epoch).execute(&mut *connection).await?;
                sqlx::query("INSERT INTO input_sources(input_id,origin_json,effect) VALUES(?,?,?)")
                    .bind(&receipt.input_id)
                    .bind(serde_json::to_string(&receipt.origin)?)
                    .bind(
                        if receipt.effect == dolores_core::agent::InputEffect::Steer {
                            "steer"
                        } else {
                            "cooperate"
                        },
                    )
                    .execute(&mut *connection)
                    .await?;
                if let Some(source) = source {
                    let hash = super::input_sources::publish(connection, source).await?;
                    if let Some(id) = &logged {
                        sqlx::query("INSERT OR IGNORE INTO message_input_sources VALUES(?,?)")
                            .bind(id)
                            .bind(&hash)
                            .execute(&mut *connection)
                            .await?;
                    }
                    sqlx::query("UPDATE input_sources SET document_file_id=?,request_digest=?,compiler_version=?,content_digest=? WHERE input_id=?")
                        .bind(&hash).bind(source.value["requestDigest"].as_str()).bind(source.value["compilerVersion"].as_i64())
                        .bind(source.value["contentDigest"].as_str()).bind(&receipt.input_id).execute(&mut *connection).await?;
                    value["source"] = json!({"$object":hash});
                }
                sqlx::query("UPDATE agent_input_request SET status='canceled',resolved_at=? WHERE run_id=? AND status='pending'").bind(chrono::Utc::now().to_rfc3339()).bind(&receipt.run_id).execute(&mut *connection).await?;
            }
            Fact::InputsApplied {
                inputs, version, ..
            } => {
                for input in inputs {
                    sqlx::query("UPDATE inputs SET status='applied',applied_epoch=?,applied_revision=? WHERE input_id=? AND status='accepted'").bind(epoch).bind(*version as i64).bind(input.as_str()).execute(&mut *connection).await?;
                }
            }
            Fact::InputsNotApplied { inputs, reason, .. } => {
                for input in inputs {
                    sqlx::query("UPDATE inputs SET status='not_applied',reason=? WHERE input_id=? AND status='accepted'").bind(reason.as_str()).bind(input.as_str()).execute(&mut *connection).await?;
                }
            }
            Fact::StepPlanned {
                run_id,
                step,
                version,
                specification,
                ..
            } => {
                let mut specification = specification.clone();
                if let Some(options) = specification
                    .as_object_mut()
                    .and_then(|v| v.remove("request_options"))
                {
                    let hash = resources::put_json(connection, &options).await?;
                    specification["request_options_ref"] = json!(hash);
                }
                let hash = resources::put_json(connection, &specification).await?;
                if let Some(options) = specification["request_options_ref"].as_str() {
                    resources::link(connection, &hash, options).await?;
                }
                sqlx::query("INSERT INTO request_manifests VALUES(?,?,?,?,?)")
                    .bind(run_id.as_str())
                    .bind(*step as i64)
                    .bind(epoch)
                    .bind(*version as i64)
                    .bind(&hash)
                    .execute(&mut *connection)
                    .await?;
                value["specification"] = json!({"$object":hash});
            }
            Fact::WorkPlanned {
                run_id,
                work_id,
                step,
                kind,
                input,
            } => {
                if legacy_epoch && kind.as_str() == "tool" {
                    super::migration::correlate_work(connection, input).await?;
                    value["input"] = input.clone();
                }
                let source_epoch = if let Some(id) = input
                    .pointer("/call_ref/message_id")
                    .and_then(Value::as_str)
                {
                    sqlx::query_scalar("SELECT epoch FROM messages WHERE message_id=?")
                        .bind(id)
                        .fetch_one(&mut *connection)
                        .await?
                } else {
                    epoch
                };
                let hash = resources::put_json(connection, input).await?;
                sqlx::query("INSERT INTO work_records(work_id,run_id,epoch,step,kind,input_hash,planned_commit_seq) VALUES(?,?,?,?,?,?,?)")
                    .bind(work_id.as_str()).bind(run_id.as_str()).bind(source_epoch).bind(*step as i64).bind(kind.as_str()).bind(&hash).bind(commit).execute(&mut *connection).await?;
                if let Some(reference) = input.get("call_ref").and_then(|v| {
                    serde_json::from_value::<dolores_core::agent::CallRef>(v.clone()).ok()
                }) {
                    sqlx::query("INSERT INTO work_call_index VALUES(?,?,?)")
                        .bind(work_id.as_str())
                        .bind(reference.message_id)
                        .bind(reference.content_index as i64)
                        .execute(&mut *connection)
                        .await?;
                }
                value["input"] = json!({"$object":hash});
            }
            Fact::WorkSettled {
                run_id,
                work_id,
                observation,
                error,
            } => {
                let work_epoch: i64 =
                    sqlx::query_scalar("SELECT epoch FROM work_records WHERE work_id=?")
                        .bind(work_id.as_str())
                        .fetch_one(&mut *connection)
                        .await?;
                let mut observation = observation.clone();
                pack_observation(connection, &mut observation, work_epoch, run_id, commit).await?;
                let hash = resources::put_json(connection, &observation).await?;
                sqlx::query("INSERT INTO work_observations VALUES(?,?,?,?)")
                    .bind(work_id.as_str())
                    .bind(&hash)
                    .bind(error.as_deref())
                    .bind(commit)
                    .execute(&mut *connection)
                    .await?;
                sqlx::query("INSERT OR IGNORE INTO work_call_index SELECT ?,r.call_message_id,r.call_content_index FROM tool_result_index r JOIN tool_feedback_data f ON f.message_id=r.result_message_id WHERE f.work_id=?").bind(work_id.as_str()).bind(work_id.as_str()).execute(&mut *connection).await?;
                sqlx::query("UPDATE work_records SET settled_commit_seq=? WHERE work_id=?")
                    .bind(commit)
                    .bind(work_id.as_str())
                    .execute(&mut *connection)
                    .await?;
                sqlx::query("DELETE FROM preview_chunks WHERE work_id=?")
                    .bind(work_id.as_str())
                    .execute(&mut *connection)
                    .await?;
                value["observation"] = json!({"$object":hash});
            }
            Fact::MessagesApplied {
                run_id,
                messages,
                version,
                reset,
            } => {
                let previous_revision: i64 = sqlx::query_scalar(
                    "SELECT context_revision FROM session_meta WHERE singleton=1",
                )
                .fetch_one(&mut *connection)
                .await?;
                ensure!(
                    *version as i64 == previous_revision + 1,
                    "context revision must advance exactly once"
                );
                let new_epoch = *reset && (previous_revision > 0 || legacy_epoch);
                if new_epoch {
                    let reason = if legacy_epoch && previous_revision == 0 {
                        "initial_import"
                    } else if messages
                        .iter()
                        .any(|m| m.synthetic_by.as_deref() == Some("definition_change"))
                    {
                        "definition_change"
                    } else if run_id.is_empty() {
                        "history_edit"
                    } else if messages
                        .iter()
                        .any(|m| m.synthetic_by.as_deref() == Some("recovery"))
                    {
                        "recovery"
                    } else {
                        "handoff"
                    };
                    let mut prepared = None;
                    for message in messages.iter() {
                        if let Some(owned)=sqlx::query_scalar::<_,i64>("SELECT m.epoch FROM messages m JOIN context_epochs e ON e.epoch=m.epoch WHERE m.message_id=? AND m.epoch>? AND e.reason IN ('prepared_handoff','import')").bind(&message.id).bind(epoch).fetch_optional(&mut *connection).await? {
                            ensure!(prepared.is_none_or(|p|p==owned),"seed messages belong to different epochs");prepared=Some(owned);
                        }
                    }
                    let target = if legacy_epoch {
                        epoch + 1
                    } else if let Some(target) = prepared {
                        target
                    } else {
                        sqlx::query_scalar("SELECT COALESCE(MAX(epoch),0)+1 FROM context_epochs")
                            .fetch_one(&mut *connection)
                            .await?
                    };
                    sqlx::query("INSERT INTO context_epochs VALUES(?,?,?,?,?,?,?) ON CONFLICT(epoch) DO UPDATE SET source_epoch=excluded.source_epoch,source_revision=excluded.source_revision,reason=excluded.reason,seed_json=excluded.seed_json,opened_commit_seq=excluded.opened_commit_seq WHERE context_epochs.reason IN ('import','prepared_handoff')")
                        .bind(target).bind(epoch).bind(previous_revision).bind(reason).bind(serde_json::to_string(&messages.iter().map(|m|m.id.as_str()).collect::<Vec<_>>())?).bind(commit).bind(chrono::Utc::now().to_rfc3339()).execute(&mut *connection).await?;
                    epoch = target;
                }
                if *reset && previous_revision == 0 {
                    sqlx::query("UPDATE context_epochs SET seed_json=?,opened_commit_seq=? WHERE epoch=? AND opened_commit_seq IS NULL").bind(serde_json::to_string(&messages.iter().map(|m|m.id.as_str()).collect::<Vec<_>>())?).bind(commit).bind(epoch).execute(&mut *connection).await?;
                }
                let mut refs = vec![];
                for message in messages.iter() {
                    refs.push(record_ref(connection, message, epoch, run_id, commit).await?);
                }
                value["messages"] = Value::Array(refs);
                let mut current: Vec<String> = if *reset {
                    vec![]
                } else {
                    let previous: Option<String> = sqlx::query_scalar(
                        "SELECT message_refs_json FROM context_checkpoint WHERE singleton=1",
                    )
                    .fetch_optional(&mut *connection)
                    .await?;
                    previous
                        .map(|v| serde_json::from_str(&v))
                        .transpose()?
                        .unwrap_or_default()
                };
                for message in messages.iter() {
                    ensure!(
                        !current.contains(&message.id),
                        "message adopted twice in one context"
                    );
                    current.push(message.id.clone());
                }
                sqlx::query("INSERT INTO context_checkpoint VALUES(1,?,?,?,?) ON CONFLICT(singleton) DO UPDATE SET commit_seq=excluded.commit_seq,revision=excluded.revision,epoch=excluded.epoch,message_refs_json=excluded.message_refs_json")
                    .bind(commit).bind(*version as i64).bind(epoch).bind(serde_json::to_string(&current)?).execute(&mut *connection).await?;
                sqlx::query(
                    "UPDATE session_meta SET current_epoch=?,context_revision=? WHERE singleton=1",
                )
                .bind(epoch)
                .bind(*version as i64)
                .execute(&mut *connection)
                .await?;
            }
            Fact::RunFinished { outcome } => {
                let hash = resources::put_json(connection, outcome).await?;
                sqlx::query("UPDATE runs SET finished_commit_seq=?,outcome_hash=? WHERE run_id=?")
                    .bind(commit)
                    .bind(&hash)
                    .bind(&outcome.run_id)
                    .execute(&mut *connection)
                    .await?;
                if outcome.is_completed() {
                    sqlx::query("INSERT OR IGNORE INTO message_answers SELECT ?,m.message_id FROM messages m JOIN model_message_data d ON d.message_id=m.message_id WHERE m.run_id=? AND d.complete=1 ORDER BY m.seq DESC LIMIT 1").bind(&outcome.run_id).bind(&outcome.run_id).execute(&mut *connection).await?;
                }
                sqlx::query("UPDATE agent_input_request SET status='interrupted',resolved_at=? WHERE run_id=? AND status='pending'").bind(chrono::Utc::now().to_rfc3339()).bind(&outcome.run_id).execute(&mut *connection).await?;
                value["outcome"] = json!({"$object":hash});
            }
            _ => {}
        }
        stored.push(value);
    }
    Ok(Value::Array(stored))
}

async fn unpack_records(connection: &mut SqliteConnection, values: &mut Value) -> Result<()> {
    if let Some(values) = values.as_array_mut() {
        for value in values {
            if let Some(id) = value["$message"].as_str() {
                *value = serde_json::to_value(records::load_record_on(connection, id).await?)?;
            } else if let Some(id) = value["$archived_message"].as_str() {
                *value = serde_json::to_value(records::load_record_on(connection, id).await?)?;
            }
        }
    }
    Ok(())
}
async fn unpack_observation(connection: &mut SqliteConnection, value: &mut Value) -> Result<()> {
    if value.is_array() {
        return unpack_records(connection, value).await;
    }
    if let Some(seed) = value.get_mut("new_context") {
        unpack_records(connection, seed).await?;
    }
    if let Some(id) = value.pointer("/message/$message").and_then(Value::as_str) {
        value["message"] = serde_json::to_value(records::load_record_on(connection, id).await?)?;
    } else if let Some(id) = value
        .pointer("/message/$archived_message")
        .and_then(Value::as_str)
    {
        value["message"] = serde_json::to_value(records::load_record_on(connection, id).await?)?;
    }
    for key in ["messages", "observations"] {
        if let Some(values) = value.get_mut(key) {
            unpack_records(connection, values).await?;
        }
    }
    Ok(())
}
pub async fn unpack_on(connection: &mut SqliteConnection, mut values: Value) -> Result<Vec<Fact>> {
    for value in values
        .as_array_mut()
        .ok_or_else(|| anyhow::anyhow!("invalid journal envelope"))?
    {
        let fact = value["fact"].as_str().unwrap_or("").to_owned();
        for key in [
            "specification",
            "input",
            "observation",
            "outcome",
            "event",
            "source",
        ] {
            if let Some(hash) = value
                .pointer(&format!("/{key}/$object"))
                .and_then(Value::as_str)
            {
                value[key] = resources::json_on(connection, hash).await?;
            }
        }
        match fact.as_str() {
            "input_accepted" => {
                if value.get("source").is_some_and(|s| !s.is_null()) {
                    value["source"] = serde_json::to_value(
                        super::input_sources::restore(connection, value["source"].clone()).await?,
                    )?;
                }
                if value["message"]["$empty_input"].as_bool() == Some(true) {
                    value["message"] = json!({"role":"user","content":[]});
                } else if let Some(id) = value["message"]["$message"].as_str() {
                    value["message"] = serde_json::to_value(
                        records::load_record_on(connection, id).await?.message,
                    )?;
                } else if let Some(id) = value["message"]["$archived_message"].as_str() {
                    value["message"] = serde_json::to_value(
                        records::load_record_on(connection, id).await?.message,
                    )?;
                }
            }
            "messages_applied" => unpack_records(connection, &mut value["messages"]).await?,
            "work_settled" => unpack_observation(connection, &mut value["observation"]).await?,
            _ => {}
        }
    }
    Ok(serde_json::from_value(values)?)
}
pub async fn unpack(pool: &SqlitePool, value: Value) -> Result<Vec<Fact>> {
    unpack_on(&mut *pool.acquire().await?, value).await
}
pub async fn restored(pool: &SqlitePool) -> Result<dolores_core::agent::journal::RestoredAgent> {
    let mut connection = pool.acquire().await?;
    let row =
        sqlx::query("SELECT context_revision,last_commit_seq FROM session_meta WHERE singleton=1")
            .fetch_one(&mut *connection)
            .await?;
    let mut result = dolores_core::agent::journal::RestoredAgent {
        version: row.get::<i64, _>(0) as u64,
        sequence: row.get::<i64, _>(1) as u64,
        messages: vec![],
    };
    let refs: Option<String> =
        sqlx::query_scalar("SELECT message_refs_json FROM context_checkpoint WHERE singleton=1")
            .fetch_optional(&mut *connection)
            .await?;
    if let Some(refs) = refs {
        for id in serde_json::from_str::<Vec<String>>(&refs)? {
            result
                .messages
                .push(records::load_record_on(&mut connection, &id).await?);
        }
    }
    Ok(result)
}
