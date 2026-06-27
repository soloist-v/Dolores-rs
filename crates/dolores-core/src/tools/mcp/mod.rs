mod binding;
mod client;
mod manager;
mod render;
mod utils;

use crate::config::{render_config_template, ConfigTemplateContext, McpConfig};
use crate::database::crud::data_home as data_home_crud;
use crate::database::model::{McpServerRecord, McpServerTransport};
use crate::tools::{ToolHandlerOutput, ToolInvocationContext, ToolSpec};
use anyhow::{anyhow, bail, Context, Result};
use client::McpClient;
use http::{HeaderName, HeaderValue};
use manager::McpManager;
use render::render_server_templates;
use rmcp::model::{CallToolRequestParams, JsonObject};
use rmcp::service::RunningService;
use rmcp::transport::{
    streamable_http_client::StreamableHttpClientTransportConfig, StreamableHttpClientTransport,
    TokioChildProcess,
};
use rmcp::{RoleClient, ServiceExt};
use serde_json::{Map, Value};
use sqlx::SqlitePool;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::env;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use tokio::process::Command;
use tokio::sync::Mutex;
use tokio::time::{timeout, Duration};

pub async fn create_mcp_tools(
    pool: SqlitePool,
    config: &McpConfig,
    template_context: &ConfigTemplateContext,
) -> Result<Vec<ToolSpec>> {
    if config.servers.is_empty() {
        return Ok(Vec::new());
    }
    let mut servers = Vec::new();
    for name in &config.servers {
        match data_home_crud::get_mcp_server_by_name(&pool, name).await {
            Ok(Some(server)) => match render_server_templates(server, template_context) {
                Ok(server) => servers.push(server),
                Err(exc) => {
                    tracing::warn!(
                        "skipping MCP server {} template render: {exc:#}",
                        name.trim()
                    )
                }
            },
            Ok(None) => tracing::warn!("configured MCP server not found: {}", name.trim()),
            Err(exc) => tracing::warn!("failed to load MCP server {}: {exc:#}", name.trim()),
        }
    }
    let manager = McpManager::connect(servers).await?;
    manager.list_tools().await
}
