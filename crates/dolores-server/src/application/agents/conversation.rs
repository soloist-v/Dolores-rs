//! Canonical records and disposable preview share one SQLite read snapshot.
use super::super::CoreService;
use dolores_infra::{
    database::model::{SessionData, Table},
    domain::response::QueryConversationResp,
    storage::conversation::{
        ConversationData, preview,
        reader::{self, ConversationSnapshot},
    },
};

pub struct AgentConversationView {
    pub snapshot: ConversationSnapshot,
    pub timeline: Option<QueryConversationResp>,
    pub preview: preview::PreviewPage,
}
impl CoreService {
    pub async fn agent_conversation(
        &self,
        id: &str,
        cursor: Option<&str>,
        known: Option<ConversationSnapshot>,
    ) -> anyhow::Result<AgentConversationView> {
        SessionData::find_by_id(self.ctx.data_home().db_pool(), id).await?;
        let store = self.ctx.data_home().open_session(id).await?;
        let mut tx = store.read_pool().begin().await?;
        let snapshot = reader::snapshot_on(&mut tx).await?;
        let preview = preview::page_on(&mut tx, cursor).await?;
        let unchanged = known.as_ref().is_some_and(|k| {
            k.session_id == id
                && k.generation == snapshot.generation
                && k.history_revision == snapshot.history_revision
                && k.as_of_commit == snapshot.as_of_commit
        });
        let timeline = if unchanged {
            None
        } else {
            Some(ConversationData::query_latest_on(&mut tx, 100).await?)
        };
        tx.commit().await?;
        Ok(AgentConversationView {
            snapshot,
            timeline,
            preview,
        })
    }
}
