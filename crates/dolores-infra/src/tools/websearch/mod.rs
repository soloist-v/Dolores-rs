mod config;
mod tool_impl;

use crate::tools::core::error::ToolError;
use crate::tools::{Invocation, SideEffect, ToolOutput, ToolSchema};
use anyhow::Result;
use async_trait::async_trait;
use serde_json::{Value, json};
pub const NAME: &str = "websearch";
pub fn create_websearch_tool(config: Option<Value>) -> Result<crate::tools::Tool> {
    let config = config::WebsearchToolConfig::from_value(config)?;
    Ok((WebsearchTool { config }).into_tool())
}

struct WebsearchTool {
    config: config::WebsearchToolConfig,
}

impl WebsearchTool {
    pub(crate) fn into_tool(self) -> crate::tools::Tool {
        let schema = {
            ToolSchema {
            name: NAME.to_string(),
            description: "Search the web using no-API-key providers. Supported providers: duckduckgo for general web search, arxiv for academic papers. Use this when current or external web information is needed.".to_string(),
            parameters: json!({
            "provider": "string optional -- duckduckgo or arxiv, default duckduckgo",
            "query": "string -- search query; optional only when provider=arxiv and id_list is provided",
            "max_results": "integer optional -- max results, default 5, max 20",
            "language": "string optional -- language code for providers that support it",
            "region": "string optional -- region code for providers that support it",
            "safe_search": "string optional -- off, moderate, or strict",
            "id_list": "string optional -- arxiv only, comma-separated arXiv ids",
            "start": "integer optional -- arxiv only, pagination offset",
            "sort_by": "string optional -- arxiv only: relevance, submitted_date, or last_updated_date",
            "sort_order": "string optional -- arxiv only: ascending or descending",
            "timeout_ms": "integer optional -- request timeout in milliseconds, default 15000, max 30000"
            }),
            strict: None,
        }
        };
        let mut metadata = crate::tools::ToolMetadata::new(schema, "websearch");
        metadata.policy.parallel_safe = true;
        metadata.policy.side_effect = SideEffect::Network;
        metadata.policy.idempotent = true;
        metadata.emoji = "🌐";
        crate::tools::Tool::client(metadata, self)
    }
}

#[async_trait]
impl crate::tools::ToolExecutor for WebsearchTool {
    async fn execute(&self, args: Value, _ctx: &Invocation) -> Result<ToolOutput, ToolError> {
        Ok(ToolOutput::Json(
            tool_impl::websearch(args, self.config.clone()).await?,
        ))
    }
}
