use crate::config::Config;
use crate::service::core::CoreService;
use anyhow::Result;
use std::sync::Arc;
impl CoreService {
    pub async fn get_config(&self) -> Result<Arc<Config>> {
        Ok(self.data_home.get_config().clone())
    }

    pub async fn update_config(&self, config: Config) -> Result<()> {
        self.data_home.update_config(config).await
    }
}
