use super::CoreService;
use dolores_infra::{
    database::model::{SessionData, Table},
    storage::conversation::file_changes,
};

impl CoreService {
    /// Each root stores evidence from its inherited file tools. Child views use
    /// that root store too, without opening an agent or granting tool authority.
    async fn file_change_store(
        &self,
        session_id: &str,
    ) -> anyhow::Result<dolores_infra::storage::SessionStore> {
        let mut session =
            SessionData::find_by_id(self.ctx.data_home().db_pool(), session_id).await?;
        let mut seen = std::collections::HashSet::new();
        while let Some(parent) = session.parent_id.clone() {
            anyhow::ensure!(seen.insert(session.id), "invalid session ancestry");
            session = SessionData::find_by_id(self.ctx.data_home().db_pool(), &parent).await?;
        }
        self.ctx.data_home().open_session(&session.id).await
    }
    pub async fn file_changes(
        &self,
        session_id: &str,
        run_ids: Option<&[String]>,
    ) -> anyhow::Result<Vec<file_changes::RunFileChanges>> {
        let store = self.file_change_store(session_id).await?;
        file_changes::list_for_runs(store.read_pool(), run_ids).await
    }
    pub async fn file_change_diff(
        &self,
        session_id: &str,
        run_id: &str,
        path: &str,
    ) -> anyhow::Result<file_changes::FileDiff> {
        let store = self.file_change_store(session_id).await?;
        file_changes::diff(store.read_pool(), run_id, path).await
    }
}
