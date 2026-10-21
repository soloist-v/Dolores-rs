// 主要实现CRUD (insert/upsert 已合并进 database::model 的 Table::upsert 实现)

use crate::database::model::{ConversationData, rows_to_conversation_data};
use crate::domain::request::QueryConversationReq;
use crate::domain::response::{CursorPaginationMeta, QueryConversationResp};
use rig_core::completion::Message;
use rig_core::message::UserContent;
use serde_json::Value;
use sqlx::{QueryBuilder, Sqlite, SqlitePool};
use std::collections::{BTreeSet, HashMap};

impl ConversationData {
    /// Returns all messages for `epoch`, ordered oldest-first. When `epoch`
    /// is `None`, resolves to the latest (highest) epoch recorded in the
    /// table, which is what context recovery should restore from.
    ///
    /// On its way out, this also performs an *in-place* tail truncation:
    /// the streaming runtime marks the final row of every successful model
    /// turn with `ext_data.is_end = true`, so a tail that lacks that marker
    /// is a half-written turn left behind by an abnormal exit. Such tails
    /// are deleted (including the stale assistant message that the runtime
    /// had already flagged with `is_end_assistant_message = true` plus
    /// everything that came after it) before the rows are returned, so
    /// callers rebuilding an `AgentContext` never feed the model its own
    /// truncated thought stream.
    pub async fn get_epoch(pool: &SqlitePool, epoch: Option<usize>) -> anyhow::Result<Vec<Self>> {
        let epoch = match epoch {
            Some(epoch) => epoch,
            None => {
                let latest: Option<i64> = sqlx::query_scalar("SELECT MAX(epoch) FROM messages")
                    .fetch_one(pool)
                    .await?;
                let Some(latest) = latest else {
                    return Ok(Vec::new());
                };
                latest.max(0) as usize
            }
        };
        let rows = sqlx::query(
            r#"
            SELECT id, ts, epoch, run_id, message_json, message_type, user_content_type,
                   assistant_content_type, synthetic_by, is_final_response, ext_data
            FROM messages
            WHERE epoch = ?
            ORDER BY id ASC
            "#,
        )
        .bind(epoch as i64)
        .fetch_all(pool)
        .await?;
        let messages = rows_to_conversation_data(pool, rows).await?;
        // Drop the half-written tail (if any) *before* returning. We pass
        // the snapshot we just read so the truncation decision is made
        // against exactly the rows we are about to hand back; the next
        // SELECT below will then re-read whatever survived, so callers
        // never see a tail the function decided was unsalvageable.
        let removed = Self::truncate_incomplete_tail(pool, &messages).await?;
        if removed == 0 {
            // Fast path: nothing was deleted and the original snapshot
            // is already in memory, no need to round-trip through SQL.
            return Ok(messages);
        }
        let rows = sqlx::query(
            r#"
            SELECT id, ts, epoch, run_id, message_json, message_type, user_content_type,
                   assistant_content_type, synthetic_by, is_final_response, ext_data
            FROM messages
            WHERE epoch = ?
            ORDER BY id ASC
            "#,
        )
        .bind(epoch as i64)
        .fetch_all(pool)
        .await?;
        rows_to_conversation_data(pool, rows).await
    }

    /// Detect a half-written tail and delete it. Returns the number of
    /// rows removed. No-op when the tail is already complete.
    ///
    /// "Complete" means one of:
    ///   - the table is empty,
    ///   - the last row is a *real* user message (i.e. `synthetic_by IS
    ///     NULL` — synthetic messages come from the agent's tool pipeline
    ///     and we treat them like assistant content), or
    ///   - the last row carries `ext_data.is_end = true`, which the
    ///     runtime writes after the final assistant content has fully
    ///     streamed and any tool results have been logged.
    ///
    /// When the tail is *incomplete*, we delete from the most recent
    /// assistant row flagged with `is_end_assistant_message = true`
    /// through the end of the table. That row is the last *clean*
    /// assistant content; everything after it (the stale assistant
    /// draft, its tool calls, its tool results) belongs to a turn that
    /// never finished, so feeding it back to the model would just
    /// reproduce the crash.
    ///
    /// If no `is_end_assistant_message` row exists *and* the tail is
    /// incomplete, the entire epoch is treated as unsalvageable and the
    /// whole table for this epoch is removed. That's the conservative
    /// answer for an epoch that never produced even one finished turn
    /// before the process died.
    pub async fn truncate_incomplete_tail(
        pool: &SqlitePool,
        messages: &[Self],
    ) -> anyhow::Result<usize> {
        let Some(last) = messages.last() else {
            return Ok(0);
        };

        let last_is_real_user = last.message_type.as_ref() == "user"
            && last.synthetic_by.is_none()
            // A `User` row whose content is a `ToolResult` is the
            // runtime's tool-call echo, not a real human turn — treat
            // it like assistant content for tail-completeness purposes.
            && last.user_content_type.as_ref().map(AsRef::as_ref) != Some("tool_result");
        let last_is_end = last.ext_data.as_ref().and_then(|value| value.get("is_end"))
            == Some(&Value::Bool(true));
        if last_is_real_user || last_is_end {
            return Ok(0);
        }

        // The cut is anchored on the assistant row that *starts* the
        // half-written turn. We find that row by looking for the most
        // recent `is_end_assistant_message = true` row, then cutting
        // from the row immediately after it:
        //
        //   - In a clean run, every assistant row that made it to the
        //     DB is flagged, so the row right after the last flagged
        //     row is the first row of the new turn.
        //   - In an abnormal exit, the half-written turn's assistant
        //     row is *not* flagged (the process died before the marker
        //     was written), so it is exactly the row right after the
        //     last flagged row — which is what we want to drop.
        //
        // When no flagged row exists at all (a brand-new epoch where
        // the very first turn never finished), we drop the whole
        // table for the epoch.
        let last_flagged_idx = messages.iter().rposition(|m| {
            m.message_type.as_ref() == "assistant"
                && m.ext_data
                    .as_ref()
                    .and_then(|value| value.get("is_end_assistant_message"))
                    == Some(&Value::Bool(true))
        });

        let cut_id = match last_flagged_idx {
            // The last flagged assistant row is the start of the
            // half-written turn. We drop that row plus everything
            // after it, because the row itself was written before
            // the model call had finished streaming and the rows
            // after it (tool calls, tool results) all reference that
            // half-built turn. Keeping the row would re-feed the
            // model its own truncated output the next time it picks
            // up the conversation.
            Some(idx) => messages[idx].id,
            None => {
                // No assistant row carries the marker — the whole
                // epoch is suspect. Anchor on the *first* row of the
                // epoch so we delete the entire table for it.
                messages.first().map(|m| m.id).unwrap_or(last.id)
            }
        };

        let result = sqlx::query("DELETE FROM messages WHERE id >= ?")
            .bind(cut_id)
            .execute(pool)
            .await?;
        let removed = result.rows_affected() as usize;
        if removed > 0 {
            // Surface the truncation loudly — it's destructive and
            // we'd rather debug a noisy log than a silently shortened
            // context.
            crate::error!(
                "[get_epoch] truncated {} incomplete tail row(s) from id={} (epoch={:?})",
                removed,
                cut_id,
                last.epoch
            );
        }
        Ok(removed)
    }

    /// Return the most recent `num` user messages, oldest-first.
    ///
    /// "Recent" is defined by `id` (which is `AUTOINCREMENT` for
    /// `messages`, so it matches insertion order); we order descending
    /// in SQL and then reverse so the caller receives the natural
    /// oldest-first ordering.
    ///
    /// Synthetic user messages — those produced by the agent's tool
    /// pipeline rather than typed by a real user — are excluded
    /// (`synthetic_by IS NULL`). Recovery context wants anchors from
    /// the actual human, so e.g. tool-result reminders and tool
    /// continuations shouldn't count toward the "last 3 inputs" window.
    pub async fn recent_user_inputs(pool: &SqlitePool, num: usize) -> anyhow::Result<Vec<Self>> {
        let rows = sqlx::query(
            r#"
            SELECT id, ts, epoch, run_id, message_json, message_type, user_content_type,
                   assistant_content_type, synthetic_by, is_final_response, ext_data
            FROM messages
            WHERE message_type = 'user' AND synthetic_by IS NULL
            ORDER BY id DESC
            LIMIT ?
            "#,
        )
        .bind(num as i64)
        .fetch_all(pool)
        .await?;
        let mut out = rows_to_conversation_data(pool, rows).await?;
        out.reverse();
        Ok(out)
    }
    /// Return `(recent_assistant_messages, final_answer)` where the
    /// first element is the most recent `num` assistant messages in
    /// oldest-first order, and the second is the most recent assistant
    /// message flagged as the final response for the task, if any.
    ///
    /// A "final answer" is an assistant message with
    /// `is_final_response = 1`; we look it up independently because
    /// recovery context wants the final answer even if it falls
    /// outside the recent `num`-message window.
    pub async fn recent_assistant_sections(
        pool: &SqlitePool,
        num: usize,
    ) -> anyhow::Result<(Vec<Self>, Option<Self>)> {
        let rows = sqlx::query(
            r#"
            SELECT id, ts, epoch, run_id, message_json, message_type, user_content_type,
                   assistant_content_type, synthetic_by, is_final_response, ext_data
            FROM messages
            WHERE message_type = 'assistant'
            ORDER BY id DESC
            LIMIT ?
            "#,
        )
        .bind(num as i64)
        .fetch_all(pool)
        .await?;
        let mut recent = rows_to_conversation_data(pool, rows).await?;
        recent.reverse();
        let final_row = sqlx::query(
            r#"
            SELECT id, ts, epoch, run_id, message_json, message_type, user_content_type,
                   assistant_content_type, synthetic_by, is_final_response, ext_data
            FROM messages
            WHERE message_type = 'assistant' AND is_final_response = 1
            ORDER BY id DESC
            LIMIT 1
            "#,
        )
        .fetch_optional(pool)
        .await?;
        let final_answer = match final_row {
            Some(row) => rows_to_conversation_data(pool, vec![row]).await?.pop(),
            None => None,
        };
        Ok((recent, final_answer))
    }

    pub async fn query(
        pool: &SqlitePool,
        cond: QueryConversationReq,
    ) -> anyhow::Result<QueryConversationResp> {
        let limit = cond.effective_limit();
        let cursor_id = cond.cursor_id();
        let rows = sqlx::query(
            r#"
            SELECT id, ts, epoch, run_id, message_json, message_type, user_content_type,
                   assistant_content_type, synthetic_by, is_final_response, ext_data
            FROM messages
            WHERE id > ?
            ORDER BY id ASC
            LIMIT ?
            "#,
        )
        .bind(cursor_id)
        .bind((limit + 1) as i64)
        .fetch_all(pool)
        .await?;
        let has_more = rows.len() > limit;
        let items = rows_to_conversation_data(pool, rows.into_iter().take(limit).collect()).await?;
        let count = items.len();
        let next_cursor = if has_more {
            items.last().map(|item| item.id.to_string())
        } else {
            None
        };

        Ok(QueryConversationResp {
            items,
            pagination: CursorPaginationMeta {
                next_cursor,
                count,
                has_more,
            },
        })
    }

    /// Return the newest `limit` conversation rows, oldest-first.
    ///
    /// The regular [`query`] method is intentionally an "after cursor"
    /// query and therefore starts at the beginning when no cursor is given.
    /// Timeline views, however, must open at the tail of a conversation so
    /// the most recent response is visible immediately. Keep that direction
    /// explicit instead of overloading the meaning of `cursor`.
    pub async fn query_latest(
        pool: &SqlitePool,
        limit: usize,
    ) -> anyhow::Result<QueryConversationResp> {
        let limit = limit.clamp(1, QueryConversationReq::MAX_LIMIT);
        let rows = sqlx::query(
            r#"
            SELECT id, ts, epoch, run_id, message_json, message_type, user_content_type,
                   assistant_content_type, synthetic_by, is_final_response, ext_data
            FROM messages
            ORDER BY id DESC
            LIMIT ?
            "#,
        )
        .bind((limit + 1) as i64)
        .fetch_all(pool)
        .await?;
        let has_more = rows.len() > limit;
        let mut items =
            rows_to_conversation_data(pool, rows.into_iter().take(limit).collect()).await?;
        items.reverse();
        let count = items.len();
        let next_cursor = if has_more {
            items.first().map(|item| item.id.to_string())
        } else {
            None
        };
        Ok(QueryConversationResp {
            items,
            pagination: CursorPaginationMeta {
                next_cursor,
                count,
                has_more,
            },
        })
    }

    /// Return up to `limit` rows older than `before_id`, oldest-first.
    ///
    /// This is the counterpart to [`query_latest`] used when the renderer
    /// reaches the top of a timeline. The SQL orders newest-to-oldest so we
    /// can efficiently take the tail, then reverses the page before handing
    /// it to callers. The cursor is exclusive, preventing boundary rows from
    /// being fetched twice.
    pub async fn query_before(
        pool: &SqlitePool,
        before_id: i64,
        limit: usize,
    ) -> anyhow::Result<QueryConversationResp> {
        let limit = limit.clamp(1, QueryConversationReq::MAX_LIMIT);
        let rows = sqlx::query(
            r#"
            SELECT id, ts, epoch, run_id, message_json, message_type, user_content_type,
                   assistant_content_type, synthetic_by, is_final_response, ext_data
            FROM messages
            WHERE id < ?
            ORDER BY id DESC
            LIMIT ?
            "#,
        )
        .bind(before_id)
        .bind((limit + 1) as i64)
        .fetch_all(pool)
        .await?;
        let has_more = rows.len() > limit;
        let mut items =
            rows_to_conversation_data(pool, rows.into_iter().take(limit).collect()).await?;
        items.reverse();
        let count = items.len();
        let next_cursor = if has_more {
            items.first().map(|item| item.id.to_string())
        } else {
            None
        };
        Ok(QueryConversationResp {
            items,
            pagination: CursorPaginationMeta {
                next_cursor,
                count,
                has_more,
            },
        })
    }

    /// Return the requested conversation rows in persisted order.
    ///
    /// Data-change notifications identify committed rows by id. Loading those
    /// rows directly lets renderers reconcile the affected projections without
    /// replacing an already paged historical window with a fixed-size tail.
    pub async fn query_by_ids(pool: &SqlitePool, ids: &[i64]) -> anyhow::Result<Vec<Self>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }

        let mut query = QueryBuilder::<Sqlite>::new(
            r#"
            SELECT id, ts, epoch, run_id, message_json, message_type, user_content_type,
                   assistant_content_type, synthetic_by, is_final_response, ext_data
            FROM messages
            WHERE id IN (
            "#,
        );
        let mut separated = query.separated(", ");
        for id in ids {
            separated.push_bind(id);
        }
        separated.push_unseparated(") ORDER BY id ASC");

        let rows = query.build().fetch_all(pool).await?;
        rows_to_conversation_data(pool, rows).await
    }

    pub async fn find_tool_result(
        pool: &SqlitePool,
        start_id: i64,
        tool_call_id: &str,
    ) -> anyhow::Result<Option<Self>> {
        // The tool-result message is a `Message::User` whose every content
        // piece is `UserContent::ToolResult`. The runtime inserts it
        // immediately after the assistant message that issued the
        // `ToolCall`, so we only need to scan rows with `id > start_id`.
        //
        // SQLite's `user_content_type` column is `tool_result` whenever
        // the message exists purely to deliver a tool response back to
        // the model — that is exactly the candidate set we care about,
        // and it lets us filter without parsing `message_json` first.
        let rows = sqlx::query(
            r#"
            SELECT id, ts, epoch, run_id, message_json, message_type, user_content_type,
                   assistant_content_type, synthetic_by, is_final_response, ext_data
            FROM messages
            WHERE id > ?
              AND message_type = 'user'
              AND user_content_type = 'tool_result'
            ORDER BY id ASC
            LIMIT ?
            "#,
        )
        .bind(start_id)
        // Tool-result messages are inserted in the same order as their
        // tool calls were issued, so the matching row is usually the very
        // next one. Bound the scan so a malformed stream (or an
        // accidentally-skipped `user_content_type`) can't blow up memory;
        // 64 covers any realistic parallel-batch + tool-result fan-in.
        .bind(64_i64)
        .fetch_all(pool)
        .await?;

        let candidates = rows_to_conversation_data(pool, rows).await?;
        for row in candidates {
            let Message::User { content, .. } = &row.message else {
                continue;
            };
            // The schema says `user_content_type == tool_result` here,
            // but assert it anyway so a stray multi-piece user message
            // (text + tool_result) that got mis-tagged can't surface the
            // wrong content.
            let mut matched = false;
            for piece in content.iter() {
                match piece {
                    UserContent::ToolResult(result) if result.call.as_str() == tool_call_id => {
                        matched = true;
                        break;
                    }
                    UserContent::ToolResult(_) => {
                        // Different tool_call_id in the same row — keep
                        // scanning the other pieces; we only return when
                        // the id matches exactly.
                    }
                    _ => {
                        // A non-ToolResult piece mixed in means the row
                        // isn't a pure tool-result echo; bail out so we
                        // don't accidentally surface text + tool-result
                        // hybrids.
                        matched = false;
                        break;
                    }
                }
            }
            if matched {
                return Ok(Some(row));
            }
        }
        Ok(None)
    }

    /// Resolve tool results for a batch of assistant-side calls.
    ///
    /// Each tuple contains `(assistant_row_id, tool_call_id, epoch, run_id)`.
    /// Results are scoped to the same run and epoch, then matched to the
    /// nearest preceding assistant row. This keeps paged timeline hydration
    /// to one database query and avoids relying on the result row being in
    /// the same page as its tool call.
    pub async fn find_tool_results(
        pool: &SqlitePool,
        tool_calls: &[(i64, String, i64, String)],
    ) -> anyhow::Result<HashMap<(i64, String), Self>> {
        if tool_calls.is_empty() {
            return Ok(HashMap::new());
        }

        let run_epochs = tool_calls
            .iter()
            .map(|(_, _, epoch, run_id)| (*epoch, run_id.clone()))
            .collect::<BTreeSet<_>>();
        let mut query = QueryBuilder::<Sqlite>::new(
            r#"
            SELECT id, ts, epoch, run_id, message_json, message_type, user_content_type,
                   assistant_content_type, synthetic_by, is_final_response, ext_data
            FROM messages
            WHERE message_type = 'user'
              AND user_content_type = 'tool_result'
              AND (
            "#,
        );
        for (index, (epoch, run_id)) in run_epochs.iter().enumerate() {
            if index > 0 {
                query.push(" OR ");
            }
            query
                .push("(epoch = ")
                .push_bind(*epoch)
                .push(" AND run_id = ")
                .push_bind(run_id)
                .push(")");
        }
        query.push(") ORDER BY id ASC");

        let rows = query.build().fetch_all(pool).await?;
        let candidates = rows_to_conversation_data(pool, rows).await?;
        let mut resolved = HashMap::new();
        for row in candidates {
            let Message::User { content, .. } = &row.message else {
                continue;
            };
            for piece in content.iter() {
                let UserContent::ToolResult(result) = piece else {
                    continue;
                };
                let Some((assistant_id, _, _, _)) = tool_calls
                    .iter()
                    .filter(|(assistant_id, call_id, epoch, run_id)| {
                        *assistant_id < row.id
                            && call_id.as_str() == result.call.as_str()
                            && *epoch == row.epoch
                            && run_id == &row.run_id
                    })
                    .max_by_key(|(assistant_id, _, _, _)| *assistant_id)
                else {
                    continue;
                };
                resolved.insert((*assistant_id, result.call.to_string()), row.clone());
            }
        }
        Ok(resolved)
    }

    /// Atomically merges an object into one row's `ext_data` using SQLite's
    /// RFC 7396 `json_patch`. Nested objects merge, arrays replace, and null
    /// removes a key. Returns `0` when `id` does not exist.
    pub async fn update_ext_data(pool: &SqlitePool, id: i64, patch: Value) -> anyhow::Result<i64> {
        anyhow::ensure!(patch.is_object(), "ext_data patch must be a JSON object");
        let patch = serde_json::to_string(&patch)?;
        let updated = sqlx::query_scalar(
            r#"
            UPDATE messages
            SET ext_data = json_patch(COALESCE(ext_data, '{}'), ?)
            WHERE id = ?
            RETURNING id
            "#,
        )
        .bind(patch)
        .bind(id)
        .fetch_optional(pool)
        .await?;
        Ok(updated.unwrap_or(0))
    }

    /// Atomically merges an object into the most recently inserted row's
    /// `ext_data`. Returns `0` when the table is empty.
    pub async fn update_last_ext_data(pool: &SqlitePool, patch: Value) -> anyhow::Result<i64> {
        anyhow::ensure!(patch.is_object(), "ext_data patch must be a JSON object");
        let patch = serde_json::to_string(&patch)?;
        let updated = sqlx::query_scalar(
            r#"
            UPDATE messages
            SET ext_data = json_patch(COALESCE(ext_data, '{}'), ?)
            WHERE id = (SELECT id FROM messages ORDER BY id DESC LIMIT 1)
            RETURNING id
            "#,
        )
        .bind(patch)
        .fetch_optional(pool)
        .await?;
        Ok(updated.unwrap_or(0))
    }

    /// Clears one row's `ext_data` back to SQL NULL.
    pub async fn clear_ext_data(pool: &SqlitePool, id: i64) -> anyhow::Result<i64> {
        let updated =
            sqlx::query_scalar("UPDATE messages SET ext_data = NULL WHERE id = ? RETURNING id")
                .bind(id)
                .fetch_optional(pool)
                .await?;
        Ok(updated.unwrap_or(0))
    }

    /// Clears the most recently inserted row's `ext_data` back to SQL NULL.
    pub async fn clear_last_ext_data(pool: &SqlitePool) -> anyhow::Result<i64> {
        let updated = sqlx::query_scalar(
            r#"
            UPDATE messages
            SET ext_data = NULL
            WHERE id = (SELECT id FROM messages ORDER BY id DESC LIMIT 1)
            RETURNING id
            "#,
        )
        .fetch_optional(pool)
        .await?;
        Ok(updated.unwrap_or(0))
    }

    /// Drop the anchor row `start_id` and every conversation row after
    /// it, then return what survives in the same epoch.
    ///
    /// `start_id` must be the `id` of a *real* user-input message (not
    /// a synthetic tool-result echo or anything the agent runtime
    /// inserted). The semantics are "the user wants everything from
    /// `start_id` onward discarded" — both the user's own re-issued
    /// prompt and any half-written response the runtime may have
    /// already started producing for it. This is the manual escape
    /// hatch for the case where [`Self::truncate_incomplete_tail`] (which
    /// only ever runs at the top of [`Self::get_epoch`] and only ever
    /// cuts at the most recent `is_end_assistant_message` marker) isn't
    /// enough — typically because the user wants to back out of an
    /// answer *before* the runtime has even produced the half-written
    /// assistant row that `truncate_incomplete_tail` would anchor on.
    ///
    /// Side effects, on top of the obvious `DELETE`:
    ///  - Validates that `start_id` actually points at a row in the
    ///    table. A stale id (e.g. the row was already removed by an
    ///    earlier truncate) returns an empty `Vec` rather than running
    ///    a destructive `DELETE` with an unbounded upper bound.
    ///  - Does NOT stamp `ext_data.is_end` on anything: the anchor
    ///    row it would have stamped is gone, and the new tail is
    ///    whatever clean turn was running before the dropped prompt.
    pub async fn truncate_last(pool: &SqlitePool, start_id: i64) -> anyhow::Result<Vec<Self>> {
        // Anchor validation: confirm `start_id` is a real user-input
        // row (not a synthetic tool-result echo, not anything the
        // runtime inserted on the agent's behalf). We read the few
        // columns we need to classify it; if anything looks wrong we
        // bail out before running a destructive DELETE. The contract
        // is "drop everything from `start_id` onward, including the
        // anchor itself" — re-issuing on top of an assistant or
        // tool-result row would produce a malformed conversation,
        // which is worse than just refusing.
        let anchor: Option<(i64, String, Option<String>, Option<String>)> = sqlx::query_as(
            r#"
            SELECT epoch, message_type, user_content_type, synthetic_by
            FROM messages
            WHERE id = ?
            "#,
        )
        .bind(start_id)
        .fetch_optional(pool)
        .await?;
        let Some((epoch, message_type, user_content_type, synthetic_by)) = anchor else {
            return Ok(Vec::new());
        };
        let is_real_user_input = message_type == "user"
            && synthetic_by.is_none()
            && user_content_type.as_deref() != Some("tool_result");
        if !is_real_user_input {
            anyhow::bail!(
                "truncate_last: start_id={} is not a real user-input message \
                 (message_type={:?}, user_content_type={:?}, synthetic_by={:?})",
                start_id,
                message_type,
                user_content_type,
                synthetic_by
            );
        }

        let result = sqlx::query("DELETE FROM messages WHERE id >= ?")
            .bind(start_id)
            .execute(pool)
            .await?;
        let removed = result.rows_affected();
        if removed > 0 {
            crate::error!(
                "[truncate_last] dropped {} row(s) from id={} onward (inclusive)",
                removed,
                start_id
            );
        }

        let rows = sqlx::query(
            r#"
            SELECT id, ts, epoch, run_id, message_json, message_type, user_content_type,
                   assistant_content_type, synthetic_by, is_final_response, ext_data
            FROM messages
            WHERE epoch = ?
            ORDER BY id ASC
            "#,
        )
        .bind(epoch)
        .fetch_all(pool)
        .await?;
        rows_to_conversation_data(pool, rows).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::crud::open_sqlite_pool;
    use crate::database::model::Table;
    use chrono::Utc;
    use rig_core::completion::{AssistantContent, Message};
    use rig_core::message::{Text, ToolCallId, ToolResult, ToolResultContent, UserContent};
    use serde_json::json;

    async fn test_pool(dir: &std::path::Path) -> SqlitePool {
        let pool = open_sqlite_pool(&dir.join("conversation.sqlite"))
            .await
            .unwrap();
        ConversationData::create_schema(&pool).await.unwrap();
        pool
    }

    async fn insert_user(pool: &SqlitePool, text: &str) -> i64 {
        ConversationData::from_message(
            Utc::now(),
            0,
            "test-run",
            Message::user(text),
            None,
            false,
            None,
        )
        .upsert(pool)
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn query_returns_first_page_and_next_cursor() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let first = insert_user(&pool, "first").await;
        let second = insert_user(&pool, "second").await;
        let third = insert_user(&pool, "third").await;

        let page = ConversationData::query(
            &pool,
            QueryConversationReq {
                session_id: "session".to_string(),
                limit: Some(2),
                cursor: None,
            },
        )
        .await
        .unwrap();

        assert_eq!(
            page.items.iter().map(|item| item.id).collect::<Vec<_>>(),
            vec![first, second]
        );
        assert_eq!(page.pagination.count, 2);
        assert!(page.pagination.has_more);
        assert_eq!(page.pagination.next_cursor, Some(second.to_string()));

        let next_cursor_id: Option<i64> = page
            .pagination
            .next_cursor
            .as_deref()
            .and_then(|s| s.parse().ok());

        let page = ConversationData::query(
            &pool,
            QueryConversationReq {
                session_id: "session".to_string(),
                limit: Some(2),
                cursor: next_cursor_id,
            },
        )
        .await
        .unwrap();

        assert_eq!(
            page.items.iter().map(|item| item.id).collect::<Vec<_>>(),
            vec![third]
        );
        assert_eq!(page.pagination.count, 1);
        assert!(!page.pagination.has_more);
        assert_eq!(page.pagination.next_cursor, None);
    }

    #[tokio::test]
    async fn query_clamps_negative_cursor_to_zero() {
        // Negative cursors shouldn't arrive from well-behaved callers (i64
        // round-trips cleanly through serde), but we clamp rather than error
        // so a stray value still yields a sensible result.
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let first = insert_user(&pool, "first").await;

        let page = ConversationData::query(
            &pool,
            QueryConversationReq {
                session_id: "session".to_string(),
                limit: Some(10),
                cursor: Some(-5),
            },
        )
        .await
        .unwrap();

        assert_eq!(
            page.items.iter().map(|item| item.id).collect::<Vec<_>>(),
            vec![first]
        );
    }

    #[tokio::test]
    async fn query_latest_and_before_are_exclusive_and_ordered() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let mut ids = Vec::new();
        for index in 0..5 {
            ids.push(insert_user(&pool, &format!("message-{index}")).await);
        }

        let latest = ConversationData::query_latest(&pool, 2).await.unwrap();
        assert_eq!(
            latest.items.iter().map(|item| item.id).collect::<Vec<_>>(),
            ids[3..].to_vec()
        );
        assert!(latest.pagination.has_more);
        assert_eq!(latest.pagination.next_cursor, Some(ids[3].to_string()));

        let older = ConversationData::query_before(&pool, ids[3], 2)
            .await
            .unwrap();
        assert_eq!(
            older.items.iter().map(|item| item.id).collect::<Vec<_>>(),
            ids[1..3].to_vec()
        );
        assert!(older.pagination.has_more);
        assert_eq!(older.pagination.next_cursor, Some(ids[1].to_string()));

        let oldest = ConversationData::query_before(&pool, ids[1], 2)
            .await
            .unwrap();
        assert_eq!(
            oldest.items.iter().map(|item| item.id).collect::<Vec<_>>(),
            vec![ids[0]]
        );
        assert!(!oldest.pagination.has_more);
        assert_eq!(oldest.pagination.next_cursor, None);
    }

    #[tokio::test]
    async fn latest_and_before_walk_a_large_timeline_without_gaps() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let mut expected = Vec::new();
        for index in 0..286 {
            expected.push(insert_user(&pool, &format!("message-{index}")).await);
        }

        let mut pages = Vec::new();
        let mut page = ConversationData::query_latest(&pool, 100).await.unwrap();
        pages.push(page.items.iter().map(|item| item.id).collect::<Vec<_>>());
        while let Some(cursor) = page.pagination.next_cursor.as_deref() {
            page = ConversationData::query_before(&pool, cursor.parse().unwrap(), 100)
                .await
                .unwrap();
            pages.push(page.items.iter().map(|item| item.id).collect());
        }

        assert_eq!(
            pages.iter().map(Vec::len).collect::<Vec<_>>(),
            vec![100, 100, 86]
        );
        let mut loaded = pages.into_iter().flatten().collect::<Vec<_>>();
        loaded.sort_unstable();
        assert_eq!(loaded, expected);
        assert!(!page.pagination.has_more);
        assert_eq!(page.pagination.next_cursor, None);
    }

    #[tokio::test]
    async fn query_by_ids_deduplicates_and_orders_requested_rows() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let first = insert_user(&pool, "first").await;
        let second = insert_user(&pool, "second").await;
        let third = insert_user(&pool, "third").await;

        let rows = ConversationData::query_by_ids(&pool, &[third, first, third, 999_999])
            .await
            .unwrap();

        assert_eq!(
            rows.iter().map(|item| item.id).collect::<Vec<_>>(),
            vec![first, third]
        );
        assert!(!rows.iter().any(|item| item.id == second));
    }

    /// Insert a `Message::User` carrying a single `ToolResult` whose id
    /// matches `tool_call_id`. Mirrors how `ExecutionAgent` writes tool
    /// responses back to the conversation store.
    async fn insert_tool_result(pool: &SqlitePool, tool_call_id: &str, text: &str) -> i64 {
        let message = Message::User {
            content: vec![UserContent::ToolResult(ToolResult {
                call: ToolCallId::new_or_mint(tool_call_id),
                provider: None,
                name: "test_tool".to_string(),
                content: vec![ToolResultContent::Text(Text {
                    text: text.to_string(),
                    additional_params: None,
                })],
            })],
        };
        ConversationData::from_message(Utc::now(), 0, "test-run", message, None, false, None)
            .upsert(pool)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn find_tool_result_locates_matching_row() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;

        // Pretend a tool-call message has id `start` — the function
        // accepts the call-side message's id and only scans later
        // rows, so any earlier id is fine here.
        let start = insert_user(&pool, "before the call").await;
        let first = insert_tool_result(&pool, "call_1", "result-one").await;
        let second = insert_tool_result(&pool, "call_2", "result-two").await;

        let row = ConversationData::find_tool_result(&pool, start, "call_1")
            .await
            .unwrap()
            .expect("call_1 result should be present");
        assert_eq!(row.id, first);
        let Message::User { content } = &row.message else {
            panic!("expected user message");
        };
        match content.first() {
            Some(UserContent::ToolResult(result)) => assert_eq!(result.call.as_str(), "call_1"),
            other => panic!("expected tool result, got {other:?}"),
        }

        let row = ConversationData::find_tool_result(&pool, first, "call_2")
            .await
            .unwrap()
            .expect("call_2 result should be present after call_1's row");
        assert_eq!(row.id, second);

        let row = ConversationData::find_tool_result(&pool, start, "call_2")
            .await
            .unwrap()
            .expect("call_2 should still match when scanning from earlier");
        assert_eq!(row.id, second);
    }

    #[tokio::test]
    async fn find_tool_result_returns_none_for_unknown_id() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let start = insert_user(&pool, "before").await;
        insert_tool_result(&pool, "call_1", "result-one").await;

        let row = ConversationData::find_tool_result(&pool, start, "missing")
            .await
            .unwrap();
        assert!(row.is_none());
    }

    #[tokio::test]
    async fn find_tool_results_resolves_a_batch_by_run_and_epoch() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let assistant_id = insert_user(&pool, "before the calls").await;
        let first = insert_tool_result(&pool, "call_1", "result-one").await;
        let second = insert_tool_result(&pool, "call_2", "result-two").await;

        let rows = ConversationData::find_tool_results(
            &pool,
            &[
                (
                    assistant_id,
                    "call_1".to_string(),
                    0,
                    "test-run".to_string(),
                ),
                (
                    assistant_id,
                    "call_2".to_string(),
                    0,
                    "test-run".to_string(),
                ),
                (
                    assistant_id,
                    "missing".to_string(),
                    0,
                    "test-run".to_string(),
                ),
            ],
        )
        .await
        .unwrap();

        assert_eq!(rows[&(assistant_id, "call_1".to_string())].id, first);
        assert_eq!(rows[&(assistant_id, "call_2".to_string())].id, second);
        assert!(!rows.contains_key(&(assistant_id, "missing".to_string())));
    }

    #[tokio::test]
    async fn find_tool_result_skips_non_tool_result_rows() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let start = insert_user(&pool, "before").await;

        // Insert a row that *looks* like a tool-result carrier (user
        // message) but is actually plain user text. The SQL filter on
        // `user_content_type = 'tool_result'` should drop it, and the
        // match should still succeed when a real tool-result row comes
        // after.
        insert_user(&pool, "plain user text in between").await;
        let target = insert_tool_result(&pool, "call_x", "payload").await;

        let row = ConversationData::find_tool_result(&pool, start, "call_x")
            .await
            .unwrap()
            .expect("match should skip the in-between user text");
        assert_eq!(row.id, target);
    }

    /// Read a single column so a test can assert the row-level state
    /// without rebuilding the whole `ConversationData` hydration path.
    /// The streaming runtime relies on this column carrying JSON; if the
    /// storage layer ever drifts from a JSON string here, all callers that
    /// parse `ext_data` will start failing in production.
    async fn ext_data_for(pool: &SqlitePool, id: i64) -> Option<String> {
        sqlx::query_scalar("SELECT ext_data FROM messages WHERE id = ?")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn update_last_ext_data_merges_only_the_last_row() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let first = insert_user(&pool, "first").await;
        let second = insert_user(&pool, "second").await;
        let third = insert_user(&pool, "third").await;

        ConversationData::update_ext_data(
            &pool,
            third,
            json!({ "tool_calls": { "call_1": { "emoji": "book" } }, "keep": true }),
        )
        .await
        .unwrap();
        let patched = ConversationData::update_last_ext_data(
            &pool,
            json!({
                "is_end": true,
                "tool_calls": { "call_1": { "status": "completed" } }
            }),
        )
        .await
        .unwrap();
        assert_eq!(patched, third, "the most recent id wins");

        let patched: Value =
            serde_json::from_str(&ext_data_for(&pool, third).await.unwrap()).unwrap();
        assert_eq!(patched["is_end"], json!(true));
        assert_eq!(patched["keep"], json!(true));
        assert_eq!(patched["tool_calls"]["call_1"]["emoji"], json!("book"));
        assert_eq!(
            patched["tool_calls"]["call_1"]["status"],
            json!("completed")
        );

        // Older rows must stay untouched — the SELECT subquery is the
        // only thing anchoring the UPDATE, so a buggy implementation
        // that touched `WHERE id < <last>` would surface here.
        assert!(ext_data_for(&pool, first).await.is_none());
        assert!(ext_data_for(&pool, second).await.is_none());
    }

    #[tokio::test]
    async fn clear_ext_data_uses_explicit_apis() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let id = insert_user(&pool, "will be cleared").await;

        ConversationData::update_ext_data(&pool, id, json!({ "tmp": 1 }))
            .await
            .unwrap();
        assert!(ext_data_for(&pool, id).await.is_some());

        assert_eq!(
            ConversationData::clear_ext_data(&pool, id).await.unwrap(),
            id
        );
        assert!(ext_data_for(&pool, id).await.is_none());

        ConversationData::update_last_ext_data(&pool, json!({ "tmp": 2 }))
            .await
            .unwrap();
        assert_eq!(
            ConversationData::clear_last_ext_data(&pool).await.unwrap(),
            id
        );
        assert!(ext_data_for(&pool, id).await.is_none());
    }

    #[tokio::test]
    async fn update_last_ext_data_returns_zero_on_empty_table() {
        // No message has been inserted yet — the runtime should never
        // reach this path (the end-of-stream hook fires only after at
        // least one log), but the function must not panic and should
        // surface a sentinel the caller can ignore.
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;

        let id = ConversationData::update_last_ext_data(&pool, json!({}))
            .await
            .unwrap();
        assert_eq!(id, 0);
        assert_eq!(
            ConversationData::clear_last_ext_data(&pool).await.unwrap(),
            0
        );
    }

    #[tokio::test]
    async fn update_ext_data_rejects_non_object_patches() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let id = insert_user(&pool, "unchanged").await;

        let error = ConversationData::update_ext_data(&pool, id, json!(["invalid"]))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("JSON object"));
        assert!(ext_data_for(&pool, id).await.is_none());
    }

    async fn insert_assistant(pool: &SqlitePool, text: &str, ext_data: Option<Value>) -> i64 {
        let message = Message::Assistant {
            id: None,
            content: vec![AssistantContent::Text(Text {
                text: text.to_string(),
                additional_params: None,
            })],
        };
        ConversationData::from_message(Utc::now(), 0, "test-run", message, None, false, ext_data)
            .upsert(pool)
            .await
            .unwrap()
    }

    async fn insert_tool_result_row(pool: &SqlitePool, tool_call_id: &str) -> i64 {
        let message = Message::User {
            content: vec![UserContent::ToolResult(ToolResult {
                call: ToolCallId::new_or_mint(tool_call_id),
                provider: None,
                name: "test_tool".to_string(),
                content: vec![ToolResultContent::Text(Text {
                    text: "result".to_string(),
                    additional_params: None,
                })],
            })],
        };
        ConversationData::from_message(Utc::now(), 0, "test-run", message, None, false, None)
            .upsert(pool)
            .await
            .unwrap()
    }

    async fn row_count(pool: &SqlitePool, epoch: i64) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM messages WHERE epoch = ?")
            .bind(epoch)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn get_epoch_keeps_tail_when_marked_complete() {
        // Healthy tail: user → assistant (finished, is_end_assistant_message)
        // → tool_result → is_end on the last row. Nothing should be deleted.
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let _user = insert_user(&pool, "do thing").await;
        let _finished = insert_assistant(
            &pool,
            "ok",
            Some(json!({ "is_end_assistant_message": true })),
        )
        .await;
        let _tr = insert_tool_result_row(&pool, "call_1").await;
        // `is_end` lands on the last row (the tool-result one).
        ConversationData::update_last_ext_data(&pool, json!({ "is_end": true }))
            .await
            .unwrap();

        let loaded = ConversationData::get_epoch(&pool, None).await.unwrap();
        assert_eq!(loaded.len(), 3);
        assert_eq!(row_count(&pool, 0).await, 3);
    }

    #[tokio::test]
    async fn get_epoch_truncates_unfinished_assistant_tail() {
        // Realistic crash scenario: the previous turn finished cleanly
        // (its `is_end` lands on the finished assistant), then a new
        // user prompt came in, the model produced a half-streamed
        // assistant that made it to the DB, and the process died
        // before `update_last_ext_data` could mark the run as ended.
        //
        // The half-streamed assistant is the one we want gone — its
        // tool calls (if any) and any orphan tool results after it
        // have to go with it.
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let _prev_user = insert_user(&pool, "earlier task").await;
        let finished = insert_assistant(
            &pool,
            "earlier answer",
            // `is_final = true` and `is_end` together mimic what
            // the runtime writes at the end of a clean turn.
            Some(json!({ "is_end_assistant_message": true })),
        )
        .await;
        // The runtime's `update_last_ext_data` lands on whatever row is
        // last at the time of the call — here, the just-inserted
        // finished assistant — so the clean turn's `is_end` is on
        // that same row.
        ConversationData::update_last_ext_data(&pool, json!({ "is_end": true }))
            .await
            .unwrap();
        let _new_user = insert_user(&pool, "follow-up").await;
        // Half-streamed assistant: logged, marker present, but no
        // terminating `is_end`.
        let _draft = insert_assistant(
            &pool,
            "half-thought",
            Some(json!({ "is_end_assistant_message": true })),
        )
        .await;
        let _orphan_tr = insert_tool_result_row(&pool, "call_orphan").await;
        // Sanity: 5 rows before get_epoch runs.
        assert_eq!(row_count(&pool, 0).await, 5);

        let loaded = ConversationData::get_epoch(&pool, None).await.unwrap();
        let kept: Vec<i64> = loaded.iter().map(|m| m.id).collect();
        // The clean turn (user + finished) survives; the user prompt
        // that started the new turn also survives (it has no
        // half-written assistant content yet to lose), and the
        // half-streamed assistant + its orphan tool result go.
        assert_eq!(
            kept,
            vec![_prev_user, finished, _new_user],
            "the half-streamed assistant and its tool result are dropped"
        );
        assert_eq!(row_count(&pool, 0).await, 3);
        let _ = _draft;
        let _ = _orphan_tr;
    }

    #[tokio::test]
    async fn get_epoch_keeps_clean_user_tail() {
        // The tail ends on a real (non-synthetic) user message — that
        // is the "user typed something, agent hasn't run yet" case and
        // is by definition complete, so nothing is truncated.
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let _user_one = insert_user(&pool, "first prompt").await;
        let _user_two = insert_user(&pool, "second prompt").await;

        let loaded = ConversationData::get_epoch(&pool, None).await.unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(row_count(&pool, 0).await, 2);
    }

    #[tokio::test]
    async fn get_epoch_drops_entire_epoch_when_no_finished_assistant() {
        // No row carries `is_end_assistant_message` and the tail is
        // incomplete — the conservative answer is to throw the whole
        // epoch away. This is the "process died on the very first turn"
        // scenario, where the model never produced a clean response to
        // anchor on.
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let _user = insert_user(&pool, "do thing").await;
        let _draft = insert_assistant(&pool, "half-thought", None).await;
        let _orphan_tr = insert_tool_result_row(&pool, "call_orphan").await;

        let loaded = ConversationData::get_epoch(&pool, None).await.unwrap();
        assert!(loaded.is_empty());
        assert_eq!(row_count(&pool, 0).await, 0);
    }

    #[tokio::test]
    async fn truncate_last_drops_start_id_and_every_row_after() {
        // Real-world shape: a clean turn (user → finished assistant with
        // `is_end_assistant_message` and `is_end`) followed by a new
        // user prompt that the runtime is partway through answering.
        // Calling `truncate_last(user_prompt_id)` must throw away the
        // user's prompt *and* the half-written assistant + its orphan
        // tool result, and the returned Vec must be the surviving epoch
        // in oldest-first order so the caller can rebuild an
        // `AgentContext` directly.
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let user_one = insert_user(&pool, "earlier task").await;
        let finished = insert_assistant(
            &pool,
            "earlier answer",
            Some(json!({ "is_end_assistant_message": true })),
        )
        .await;
        ConversationData::update_last_ext_data(&pool, json!({ "is_end": true }))
            .await
            .unwrap();
        let user_two = insert_user(&pool, "follow-up").await;
        let _draft = insert_assistant(&pool, "half-thought", None).await;
        let _orphan_tr = insert_tool_result_row(&pool, "call_orphan").await;
        assert_eq!(row_count(&pool, 0).await, 5);

        let kept = ConversationData::truncate_last(&pool, user_two)
            .await
            .unwrap();
        assert_eq!(
            kept.iter().map(|m| m.id).collect::<Vec<_>>(),
            vec![user_one, finished],
            "`user_two` itself is gone along with everything after it"
        );
        assert_eq!(row_count(&pool, 0).await, 2);
    }

    #[tokio::test]
    async fn truncate_last_deletes_the_anchor_row_itself() {
        // The anchor row pointed at by `start_id` is part of the
        // "discard from here onward" range — callers expect a clean
        // break, not a preserved-but-stamped stub. Verifying that the
        // anchor is *gone* after the call catches any regression that
        // reintroduces `WHERE id > ?` (or that re-inserts the row).
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let user_id = insert_user(&pool, "only prompt").await;
        let _assistant = insert_assistant(&pool, "draft", None).await;
        assert_eq!(row_count(&pool, 0).await, 2);

        let kept = ConversationData::truncate_last(&pool, user_id)
            .await
            .unwrap();
        assert_eq!(row_count(&pool, 0).await, 0);
        // The returned Vec reflects an empty surviving epoch, not the
        // pre-delete state. A regression that re-inserts or keeps the
        // anchor would surface here.
        assert!(kept.is_empty());
    }

    #[tokio::test]
    async fn truncate_last_does_not_touch_ext_data_on_earlier_rows() {
        // Truncation only deletes rows; it never writes to anything
        // that survives. If the anchor's preceding turn carries
        // tool-backfilled metadata (e.g. {"file_path": "..."} from a
        // streaming tool), that metadata must still be there after the
        // truncate — only the anchor row and its tail are gone.
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let older_user = insert_user(&pool, "earlier").await;
        let older_assistant = insert_assistant(&pool, "earlier answer", None).await;
        sqlx::query("UPDATE messages SET ext_data = ? WHERE id = ?")
            .bind(serde_json::to_string(&json!({ "tool_meta": "kept" })).unwrap())
            .bind(older_assistant)
            .execute(&pool)
            .await
            .unwrap();

        let anchor_user = insert_user(&pool, "anchor").await;
        // Anchor row has its own ext_data that should disappear with it.
        sqlx::query("UPDATE messages SET ext_data = ? WHERE id = ?")
            .bind(serde_json::to_string(&json!({ "anchor_meta": "doomed" })).unwrap())
            .bind(anchor_user)
            .execute(&pool)
            .await
            .unwrap();

        ConversationData::truncate_last(&pool, anchor_user)
            .await
            .unwrap();

        // Earlier rows' ext_data survives untouched.
        let older_meta: Value =
            serde_json::from_str(&ext_data_for(&pool, older_assistant).await.unwrap()).unwrap();
        assert_eq!(older_meta["tool_meta"], json!("kept"));

        // The anchor row's ext_data is gone with the row.
        let anchor_meta: Option<String> =
            sqlx::query_scalar("SELECT ext_data FROM messages WHERE id = ?")
                .bind(anchor_user)
                .fetch_optional(&pool)
                .await
                .unwrap();
        assert!(
            anchor_meta.is_none(),
            "anchor row's ext_data should be gone with the row, got {anchor_meta:?}"
        );
        let _ = older_user;
    }

    #[tokio::test]
    async fn truncate_last_when_start_id_is_the_tail_empties_the_epoch() {
        // `start_id` is the only row in the epoch. Calling
        // `truncate_last(start_id)` removes it, so the returned Vec is
        // empty and there's nothing left to stamp or re-fire against.
        // This is the "user retracted their only prompt" scenario.
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let user_id = insert_user(&pool, "solo").await;
        assert_eq!(row_count(&pool, 0).await, 1);

        let kept = ConversationData::truncate_last(&pool, user_id)
            .await
            .unwrap();
        assert!(kept.is_empty(), "no rows survived — anchor was the tail");
        assert_eq!(row_count(&pool, 0).await, 0);
        // The anchor row is fully gone, so `ext_data` reads back NULL.
        let anchor_meta: Option<String> =
            sqlx::query_scalar("SELECT ext_data FROM messages WHERE id = ?")
                .bind(user_id)
                .fetch_optional(&pool)
                .await
                .unwrap();
        assert!(anchor_meta.is_none());
    }

    #[tokio::test]
    async fn truncate_last_returns_empty_for_unknown_start_id() {
        // Stale id (already truncated, never existed, etc.) must NOT
        // run a destructive DELETE with an unbounded upper bound.
        // Returning an empty Vec is the safe sentinel — the caller in
        // `truncate_session` will surface "nothing to truncate" rather
        // than wipe the table.
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let user_one = insert_user(&pool, "first").await;
        let user_two = insert_user(&pool, "second").await;

        let kept = ConversationData::truncate_last(&pool, 9999).await.unwrap();
        assert!(kept.is_empty());
        // Crucially, the existing rows are untouched.
        assert_eq!(row_count(&pool, 0).await, 2);
        let _ = (user_one, user_two);
    }

    #[tokio::test]
    async fn truncate_last_rejects_non_real_user_anchor() {
        // The contract says `start_id` must be a real user-input row.
        // Anything else — assistant content, tool-result echoes, or
        // synthetic user rows (e.g. the runtime's tool-call reminder)
        // — must be refused so we can't accidentally truncate into a
        // malformed conversation shape.
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let _user = insert_user(&pool, "prompt").await;
        let assistant_id = insert_assistant(&pool, "answer", None).await;
        let tr_id = insert_tool_result_row(&pool, "call_1").await;

        for bad_id in [assistant_id, tr_id] {
            let result = ConversationData::truncate_last(&pool, bad_id).await;
            assert!(
                result.is_err(),
                "truncate_last must reject non-user anchor id={}",
                bad_id
            );
        }
        // No rows were touched by the failed attempts.
        assert_eq!(row_count(&pool, 0).await, 3);
    }

    #[tokio::test]
    async fn truncate_last_then_get_epoch_does_not_re_truncate() {
        // Integration smoke test: after `truncate_last`, a subsequent
        // `get_epoch` must return the same tail — the half-written
        // assistant and the user's prompt it anchored on are gone, so
        // `truncate_incomplete_tail` has nothing left to cut from.
        // The earlier clean turn (already carrying `is_end`) is what
        // the next reader sees.
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let user_one = insert_user(&pool, "first").await;
        let finished = insert_assistant(
            &pool,
            "answer",
            Some(json!({ "is_end_assistant_message": true })),
        )
        .await;
        ConversationData::update_last_ext_data(&pool, json!({ "is_end": true }))
            .await
            .unwrap();
        let user_two = insert_user(&pool, "second").await;
        let _draft = insert_assistant(&pool, "draft", None).await;

        ConversationData::truncate_last(&pool, user_two)
            .await
            .unwrap();
        assert_eq!(row_count(&pool, 0).await, 2);

        let loaded = ConversationData::get_epoch(&pool, None).await.unwrap();
        assert_eq!(
            loaded.iter().map(|m| m.id).collect::<Vec<_>>(),
            vec![user_one, finished],
            "get_epoch sees only the earlier clean turn — no re-truncation"
        );
        assert_eq!(row_count(&pool, 0).await, 2);
    }
}
