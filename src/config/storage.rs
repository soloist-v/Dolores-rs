use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct StorageConfig {
    #[serde(alias = "memory_space_dir")]
    pub private_dir: String,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            private_dir: ".dolores".to_string(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ObservabilityConfig {
    pub sqlite_path: String,
}

impl Default for ObservabilityConfig {
    fn default() -> Self {
        Self {
            sqlite_path: "logs/agent_runs.sqlite".to_string(),
        }
    }
}
