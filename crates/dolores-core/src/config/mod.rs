mod agent;
mod default;
mod template;
mod tools;

pub use agent::{DEFAULT_SYSTEM_PROMPT, IDENTITY, builtin_agent_rules};
pub use default::ModelDefault;
use serde::{Deserialize, Serialize};
use std::path::Path;
pub use template::ConfigTemplateContext;
pub use tools::TOOLS_DIRS;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub default: ModelDefault,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            default: ModelDefault {
                main: None,
                recovery: None,
                subagent: vec![],
            },
        }
    }
}

impl Config {
    pub async fn load(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let path = path.as_ref();
        let content = tokio::fs::read_to_string(path).await?;
        let cfg = toml::from_str(&content)?;
        Ok(cfg)
    }

    pub async fn save(&self, path: impl AsRef<Path>) -> anyhow::Result<()> {
        let path = path.as_ref();
        if let Some(p) = path.parent() {
            tokio::fs::create_dir_all(p).await?;
        }
        let content = toml::to_string(self)?;
        tokio::fs::write(path, content).await?;
        Ok(())
    }
}
