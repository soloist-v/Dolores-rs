//! The session database owns configuration. Global session rows are indexes.
use crate::database::model::SessionData;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::SqlitePool;
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionBinding {
    pub project_id: String,
    pub workspace: WorkspaceBinding,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceBinding {
    pub kind: String,
    pub canonical_path: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExecutionSettings {
    pub model_id: String,
    pub model_parameters: Value,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentConfiguration {
    pub binding: SessionBinding,
    pub execution: ExecutionSettings,
    pub revision: i64,
    pub capabilities: Value,
}
fn capabilities() -> Value {
    serde_json::json!({"project":{"editable":false,"reason":"The session binding is fixed. Create a new session to change it.","effectiveAt":"creation"},"workspace":{"editable":false,"reason":"The session binding is fixed. Create a new session to change it.","effectiveAt":"creation"},"model":{"editable":true,"effectiveAt":"next_model_request"}})
}
pub async fn get(pool: &SqlitePool) -> Result<Option<AgentConfiguration>> {
    let row: Option<(String, String, i64)> = sqlx::query_as(
        "SELECT binding_json,execution_json,revision FROM agent_configuration WHERE singleton=1",
    )
    .fetch_optional(pool)
    .await?;
    row.map(|(binding, execution, revision)| {
        Ok(AgentConfiguration {
            binding: serde_json::from_str(&binding)?,
            execution: serde_json::from_str(&execution)?,
            revision,
            capabilities: capabilities(),
        })
    })
    .transpose()
}
pub async fn seal(
    pool: &SqlitePool,
    session: &SessionData,
    model_id: &str,
) -> Result<AgentConfiguration> {
    let canonical_path = if session.workspace_path.is_empty() {
        String::new()
    } else {
        tokio::fs::canonicalize(&session.workspace_path)
            .await
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| session.workspace_path.clone())
    };
    let binding = SessionBinding {
        project_id: session.project_id.clone(),
        workspace: WorkspaceBinding {
            kind: session.workspace_kind.as_ref().to_owned(),
            canonical_path,
        },
    };
    let execution = ExecutionSettings {
        model_id: model_id.into(),
        model_parameters: session.extra_data.model_additional_params.clone(),
    };
    sqlx::query(
        "INSERT INTO agent_configuration VALUES(1,?,?,1,?) ON CONFLICT(singleton) DO NOTHING",
    )
    .bind(serde_json::to_string(&binding)?)
    .bind(serde_json::to_string(&execution)?)
    .bind(chrono::Utc::now().to_rfc3339())
    .execute(pool)
    .await?;
    Ok(get(pool).await?.expect("sealed configuration"))
}
pub async fn update(
    pool: &SqlitePool,
    revision: i64,
    execution: ExecutionSettings,
) -> Result<AgentConfiguration> {
    let mut tx = pool.begin().await?;
    let result=sqlx::query("UPDATE agent_configuration SET execution_json=?,revision=revision+1 WHERE singleton=1 AND revision=?").bind(serde_json::to_string(&execution)?).bind(revision).execute(&mut *tx).await?;
    ensure!(
        result.rows_affected() == 1,
        "configuration_revision_conflict"
    );
    sqlx::query("INSERT INTO configuration_outbox(revision) VALUES(?)")
        .bind(revision + 1)
        .execute(&mut *tx)
        .await?;
    let (binding, execution, revision): (String, String, i64) = sqlx::query_as(
        "SELECT binding_json,execution_json,revision FROM agent_configuration WHERE singleton=1",
    )
    .fetch_one(&mut *tx)
    .await?;
    let updated = AgentConfiguration {
        binding: serde_json::from_str(&binding)?,
        execution: serde_json::from_str(&execution)?,
        revision,
        capabilities: capabilities(),
    };
    tx.commit().await?;
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn binding_is_immutable_and_execution_updates_use_cas_across_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let store =
            crate::storage::SessionStore::open("config".into(), dir.path().join("session"), None)
                .await
                .unwrap();
        sqlx::query("INSERT INTO agent_configuration VALUES(1,?,?,1,'now')")
   .bind(r#"{"projectId":"project","workspace":{"kind":"external","canonicalPath":"/original"}}"#)
   .bind(r#"{"modelId":"first","modelParameters":{}}"#).execute(store.conversation_pool()).await.unwrap();
        let original = get(store.read_pool()).await.unwrap().unwrap();
        let (a, b) = tokio::join!(
            update(
                store.conversation_pool(),
                1,
                ExecutionSettings {
                    model_id: "a".into(),
                    model_parameters: serde_json::json!({})
                }
            ),
            update(
                store.conversation_pool(),
                1,
                ExecutionSettings {
                    model_id: "b".into(),
                    model_parameters: serde_json::json!({})
                }
            )
        );
        assert_ne!(a.is_ok(), b.is_ok());
        assert!(
            sqlx::query("UPDATE agent_configuration SET binding_json='{}'")
                .execute(store.conversation_pool())
                .await
                .is_err()
        );
        let outbox: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM configuration_outbox WHERE delivered=0")
                .fetch_one(store.read_pool())
                .await
                .unwrap();
        assert_eq!(outbox, 1);
        store.close_pools().await;
        let reopened = crate::storage::SessionStore::open_existing(
            "config".into(),
            dir.path().join("session"),
        )
        .await
        .unwrap();
        let actual = get(reopened.read_pool()).await.unwrap().unwrap();
        assert_eq!(actual.binding, original.binding);
        assert_eq!(actual.revision, 2);
        assert_ne!(actual.execution.model_id, "first");
        let archive = dir.path().join("config.zip");
        super::super::maintenance::export(reopened.read_pool(), &archive)
            .await
            .unwrap();
        let path = dir.path().join("import/conversation.db");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        super::super::maintenance::import(&archive, &path, "import")
            .await
            .unwrap();
        let imported =
            crate::storage::SessionStore::open_existing("import".into(), path.parent().unwrap())
                .await
                .unwrap();
        let imported = get(imported.read_pool()).await.unwrap().unwrap();
        assert_eq!(imported.binding, actual.binding);
        assert_eq!(imported.revision, actual.revision);
        let home = crate::storage::DataHome::open(dir.path().join("other-host"))
            .await
            .unwrap();
        let id = home
            .import_conversation(
                "import-config",
                "archive",
                &std::fs::read(&archive).unwrap(),
            )
            .await
            .unwrap();
        use crate::database::model::Table;
        let routed = crate::database::model::SessionData::find_by_id(home.db_pool(), &id)
            .await
            .unwrap();
        assert_eq!(routed.project_id, actual.binding.project_id);
        assert_eq!(
            routed.workspace_path,
            actual.binding.workspace.canonical_path
        );
        assert_eq!(
            routed.current_model_id.as_deref(),
            Some(actual.execution.model_id.as_str())
        );
    }
}
