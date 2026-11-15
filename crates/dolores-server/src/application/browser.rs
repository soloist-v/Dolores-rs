use super::CoreService;
use dolores_infra::{
    database::model::{SessionData, Table},
    session::create_or_open_session,
};

impl CoreService {
    async fn browser_root(&self, session_id: &str) -> anyhow::Result<String> {
        anyhow::ensure!(!session_id.trim().is_empty(), "Session id is required");
        let mut id = session_id.to_owned();
        let mut seen = std::collections::HashSet::new();
        loop {
            anyhow::ensure!(seen.insert(id.clone()), "Session ancestry contains a cycle");
            let session = SessionData::find_by_id(self.ctx.data_home().db_pool(), &id).await?;
            match session.parent_id {
                Some(parent) => id = parent,
                None => return Ok(id),
            }
        }
    }
    pub async fn session_browser_state(
        &self,
        session_id: &str,
    ) -> anyhow::Result<crate::BrowserState> {
        let root = self.browser_root(session_id).await?;
        Ok(self.ctx.browser().state(&root))
    }
    pub async fn show_session_browser(
        &self,
        session_id: &str,
    ) -> anyhow::Result<crate::BrowserState> {
        let root = self.browser_root(session_id).await?;
        let browser = self.ctx.browser();
        anyhow::ensure!(
            browser.available(),
            "The server host does not provide a WebView browser"
        );
        // Use the same admission as user input: loading an idle root must never
        // manufacture a second toolset or duplicate a concurrently starting agent.
        let admission = self.input_admission(format!("session:{root}")).await;
        if let Some(handle) = self.ctx.agent_manager().get(&root) {
            anyhow::ensure!(
                handle.alive(),
                "The root agent is stopping; try again when it has stopped"
            );
        } else {
            create_or_open_session(Some(root.clone()), None, None, None, &self.ctx).await?;
        }
        drop(admission);
        browser.show(&root).await
    }
    pub async fn close_session_browser(
        &self,
        session_id: &str,
    ) -> anyhow::Result<crate::BrowserState> {
        let root = self.browser_root(session_id).await?;
        self.ctx.browser().close_window(&root).await
    }
}

#[cfg(test)]
mod tests;
