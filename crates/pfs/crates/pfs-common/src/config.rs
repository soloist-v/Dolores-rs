use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Server configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerConfig {
    /// Listen address for IPC (TCP)
    #[serde(default = "default_listen_addr")]
    pub listen_addr: String,

    /// Root directory for all process files
    #[serde(default = "default_proc_root")]
    pub proc_root: PathBuf,

    /// Web UI listen address
    #[serde(default = "default_web_addr")]
    pub web_addr: String,

    /// Auto-clean exited processes after N minutes (0 = never)
    #[serde(default)]
    pub auto_clean_minutes: u64,
}

fn default_listen_addr() -> String {
    "127.0.0.1:9527".to_string()
}

fn default_proc_root() -> PathBuf {
    PathBuf::from("./pfs_proc")
}

fn default_web_addr() -> String {
    "127.0.0.1:9528".to_string()
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            listen_addr: default_listen_addr(),
            proc_root: default_proc_root(),
            web_addr: default_web_addr(),
            auto_clean_minutes: 0,
        }
    }
}

/// Client configuration (project-level .pfs/config.yaml)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientConfig {
    /// Server address
    pub server: ServerAddr,

    /// Process directory for this project (relative to project root)
    #[serde(default = "default_proc_dir")]
    pub proc_dir: String,
}

fn default_proc_dir() -> String {
    "./proc".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerAddr {
    pub addr: String,
}

impl ClientConfig {
    /// Load config from a .pfs/config.yaml file
    pub fn load_from_file(path: &std::path::Path) -> Result<Self, Box<dyn std::error::Error>> {
        let content = std::fs::read_to_string(path)?;
        let config: Self = serde_yaml::from_str(&content)?;
        Ok(config)
    }

    /// Discover config by walking up from the given directory
    pub fn discover(from: &std::path::Path) -> Option<(Self, std::path::PathBuf)> {
        let mut dir = Some(from.to_path_buf());
        while let Some(d) = dir {
            let config_path = d.join(".pfs").join("config.yaml");
            if config_path.exists() {
                match Self::load_from_file(&config_path) {
                    Ok(config) => return Some((config, d)),
                    Err(e) => {
                        tracing::warn!("failed to load {}: {}", config_path.display(), e);
                    }
                }
            }
            dir = d.parent().map(|p| p.to_path_buf());
        }
        None
    }
}
