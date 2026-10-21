use crate::application::CoreService;
use anyhow::Result;
use dolores_infra::config::Config;
use std::sync::Arc;
impl CoreService {
    pub async fn get_config(&self) -> Result<Arc<Config>> {
        Ok(self.ctx.data_home().get_config().clone())
    }

    pub async fn update_config(&self, config: Config) -> Result<()> {
        self.ctx.data_home().update_config(config).await
    }
}
