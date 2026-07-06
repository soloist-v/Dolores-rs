use crate::database::model::Table;
use serde::{Deserialize, Serialize};
use sqlx::{Encode, Row, Sqlite, SqlitePool, Type};
use std::borrow::Borrow;
use std::fmt::Display;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct RuleData {
    pub id: i64,
    pub rule: String,
}

impl Table for RuleData {
    type PrimaryKey = i64;

    fn table_name() -> &'static str {
        "rules"
    }

    async fn create_schema(pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS rules (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                rule TEXT NOT NULL DEFAULT ''
            );
            "#,
        )
        .execute(pool)
        .await?;
        Ok(())
    }

    async fn upsert(&self, pool: &SqlitePool) -> anyhow::Result<Self::PrimaryKey> {
        // Bind NULL (not a literal 0) when there's no id yet, so SQLite's
        // AUTOINCREMENT assigns a fresh one; a freshly assigned id can never
        // collide, so ON CONFLICT only ever fires for a genuine update.
        let id_param = if self.id == 0 { None } else { Some(self.id) };
        let id: i64 = sqlx::query_scalar(
            r#"
            INSERT INTO rules (id, rule)
            VALUES (?, ?)
            ON CONFLICT(id) DO UPDATE SET
                rule = excluded.rule
            RETURNING id
            "#,
        )
        .bind(id_param)
        .bind(&self.rule)
        .fetch_one(pool)
        .await?;
        Ok(id)
    }

    async fn find_by_id<Q>(pool: &SqlitePool, id: &Q) -> anyhow::Result<Self>
    where
        Self::PrimaryKey: Borrow<Q>,
        Q: ?Sized + Sync + Display,
        for<'q> &'q Q: Encode<'q, Sqlite> + Type<Sqlite>,
    {
        let row = sqlx::query("SELECT id, rule FROM rules WHERE id = ?")
            .bind(id)
            .fetch_one(pool)
            .await?;
        Ok(RuleData {
            id: row.try_get("id").unwrap_or_default(),
            rule: row.try_get("rule").unwrap_or_default(),
        })
    }

    async fn delete(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        if self.id == 0 {
            anyhow::bail!("rule id must be set to delete");
        }
        sqlx::query("DELETE FROM rules WHERE id = ?")
            .bind(self.id)
            .execute(pool)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpersisted_rule_has_zero_id() {
        let rule = RuleData {
            id: 0,
            rule: "be concise".into(),
        };
        assert_eq!(rule.id, 0);
    }

    #[test]
    fn table_name_is_rules() {
        assert_eq!(RuleData::table_name(), "rules");
    }
}
