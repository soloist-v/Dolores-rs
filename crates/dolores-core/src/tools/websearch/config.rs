use anyhow::{Context, bail};
use serde::Deserialize;
use serde_json::Value;

pub(crate) const DEFAULT_MAX_RESULTS: u32 = 5;
pub(crate) const MAX_RESULTS_LIMIT: u32 = 20;
pub(crate) const DEFAULT_RETRY_COUNT: u32 = 5;
pub(crate) const MAX_RETRY_COUNT: u32 = 20;
pub(crate) const RETRY_DELAY_MS: u64 = 1_000;

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub(crate) struct WebsearchToolConfig {
    pub(crate) retry_count: u32,
}

impl Default for WebsearchToolConfig {
    fn default() -> Self {
        Self {
            retry_count: DEFAULT_RETRY_COUNT,
        }
    }
}

impl WebsearchToolConfig {
    pub(crate) fn from_value(value: Option<Value>) -> anyhow::Result<Self> {
        let config = match value {
            Some(value) => serde_json::from_value(value)
                .context("websearch builtin config must be an object")?,
            None => Self::default(),
        };
        config.validate()?;
        Ok(config)
    }

    pub(crate) fn validate(&self) -> anyhow::Result<()> {
        if self.retry_count > MAX_RETRY_COUNT {
            bail!("websearch config retry_count must be <= {MAX_RETRY_COUNT}");
        }
        Ok(())
    }
}
