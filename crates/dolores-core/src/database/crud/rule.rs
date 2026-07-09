use crate::database::model::RuleData;
use crate::service::request::QueryData;
use crate::service::response::{CursorPaginationMeta, QueryRuleResp};
use sqlx::{Row, SqlitePool};

impl RuleData {
    pub async fn all(pool: &SqlitePool) -> anyhow::Result<Vec<RuleData>> {
        let rows = sqlx::query("SELECT id, rule FROM rules ORDER BY id")
            .fetch_all(pool)
            .await?;

        Ok(rows
            .into_iter()
            .map(|row| RuleData {
                id: row.try_get("id").unwrap_or_default(),
                rule: row.try_get("rule").unwrap_or_default(),
            })
            .collect())
    }
    
    pub async fn query(pool: &SqlitePool, cond: &QueryData) -> anyhow::Result<QueryRuleResp> {
        let limit = cond.effective_limit() as i64;

        let rows = sqlx::query("SELECT id, rule FROM rules WHERE id > ? ORDER BY id LIMIT ?")
            .bind(cond.cursor.unwrap_or(0))
            .bind(limit + 1)
            .fetch_all(pool)
            .await?;

        let has_more = rows.len() as i64 > limit;
        let page: Vec<RuleData> = rows
            .into_iter()
            .take(limit as usize)
            .map(|row| RuleData {
                id: row.try_get("id").unwrap_or_default(),
                rule: row.try_get("rule").unwrap_or_default(),
            })
            .collect();

        let count = page.len();
        let next_cursor = page.last().map(|r| r.id);
        Ok(QueryRuleResp {
            items: page,
            pagination: CursorPaginationMeta {
                next_cursor,
                count,
                has_more,
            },
        })
    }
}
