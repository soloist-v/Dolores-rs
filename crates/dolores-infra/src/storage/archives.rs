//! Product routing for imported self-contained conversation archives.
use super::DataHome;
use crate::database::model::{
    AgentKind, DEFAULT_PROJECT_ID, SessionData, SessionStatus, Table, WorkspaceKind,
};
use anyhow::{Result, ensure};
use dolores_core::agent::journal::AgentJournal;
use fs2::FileExt;

impl DataHome {
    pub async fn import_conversation(&self, key: &str, name: &str, bytes: &[u8]) -> Result<String> {
        ensure!(!key.trim().is_empty(), "an import command key is required");
        let fingerprint = blake3::hash(&serde_json::to_vec(&(
            name,
            blake3::hash(bytes).to_hex().as_str(),
        ))?)
        .to_hex()
        .to_string();
        sqlx::query("CREATE TABLE IF NOT EXISTS conversation_imports(command_key TEXT PRIMARY KEY,fingerprint TEXT NOT NULL,session_id TEXT NOT NULL,phase TEXT NOT NULL,name TEXT NOT NULL)").execute(self.db_pool()).await?;
        let candidate = uuid::Uuid::now_v7().to_string();
        sqlx::query("INSERT INTO conversation_imports VALUES(?,?,?,'reserved',?) ON CONFLICT(command_key) DO NOTHING").bind(key).bind(&fingerprint).bind(candidate).bind(name).execute(self.db_pool()).await?;
        let (original, id, phase): (String, String, String) = sqlx::query_as(
            "SELECT fingerprint,session_id,phase FROM conversation_imports WHERE command_key=?",
        )
        .bind(key)
        .fetch_one(self.db_pool())
        .await?;
        ensure!(
            original == fingerprint,
            "import command key reused with different content"
        );
        if phase == "ready" {
            SessionData::find_by_id(self.db_pool(), &id).await?;
            return Ok(id);
        }
        let directory = self.sessions_dir().join(&id);
        tokio::fs::create_dir_all(&directory).await?;
        let ownership = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("import.lock"))?;
        ownership.try_lock_exclusive()?;
        let source = directory.join("import-source.sqlite");
        tokio::fs::write(&source, bytes).await?;
        std::fs::OpenOptions::new()
            .write(true)
            .open(&source)?
            .sync_all()?;
        let destination = directory.join("conversation.db");
        if !destination.exists() {
            super::conversation::maintenance::import(&source, &destination, &id).await?;
        }
        let store = super::SessionStore::open_existing(id.clone(), &directory).await?;
        let journal = crate::agent::journal::SqliteAgentJournal::new(store.clone(), None);
        journal.open(&id).await?;
        journal.close().await?;
        let configuration = super::conversation::configuration::get(store.read_pool()).await?;
        let workspace = self.workspaces_dir().join(&id);
        if configuration.is_none() {
            tokio::fs::create_dir_all(&workspace).await?;
        }
        let now = chrono::Utc::now();
        let mut session = SessionData {
            id: id.clone(),
            name: if name.trim().is_empty() {
                "Imported conversation".into()
            } else {
                name.into()
            },
            agent_kind: AgentKind::Main,
            parent_id: None,
            current_model_id: None,
            project_id: DEFAULT_PROJECT_ID.into(),
            workspace_path: workspace.to_string_lossy().into_owned(),
            workspace_kind: WorkspaceKind::Managed,
            session_dir: directory.to_string_lossy().into_owned(),
            status: SessionStatus::Ready,
            extra_data: Default::default(),
            conversation_path: destination.to_string_lossy().into_owned(),
            latest_usage_json: None,
            created_at: now,
            updated_at: now,
        };
        if let Some(config) = &configuration {
            session.project_id = config.binding.project_id.clone();
            session.workspace_path = config.binding.workspace.canonical_path.clone();
            session.workspace_kind =
                serde_json::from_value(serde_json::json!(config.binding.workspace.kind))?;
            session.current_model_id = Some(config.execution.model_id.clone());
            session.extra_data.model_additional_params = config.execution.model_parameters.clone();
        }
        let mut tx = self.db_pool().begin().await?;
        if configuration.is_some() {
            // Preserve the bound identity even if the original project is not
            // present on this host. Import never rewrites the local binding.
            sqlx::query("INSERT INTO projects(id,name,root_path,metadata_json,created_at,updated_at) VALUES(?,?,NULL,'{\"archived\":true,\"imported\":true}',?,?) ON CONFLICT(id) DO NOTHING")
               .bind(&session.project_id).bind(format!("Imported project {}",session.project_id)).bind(now).bind(now).execute(&mut *tx).await?;
        }
        session.upsert_in(&mut tx).await?;
        crate::database::model::SessionMcpServerRuleData {
            session_id: id.clone(),
            target_id: crate::session::resource::SESSION_RESOURCE_WILDCARD.into(),
            effect: crate::database::model::SessionRuleEffect::Include,
        }
        .upsert_in(&mut tx)
        .await?;
        sqlx::query("UPDATE conversation_imports SET phase='ready' WHERE command_key=?")
            .bind(key)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        store.close_pools().await;
        let _ = tokio::fs::remove_file(source).await;
        Ok(id)
    }
}
