use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct ToolsConfig {
    pub manifests: Vec<String>,
    pub command_timeout_max_ms: u64,
}

impl Default for ToolsConfig {
    fn default() -> Self {
        Self {
            manifests: vec![
                "${exe_dir}/tools/**/*.yaml".to_string(),
                "${data_home}/tools/**/*.yaml".to_string(),
            ],
            command_timeout_max_ms: 120_000,
        }
    }
}
