use anyhow::{bail, Context};
use serde::Deserialize;
use serde_json::Value;
const MAX_ACTIVE_PROCESSES: usize = 8;
const DEFAULT_TAIL_BYTES: u64 = 8_000;
const MAX_TAIL_BYTES: u64 = 32_000;
const DEFAULT_WAIT_MS: u64 = 500;
const MAX_WAIT_MS: u64 = 300_000;

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub(crate) struct PfsToolConfig {
    pub(crate) max_active_processes: usize,
    pub(crate) default_tail_bytes: u64,
    pub(crate) max_tail_bytes: u64,
    pub(crate) default_wait_ms: u64,
    pub(crate) max_wait_ms: u64,
}

impl Default for PfsToolConfig {
    fn default() -> Self {
        Self {
            max_active_processes: MAX_ACTIVE_PROCESSES,
            default_tail_bytes: DEFAULT_TAIL_BYTES,
            max_tail_bytes: MAX_TAIL_BYTES,
            default_wait_ms: DEFAULT_WAIT_MS,
            max_wait_ms: MAX_WAIT_MS,
        }
    }
}

impl PfsToolConfig {
    pub(crate) fn from_value(value: Option<Value>) -> anyhow::Result<Self> {
        let config = match value {
            Some(value) => serde_json::from_value(value)
                .context("terminal builtin config must be an object with numeric limit fields")?,
            None => Self::default(),
        };
        config.validate()?;
        Ok(config)
    }

    pub(crate) fn validate(&self) -> anyhow::Result<()> {
        if self.max_active_processes == 0 {
            bail!("terminal config max_active_processes must be greater than 0");
        }
        if self.max_tail_bytes == 0 {
            bail!("terminal config max_tail_bytes must be greater than 0");
        }
        if self.default_tail_bytes == 0 {
            bail!("terminal config default_tail_bytes must be greater than 0");
        }
        if self.default_tail_bytes > self.max_tail_bytes {
            bail!("terminal config default_tail_bytes must be <= max_tail_bytes");
        }
        if self.default_wait_ms > self.max_wait_ms {
            bail!("terminal config default_wait_ms must be <= max_wait_ms");
        }
        Ok(())
    }
}
