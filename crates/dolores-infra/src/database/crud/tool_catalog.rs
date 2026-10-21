use crate::database::model::{ToolCatalogData, row_to_tool_catalog};
use crate::tools::{ToolOrigin, ToolPresentationSnapshot};
use sqlx::{QueryBuilder, Sqlite, SqlitePool};

impl ToolCatalogData {
    pub async fn upsert_active(
        pool: &SqlitePool,
        snapshots: &[ToolPresentationSnapshot],
    ) -> anyhow::Result<()> {
        let mut transaction = pool.begin().await?;
        let now = chrono::Utc::now().to_rfc3339();
        for snapshot in snapshots {
            let origin_json = serde_json::to_string(&snapshot.origin)?;
            let icons_json = serde_json::to_string(&snapshot.icons)?;
            sqlx::query(
                r#"
                INSERT INTO tool_catalog (
                    origin_json, registered_name, emoji, icons_json,
                    active, first_seen_at, last_seen_at
                ) VALUES (?, ?, ?, ?, 1, ?, ?)
                ON CONFLICT(origin_json) DO UPDATE SET
                    registered_name = excluded.registered_name,
                    emoji = excluded.emoji,
                    icons_json = excluded.icons_json,
                    active = 1,
                    last_seen_at = excluded.last_seen_at
                "#,
            )
            .bind(origin_json)
            .bind(&snapshot.registered_name)
            .bind(&snapshot.emoji)
            .bind(icons_json)
            .bind(&now)
            .bind(&now)
            .execute(&mut *transaction)
            .await?;
        }
        transaction.commit().await?;
        Ok(())
    }

    pub async fn mark_inactive(pool: &SqlitePool, origins: &[ToolOrigin]) -> anyhow::Result<()> {
        if origins.is_empty() {
            return Ok(());
        }
        let origins = origins
            .iter()
            .map(serde_json::to_string)
            .collect::<Result<Vec<_>, _>>()?;
        let mut query =
            QueryBuilder::<Sqlite>::new("UPDATE tool_catalog SET active = 0, last_seen_at = ");
        query
            .push_bind(chrono::Utc::now().to_rfc3339())
            .push(" WHERE origin_json IN (");
        let mut separated = query.separated(", ");
        for origin in origins {
            separated.push_bind(origin);
        }
        separated.push_unseparated(")");
        query.build().execute(pool).await?;
        Ok(())
    }

    pub async fn sync(
        pool: &SqlitePool,
        snapshots: &[ToolPresentationSnapshot],
    ) -> anyhow::Result<()> {
        let mut transaction = pool.begin().await?;
        sqlx::query("UPDATE tool_catalog SET active = 0")
            .execute(&mut *transaction)
            .await?;

        let now = chrono::Utc::now().to_rfc3339();
        for snapshot in snapshots {
            let origin_json = serde_json::to_string(&snapshot.origin)?;
            let icons_json = serde_json::to_string(&snapshot.icons)?;
            sqlx::query(
                r#"
                INSERT INTO tool_catalog (
                    origin_json, registered_name, emoji, icons_json,
                    active, first_seen_at, last_seen_at
                ) VALUES (?, ?, ?, ?, 1, ?, ?)
                ON CONFLICT(origin_json) DO UPDATE SET
                    registered_name = excluded.registered_name,
                    emoji = excluded.emoji,
                    icons_json = excluded.icons_json,
                    active = 1,
                    last_seen_at = excluded.last_seen_at
                "#,
            )
            .bind(origin_json)
            .bind(&snapshot.registered_name)
            .bind(&snapshot.emoji)
            .bind(icons_json)
            .bind(&now)
            .bind(&now)
            .execute(&mut *transaction)
            .await?;
        }

        transaction.commit().await?;
        Ok(())
    }

    pub async fn find_by_origins(
        pool: &SqlitePool,
        origins: &[ToolOrigin],
    ) -> anyhow::Result<Vec<Self>> {
        if origins.is_empty() {
            return Ok(Vec::new());
        }

        let origins = origins
            .iter()
            .map(serde_json::to_string)
            .collect::<Result<Vec<_>, _>>()?;
        let mut query = QueryBuilder::<Sqlite>::new(
            "SELECT origin_json, registered_name, emoji, icons_json, active \
             FROM tool_catalog WHERE origin_json IN (",
        );
        let mut separated = query.separated(", ");
        for origin in origins {
            separated.push_bind(origin);
        }
        separated.push_unseparated(") ORDER BY registered_name");

        query
            .build()
            .fetch_all(pool)
            .await?
            .into_iter()
            .map(row_to_tool_catalog)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::crud::open_sqlite_pool;
    use crate::database::model::Table;
    use crate::tools::{ToolIcon, ToolIconTheme};
    use tempfile::tempdir;

    #[tokio::test]
    async fn sync_upserts_current_tools_and_preserves_inactive_history() {
        let temp = tempdir().unwrap();
        let pool = open_sqlite_pool(&temp.path().join("conversation.db"))
            .await
            .unwrap();
        ToolCatalogData::create_schema(&pool).await.unwrap();
        let first = ToolPresentationSnapshot {
            registered_name: "github-search".into(),
            origin: ToolOrigin::Mcp {
                server_id: "github".into(),
                remote_tool_name: "search".into(),
            },
            emoji: "mcp".into(),
            icons: vec![ToolIcon {
                src: "https://example.com/icon.png".into(),
                mime_type: Some("image/png".into()),
                sizes: Some(vec!["32x32".into()]),
                theme: Some(ToolIconTheme::Dark),
            }],
        };
        ToolCatalogData::sync(&pool, std::slice::from_ref(&first))
            .await
            .unwrap();

        let mut updated_first = first.clone();
        updated_first.registered_name = "github-search-v2".into();
        updated_first.icons[0].src = "https://example.com/icon-v2.png".into();
        ToolCatalogData::sync(&pool, std::slice::from_ref(&updated_first))
            .await
            .unwrap();
        let updated_rows =
            ToolCatalogData::find_by_origins(&pool, std::slice::from_ref(&first.origin))
                .await
                .unwrap();
        assert_eq!(updated_rows.len(), 1);
        assert_eq!(updated_rows[0].registered_name, "github-search-v2");
        assert_eq!(
            updated_rows[0].icons[0].src,
            "https://example.com/icon-v2.png"
        );
        assert!(updated_rows[0].active);

        let second = ToolPresentationSnapshot {
            registered_name: "read_file".into(),
            origin: ToolOrigin::BuiltIn {
                tool_name: "read_file".into(),
            },
            emoji: "file".into(),
            icons: Vec::new(),
        };
        ToolCatalogData::sync(&pool, std::slice::from_ref(&second))
            .await
            .unwrap();

        let rows =
            ToolCatalogData::find_by_origins(&pool, &[first.origin.clone(), second.origin.clone()])
                .await
                .unwrap();
        assert_eq!(rows.len(), 2);
        assert!(
            !rows
                .iter()
                .find(|row| row.origin == first.origin)
                .unwrap()
                .active
        );
        assert!(
            rows.iter()
                .find(|row| row.origin == second.origin)
                .unwrap()
                .active
        );

        assert!(
            ToolCatalogData::find_by_origins(&pool, &[])
                .await
                .unwrap()
                .is_empty()
        );
    }
}
