mod config;
mod tool_impl;

use crate::tools::core::error::ToolError;
use crate::tools::{SideEffect, ToolHandler, ToolHandlerOutput, ToolInvocationContext, ToolSchema};
use anyhow::Result;
use async_trait::async_trait;
use serde_json::{Value, json};
pub const NAME: &str = "websearch";
pub fn create_websearch_tool(config: Option<Value>) -> Result<Box<dyn ToolHandler>> {
    let config = config::WebsearchToolConfig::from_value(config)?;
    Ok(Box::new(WebsearchTool { config }))
}

struct WebsearchTool {
    config: config::WebsearchToolConfig,
}

#[async_trait]
impl ToolHandler for WebsearchTool {
    fn name(&self) -> &str {
        NAME
    }
    fn toolset(&self) -> &'static str {
        "websearch"
    }
    fn schema(&self) -> ToolSchema {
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
    }
    async fn execute(
        &self,
        args: Value,
        _ctx: &ToolInvocationContext,
    ) -> Result<ToolHandlerOutput, ToolError> {
        Ok(ToolHandlerOutput::Json(
            tool_impl::websearch(args, self.config.clone()).await?,
        ))
    }
    fn parallel_safe(&self) -> bool {
        true
    }
    fn side_effect(&self) -> SideEffect {
        SideEffect::Network
    }
    fn idempotent(&self) -> bool {
        true
    }
    fn emoji(&self) -> &'static str {
        "🌐"
    }
    fn examples(&self) -> Vec<String> {
        vec![
            r#"{"query":"Rust async runtime comparison","max_results":5}"#.to_string(),
            r#"{"provider":"arxiv","query":"large language model agents","max_results":5,"sort_by":"submitted_date","sort_order":"descending"}"#.to_string(),
        ]
    }
}
