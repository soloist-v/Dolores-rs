use super::{
    records::{self, ConversationData},
    schema,
};
use crate::domain::{
    request::QueryConversationReq,
    response::{CursorPaginationMeta, QueryConversationResp},
};
use anyhow::Result;
use sqlx::{QueryBuilder, Row, Sqlite, SqliteConnection, SqlitePool};
use std::collections::HashMap;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationSnapshot {
    pub session_id: String,
    pub generation: String,
    pub history_revision: i64,
    pub as_of_commit: i64,
    pub upper_seq: i64,
}
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationWatermark {
    pub generation: String,
    pub commit_seq: i64,
}
impl ConversationSnapshot {
    pub fn require(&self, minimum: &ConversationWatermark) -> Result<()> {
        anyhow::ensure!(
            self.generation == minimum.generation && self.as_of_commit >= minimum.commit_seq,
            "resync_required: minimum conversation watermark is unavailable"
        );
        Ok(())
    }
}
#[derive(serde::Serialize, serde::Deserialize)]
struct PageCursor {
    session: String,
    generation: String,
    history: i64,
    upper: i64,
    anchor: i64,
    desc: bool,
    filter: String,
}
pub async fn snapshot_on(connection: &mut sqlx::SqliteConnection) -> Result<ConversationSnapshot> {
    let row=sqlx::query("SELECT session_id,store_generation,history_revision,last_commit_seq,last_message_seq FROM session_meta WHERE singleton=1").fetch_one(connection).await?;
    Ok(ConversationSnapshot {
        session_id: row.get(0),
        generation: row.get(1),
        history_revision: row.get(2),
        as_of_commit: row.get(3),
        upper_seq: row.get(4),
    })
}

const VISIBLE: &str = "NOT EXISTS(SELECT 1 FROM history_actions h WHERE messages.seq BETWEEN h.from_seq AND h.through_seq)";

pub async fn rows(pool: &SqlitePool, ids: Vec<String>) -> Result<Vec<ConversationData>> {
    let mut connection = pool.acquire().await?;
    let mut values = Vec::with_capacity(ids.len());
    for id in ids {
        values.push(records::load_on(&mut connection, &id).await?);
    }
    Ok(values)
}
impl ConversationData {
    pub async fn find_by_id(pool: &SqlitePool, id: &i64) -> Result<Self> {
        let id: String = sqlx::query_scalar("SELECT message_id FROM messages WHERE seq=?")
            .bind(id)
            .fetch_one(pool)
            .await?;
        records::load(pool, &id).await
    }
}
impl ConversationData {
    pub async fn get_epoch(pool: &SqlitePool, epoch: Option<usize>) -> Result<Vec<Self>> {
        let epoch = match epoch {
            Some(epoch) => i64::try_from(epoch)?,
            None => schema::current_epoch(pool).await?,
        };
        rows(
            pool,
            sqlx::query_scalar("SELECT message_id FROM messages WHERE epoch=? ORDER BY seq")
                .bind(epoch)
                .fetch_all(pool)
                .await?,
        )
        .await
    }
    pub async fn recent_user_inputs(pool: &SqlitePool, num: usize) -> Result<Vec<Self>> {
        let query = format!(
            "SELECT message_id FROM messages WHERE role='user' AND source_kind IN ('user_input','import') AND injected_by IS NULL AND {VISIBLE} AND EXISTS(SELECT 1 FROM message_search s WHERE s.message_id=messages.message_id AND length(s.text_content)>0) ORDER BY seq DESC LIMIT ?"
        );
        let mut result = rows(
            pool,
            sqlx::query_scalar(sqlx::AssertSqlSafe(query))
                .bind(num as i64)
                .fetch_all(pool)
                .await?,
        )
        .await?;
        result.reverse();
        Ok(result)
    }
    pub async fn recent_assistant_sections(
        pool: &SqlitePool,
        num: usize,
    ) -> Result<(Vec<Self>, Option<Self>)> {
        let query = format!(
            "SELECT message_id FROM messages WHERE role='assistant' AND {VISIBLE} ORDER BY seq DESC LIMIT ?"
        );
        let mut recent = rows(
            pool,
            sqlx::query_scalar(sqlx::AssertSqlSafe(query))
                .bind(num as i64)
                .fetch_all(pool)
                .await?,
        )
        .await?;
        recent.reverse();
        let query = format!(
            "SELECT message_id FROM messages WHERE {VISIBLE} AND message_id IN (SELECT message_id FROM message_answers) ORDER BY seq DESC LIMIT 1"
        );
        let last: Option<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(query))
            .fetch_optional(pool)
            .await?;
        let final_answer = if let Some(id) = last {
            Some(records::load(pool, &id).await?)
        } else {
            None
        };
        Ok((recent, final_answer))
    }
    pub async fn query(
        pool: &SqlitePool,
        cond: QueryConversationReq,
    ) -> Result<QueryConversationResp> {
        Self::page(pool, cond.effective_limit(), cond.cursor.as_deref(), false).await
    }
    pub async fn query_latest(pool: &SqlitePool, limit: usize) -> Result<QueryConversationResp> {
        Self::page(pool, limit, None, true).await
    }
    pub async fn query_before(
        pool: &SqlitePool,
        cursor: &str,
        limit: usize,
    ) -> Result<QueryConversationResp> {
        Self::page(pool, limit, Some(cursor), true).await
    }
    /// Compose a live view inside one read snapshot with preview::page_on.
    pub async fn query_latest_on(
        connection: &mut SqliteConnection,
        limit: usize,
    ) -> Result<QueryConversationResp> {
        Self::page_on(connection, limit, None, true).await
    }
    async fn page(
        pool: &SqlitePool,
        limit: usize,
        cursor: Option<&str>,
        desc: bool,
    ) -> Result<QueryConversationResp> {
        let mut tx = pool.begin().await?;
        let page = Self::page_on(&mut tx, limit, cursor, desc).await?;
        tx.commit().await?;
        Ok(page)
    }
    async fn page_on(
        connection: &mut SqliteConnection,
        limit: usize,
        cursor: Option<&str>,
        desc: bool,
    ) -> Result<QueryConversationResp> {
        use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
        let limit = limit.clamp(1, QueryConversationReq::MAX_LIMIT);
        let snapshot = snapshot_on(connection).await?;
        let cursor = cursor
            .map(|value| -> Result<PageCursor> {
                Ok(serde_json::from_slice(&URL_SAFE_NO_PAD.decode(value)?)?)
            })
            .transpose()?;
        let (anchor, upper) = if let Some(cursor) = cursor {
            anyhow::ensure!(
                cursor.session == snapshot.session_id
                    && cursor.generation == snapshot.generation
                    && cursor.history == snapshot.history_revision
                    && cursor.desc == desc
                    && cursor.filter == "effective:v1",
                "resync_required: conversation cursor is stale or belongs to another query"
            );
            (cursor.anchor, cursor.upper)
        } else {
            (if desc { i64::MAX } else { 0 }, snapshot.upper_seq)
        };
        let mut query = QueryBuilder::<Sqlite>::new(format!(
            "SELECT message_id FROM messages WHERE {VISIBLE} AND seq<="
        ));
        query
            .push_bind(upper)
            .push(if desc { " AND seq<" } else { " AND seq>" })
            .push_bind(anchor);
        query
            .push(if desc {
                " ORDER BY seq DESC LIMIT "
            } else {
                " ORDER BY seq ASC LIMIT "
            })
            .push_bind((limit + 1) as i64);
        let ids = query
            .build_query_scalar::<String>()
            .fetch_all(&mut *connection)
            .await?;
        let has_more = ids.len() > limit;
        let mut items = vec![];
        for id in ids.into_iter().take(limit) {
            items.push(records::load_on(connection, &id).await?);
        }
        if desc {
            items.reverse();
        }
        let next_cursor = if has_more {
            let anchor = if desc { items.first() } else { items.last() }.unwrap().id;
            Some(URL_SAFE_NO_PAD.encode(serde_json::to_vec(&PageCursor {
                session: snapshot.session_id.clone(),
                generation: snapshot.generation.clone(),
                history: snapshot.history_revision,
                upper,
                anchor,
                desc,
                filter: "effective:v1".into(),
            })?))
        } else {
            None
        };
        let tool_results =
            results_on(connection, &items.iter().map(|m| m.id).collect::<Vec<_>>()).await?;
        let run = super::run::latest_on(connection).await?;
        Ok(QueryConversationResp {
            run,
            snapshot,
            tool_results,
            pagination: CursorPaginationMeta {
                next_cursor,
                count: items.len(),
                has_more,
            },
            items,
        })
    }
    pub async fn query_by_ids(pool: &SqlitePool, ids: &[i64]) -> Result<Vec<Self>> {
        if ids.is_empty() {
            return Ok(vec![]);
        }
        let mut query = QueryBuilder::<Sqlite>::new(format!(
            "SELECT message_id FROM messages WHERE {VISIBLE} AND seq IN ("
        ));
        let mut values = query.separated(",");
        for id in ids {
            values.push_bind(id);
        }
        values.push_unseparated(") ORDER BY seq");
        rows(
            pool,
            query.build_query_scalar::<String>().fetch_all(pool).await?,
        )
        .await
    }
    pub async fn find_tool_result(
        pool: &SqlitePool,
        start: i64,
        wire: &str,
    ) -> Result<Option<Self>> {
        let ids:Vec<String>=sqlx::query_scalar("SELECT r.result_message_id FROM tool_result_index r JOIN call_index c ON c.message_id=r.call_message_id AND c.content_index=r.call_content_index JOIN messages m ON m.message_id=c.message_id WHERE m.seq=? AND c.wire_call_id=?").bind(start).bind(wire).fetch_all(pool).await?;
        anyhow::ensure!(
            ids.len() <= 1,
            "ambiguous call occurrence; a content position is required"
        );
        if let Some(id) = ids.first() {
            Ok(Some(records::load(pool, id).await?))
        } else {
            Ok(None)
        }
    }
    pub async fn find_tool_results(
        pool: &SqlitePool,
        calls: &[(i64, usize)],
    ) -> Result<HashMap<(i64, usize), Self>> {
        let mut tx = pool.begin().await?;
        let mut results = results_on(
            &mut tx,
            &calls.iter().map(|(seq, _)| *seq).collect::<Vec<_>>(),
        )
        .await?;
        results.retain(|key, _| calls.contains(key));
        tx.commit().await?;
        Ok(results)
    }
    pub async fn query_entries(pool: &SqlitePool, ids: &[i64]) -> Result<QueryConversationResp> {
        let mut tx = pool.begin().await?;
        let snapshot = snapshot_on(&mut tx).await?;
        let mut expanded = ids.to_vec();
        // Feedback invalidates its exact owning assistant, even outside the
        // latest page. No nearby-row or wire-ID heuristic is involved.
        for id in ids {
            let owners:Vec<i64>=sqlx::query_scalar("SELECT m.seq FROM tool_result_index r JOIN messages m ON m.message_id=r.call_message_id JOIN messages result ON result.message_id=r.result_message_id WHERE result.seq=?").bind(id).fetch_all(&mut *tx).await?;
            expanded.extend(owners);
        }
        expanded.sort_unstable();
        expanded.dedup();
        let mut items = vec![];
        for seq in &expanded {
            let query = format!("SELECT message_id FROM messages WHERE seq=? AND {VISIBLE}");
            let id: Option<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(query))
                .bind(seq)
                .fetch_optional(&mut *tx)
                .await?;
            if let Some(id) = id {
                items.push(records::load_on(&mut tx, &id).await?);
            }
        }
        let tool_results = results_on(&mut tx, &expanded).await?;
        let run = super::run::latest_on(&mut tx).await?;
        tx.commit().await?;
        Ok(QueryConversationResp {
            run,
            snapshot,
            tool_results,
            pagination: CursorPaginationMeta {
                next_cursor: None,
                count: items.len(),
                has_more: false,
            },
            items,
        })
    }
}
pub async fn results_on(
    connection: &mut sqlx::SqliteConnection,
    sequences: &[i64],
) -> Result<HashMap<(i64, usize), ConversationData>> {
    let mut result = HashMap::new();
    if sequences.is_empty() {
        return Ok(result);
    }
    let mut query = QueryBuilder::<Sqlite>::new(
        "SELECT m.seq,c.content_index,r.result_message_id FROM tool_result_index r JOIN call_index c ON c.message_id=r.call_message_id AND c.content_index=r.call_content_index JOIN messages m ON m.message_id=c.message_id WHERE m.seq IN (",
    );
    let mut values = query.separated(",");
    for seq in sequences {
        values.push_bind(seq);
    }
    values.push_unseparated(")");
    for row in query.build().fetch_all(&mut *connection).await? {
        let id: String = row.get(2);
        result.insert(
            (row.get(0), row.get::<i64, _>(1) as usize),
            records::load_on(connection, &id).await?,
        );
    }
    Ok(result)
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdoptedContext {
    pub snapshot: ConversationSnapshot,
    pub epoch: i64,
    pub revision: i64,
    pub messages: Vec<dolores_core::agent::RecordedMessage>,
}
/// Retrieve what a specific request adopted, independently of chronological
/// rows belonging to the same epoch (which can include unadopted observations).
pub async fn request_context(pool: &SqlitePool, run: &str, step: usize) -> Result<AdoptedContext> {
    let mut tx = pool.begin().await?;
    let snapshot = snapshot_on(&mut tx).await?;
    let (epoch, revision): (i64, i64) = sqlx::query_as(
        "SELECT epoch,context_revision FROM request_manifests WHERE run_id=? AND step=?",
    )
    .bind(run)
    .bind(step as i64)
    .fetch_one(&mut *tx)
    .await?;
    let reset_at:i64=sqlx::query_scalar("SELECT COALESCE(MAX(c.commit_seq),0) FROM commits c,json_each(c.facts_json) j WHERE json_extract(j.value,'$.fact')='messages_applied' AND json_extract(j.value,'$.reset')=1 AND json_extract(j.value,'$.version')<=?").bind(revision).fetch_one(&mut *tx).await?;
    let commits: Vec<String> = sqlx::query_scalar(
        "SELECT facts_json FROM commits WHERE commit_seq>=? ORDER BY commit_seq",
    )
    .bind(reset_at)
    .fetch_all(&mut *tx)
    .await?;
    let mut refs = vec![];
    let mut reached = 0;
    'commits: for value in commits {
        for fact in serde_json::from_str::<Vec<serde_json::Value>>(&value)? {
            if fact["fact"] != "messages_applied" {
                continue;
            }
            let version = fact["version"].as_i64().unwrap_or(0);
            if version > revision {
                break 'commits;
            }
            if fact["reset"].as_bool() == Some(true) {
                refs.clear();
            }
            for record in fact["messages"].as_array().into_iter().flatten() {
                let id = record["$message"]
                    .as_str()
                    .or_else(|| record["$archived_message"].as_str())
                    .ok_or_else(|| anyhow::anyhow!("invalid adopted message reference"))?;
                refs.push(id.to_string());
            }
            reached = version;
        }
    }
    anyhow::ensure!(
        reached == revision,
        "adopted context revision is unavailable"
    );
    let mut messages = vec![];
    for id in refs {
        messages.push(records::load_record_on(&mut tx, &id).await?);
    }
    tx.commit().await?;
    Ok(AdoptedContext {
        snapshot,
        epoch,
        revision,
        messages,
    })
}

/// Every admitted attempt for one call occurrence, including late evidence.
pub async fn call_execution_ids(pool: &SqlitePool, seq: i64, index: usize) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar("SELECT w.work_id FROM work_call_index w JOIN messages m ON m.message_id=w.call_message_id JOIN work_records r ON r.work_id=w.work_id WHERE m.seq=? AND w.call_content_index=? ORDER BY r.planned_commit_seq").bind(seq).bind(index as i64).fetch_all(pool).await?)
}
