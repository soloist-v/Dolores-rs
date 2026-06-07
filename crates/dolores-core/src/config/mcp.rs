use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct McpConfig {
    pub servers: Vec<String>,
}

impl McpConfig {
    pub fn validate(&self) -> Result<()> {
        let mut seen = HashSet::new();
        for server in &self.servers {
            let server = server.trim();
            if server.is_empty() {
                bail!("mcp.servers must not contain empty server names");
            }
            if !seen.insert(server.to_string()) {
                bail!("mcp.servers contains duplicate server name: {server}");
            }
        }
        Ok(())
    }
}
