use super::super::db_error;
use dolores_core::{commit::*, identity::*};
use sqlx::SqlitePool;

pub(in crate::store) async fn initialize(pool: &SqlitePool) -> CommitResult<()> {
    let mut tx = pool.begin().await.map_err(db_error)?;
    let schema: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut *tx)
        .await
        .map_err(db_error)?;
    match schema {
        0 => {
            let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'")
                .fetch_one(&mut *tx).await.map_err(db_error)?;
            if count != 0 {
                return Err(CommitError::Corrupt(
                    "unversioned database requires explicit import".into(),
                ));
            }
            sqlx::raw_sql(include_str!("../schema.sql"))
                .execute(&mut *tx)
                .await
                .map_err(db_error)?;
            sqlx::query("INSERT INTO store_meta(singleton, data_space, store_epoch, commit_seq, schema_version, codec_version) VALUES (1, ?, ?, 0, 1, 1)")
                .bind(DataSpaceId::new().to_string())
                .bind(StoreEpoch::new().to_string())
                .execute(&mut *tx)
                .await
                .map_err(db_error)?;
        }
        1 => {
            let versions: (i64, i64) = sqlx::query_as(
                "SELECT schema_version, codec_version FROM store_meta WHERE singleton = 1",
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(db_error)?;
            if versions != (1, 1) {
                return Err(CommitError::Corrupt(
                    "unsupported store metadata version".into(),
                ));
            }
        }
        _ => {
            return Err(CommitError::Corrupt(format!(
                "unsupported schema version {schema}"
            )));
        }
    }
    tx.commit().await.map_err(db_error)
}
