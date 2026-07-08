use crate::database::model::{UserInputPendingData, row_to_user_input_pending};
use sqlx::SqlitePool;

impl UserInputPendingData {
    pub async fn user_pending(
        pool: &SqlitePool,
        session_id: &str,
    ) -> anyhow::Result<Vec<UserInputPendingData>> {
        let rows = sqlx::query(
            r#"
            SELECT id, session_id, message_json, create_at
            FROM user_input_pending
            WHERE session_id = ?
            ORDER BY create_at ASC, id ASC
            "#,
        )
        .bind(session_id)
        .fetch_all(pool)
        .await?;
        rows.into_iter().map(row_to_user_input_pending).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::crud::open_sqlite_pool;
    use crate::database::model::Table;
    use chrono::Utc;
    use rig_core::OneOrMany;
    use rig_core::message::UserContent;

    #[tokio::test]
    async fn user_pending_filters_by_session_in_insert_order() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = open_sqlite_pool(&tmp.path().join("data.sqlite"))
            .await
            .unwrap();
        UserInputPendingData::create_schema(&pool).await.unwrap();

        for (idx, (session_id, text)) in [
            ("session-1", "first"),
            ("session-2", "other"),
            ("session-1", "second"),
        ]
        .into_iter()
        .enumerate()
        {
            let mut row =
                UserInputPendingData::new(session_id, OneOrMany::one(UserContent::text(text)));
            row.create_at = Utc::now() + chrono::Duration::seconds(idx as i64);
            row.upsert(&pool).await.unwrap();
        }

        let rows = UserInputPendingData::user_pending(&pool, "session-1")
            .await
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].message, OneOrMany::one(UserContent::text("first")));
        assert_eq!(rows[1].message, OneOrMany::one(UserContent::text("second")));
    }
}
