use super::CoreService;
use anyhow::Result;
use dolores_infra::{
    database::model::{SessionData, Table},
    storage::conversation::{maintenance, schema},
};
use std::path::Path;

impl CoreService {
    pub async fn request_conversation_context(
        &self,
        session: &str,
        run: &str,
        step: usize,
    ) -> Result<dolores_infra::storage::conversation::reader::AdoptedContext> {
        SessionData::find_by_id(self.ctx.data_home().db_pool(), session).await?;
        let store = self.ctx.data_home().open_session(session).await?;
        dolores_infra::storage::conversation::reader::request_context(store.read_pool(), run, step)
            .await
    }
    pub async fn conversation_storage_status(&self, session: &str) -> Result<serde_json::Value> {
        SessionData::find_by_id(self.ctx.data_home().db_pool(), session).await?;
        let store = self.ctx.data_home().open_session(session).await?;
        let mut read = store.read_pool().begin().await?;
        let snapshot = dolores_infra::storage::conversation::reader::snapshot_on(&mut read).await?;
        read.commit().await?;
        Ok(serde_json::json!({"schemaVersion":schema::VERSION,"snapshot":snapshot}))
    }
    /// Export never starts an agent or materializes a tool resource.
    pub async fn export_conversation(&self, session: &str, destination: &Path) -> Result<()> {
        SessionData::find_by_id(self.ctx.data_home().db_pool(), session).await?;
        let store = self.ctx.data_home().open_session(session).await?;
        maintenance::export(store.read_pool(), destination).await
    }
    pub async fn export_conversation_bytes(&self, session: &str) -> Result<Vec<u8>> {
        let staging = dolores_infra::storage::conversation::maintenance::export_staging()?;
        let path = staging.path().join("conversation.dolores.zip");
        self.export_conversation(session, &path).await?;
        Ok(tokio::fs::read(&path).await?)
    }
    /// Import uses a durable command identity. Retrying after a lost response
    /// resolves the same Session; it never creates a second archive or run.
    pub async fn import_conversation(
        &self,
        key: &str,
        name: &str,
        bytes: Vec<u8>,
    ) -> Result<String> {
        let _admission = self.input_admission(format!("import:{key}")).await;
        let home = self.ctx.data_home();
        let id = home.import_conversation(key, name, &bytes).await?;
        dolores_infra::events::notify::service_notify(
            dolores_infra::events::notify::ServiceNotification::session_changed(&id),
        );
        Ok(id)
    }
}
