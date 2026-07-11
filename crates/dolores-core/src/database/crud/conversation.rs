// 主要实现CRUD (insert/upsert 已合并进 database::model 的 Table::upsert 实现)

use crate::database::model::{ConversationData, rows_to_conversation_data};
use crate::service::request::QueryConversationReq;
use crate::service::response::{CursorPaginationMeta, QueryConversationResp};
use rig_core::completion::Message;
use rig_core::message::UserContent;
use serde_json::Value;
use sqlx::SqlitePool;

impl ConversationData {
    /// Returns all messages for `epoch`, ordered oldest-first. When `epoch`
    /// is `None`, resolves to the latest (highest) epoch recorded in the
    /// table, which is what context recovery should restore from.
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
            SELECT id, ts, epoch, message_json, message_type, user_content_type,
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
            SELECT id, ts, epoch, message_json, message_type, user_content_type,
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
            SELECT id, ts, epoch, message_json, message_type, user_content_type,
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
            SELECT id, ts, epoch, message_json, message_type, user_content_type,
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

    pub(crate) async fn query(
        pool: &SqlitePool,
        cond: QueryConversationReq,
    ) -> anyhow::Result<QueryConversationResp> {
        let limit = cond.effective_limit();
        let cursor_id = cond.cursor_id();
        let rows = sqlx::query(
            r#"
            SELECT id, ts, epoch, message_json, message_type, user_content_type,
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
            SELECT id, ts, epoch, message_json, message_type, user_content_type,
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
                    UserContent::ToolResult(result) if result.id == tool_call_id => {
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

    /// Patch the `ext_data` column of the most recently inserted row.
    ///
    /// "Most recent" is defined by `messages.id`, which is the table's
    /// `INTEGER PRIMARY KEY AUTOINCREMENT` and therefore tracks insertion
    /// order exactly. The companion [`update_mutable_fields`] only writes
    /// to a row the caller already holds a handle to; this one is the
    /// fire-and-forget path used by the streaming runtime at end-of-stream
    /// to attach metadata (e.g. `{"is_end": true}`) to the message it just
    /// finished writing — without that handle.
    ///
    /// `None` clears the column (writes SQL NULL); `Some(value)` stores
    /// the JSON serialisation of the value. Returns the modified row's
    /// `id` so the caller can emit a `conversation_changed` notification;
    /// returns `0` when the table is empty (no row to patch).
    pub async fn set_last_ext_data(
        pool: &SqlitePool,
        ext_data: Option<Value>,
    ) -> anyhow::Result<i64> {
        let ext_data_json = ext_data.as_ref().map(serde_json::to_string).transpose()?;
        let result = sqlx::query(
            r#"
            UPDATE messages
            SET ext_data = ?
            WHERE id = (SELECT id FROM messages ORDER BY id DESC LIMIT 1)
            "#,
        )
        .bind(ext_data_json)
        .execute(pool)
        .await?;
        if result.rows_affected() == 0 {
            return Ok(0);
        }
        let id: i64 = sqlx::query_scalar("SELECT id FROM messages ORDER BY id DESC LIMIT 1")
            .fetch_one(pool)
            .await?;
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::crud::open_sqlite_pool;
    use crate::database::model::Table;
    use chrono::Utc;
    use rig_core::OneOrMany;
    use rig_core::completion::Message;
    use rig_core::message::{Text, ToolResult, ToolResultContent, UserContent};
    use serde_json::json;

    async fn test_pool(dir: &std::path::Path) -> SqlitePool {
        let pool = open_sqlite_pool(&dir.join("conversation.sqlite"))
            .await
            .unwrap();
        ConversationData::create_schema(&pool).await.unwrap();
        pool
    }

    async fn insert_user(pool: &SqlitePool, text: &str) -> i64 {
        ConversationData::from_message(Utc::now(), 0, Message::user(text), None, false, None)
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

    /// Insert a `Message::User` carrying a single `ToolResult` whose id
    /// matches `tool_call_id`. Mirrors how `ExecutionAgent` writes tool
    /// responses back to the conversation store.
    async fn insert_tool_result(pool: &SqlitePool, tool_call_id: &str, text: &str) -> i64 {
        let message = Message::User {
            content: OneOrMany::one(UserContent::ToolResult(ToolResult {
                id: tool_call_id.to_string(),
                call_id: None,
                content: OneOrMany::one(ToolResultContent::Text(Text {
                    text: text.to_string(),
                    additional_params: None,
                })),
            })),
        };
        ConversationData::from_message(Utc::now(), 0, message, None, false, None)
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
            UserContent::ToolResult(result) => assert_eq!(result.id, "call_1"),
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
    async fn set_last_ext_data_patches_only_the_last_row() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let first = insert_user(&pool, "first").await;
        let second = insert_user(&pool, "second").await;
        let third = insert_user(&pool, "third").await;

        let patched = ConversationData::set_last_ext_data(
            &pool,
            Some(json!({ "is_end": true, "marker": "third-only" })),
        )
        .await
        .unwrap();
        assert_eq!(patched, third, "the most recent id wins");

        let patched: Value =
            serde_json::from_str(&ext_data_for(&pool, third).await.unwrap()).unwrap();
        assert_eq!(patched["is_end"], json!(true));
        assert_eq!(patched["marker"], json!("third-only"));

        // Older rows must stay untouched — the SELECT subquery is the
        // only thing anchoring the UPDATE, so a buggy implementation
        // that touched `WHERE id < <last>` would surface here.
        assert!(ext_data_for(&pool, first).await.is_none());
        assert!(ext_data_for(&pool, second).await.is_none());
    }

    #[tokio::test]
    async fn set_last_ext_data_clears_to_null_with_none() {
        // The `Option<Value>` API isn't just for write-through — passing
        // `None` should clear the column back to SQL NULL, which is the
        // observable difference between "no metadata" and "explicitly
        // cleared metadata" in downstream JSON readers.
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let id = insert_user(&pool, "will be cleared").await;

        ConversationData::set_last_ext_data(&pool, Some(json!({ "tmp": 1 })))
            .await
            .unwrap();
        assert!(ext_data_for(&pool, id).await.is_some());

        ConversationData::set_last_ext_data(&pool, None)
            .await
            .unwrap();
        assert!(ext_data_for(&pool, id).await.is_none());
    }

    #[tokio::test]
    async fn set_last_ext_data_returns_zero_on_empty_table() {
        // No message has been inserted yet — the runtime should never
        // reach this path (the end-of-stream hook fires only after at
        // least one log), but the function must not panic and should
        // surface a sentinel the caller can ignore.
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;

        let id = ConversationData::set_last_ext_data(&pool, Some(json!({})))
            .await
            .unwrap();
        assert_eq!(id, 0);
    }
}
