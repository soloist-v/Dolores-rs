mod config;
mod tool_impl;

use crate::tools::ToolSpec;
use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::{Value, json};
use websearch::types::SearchProvider;
pub const NAME: &str = "websearch";
pub fn create_websearch_tool(config: Option<Value>) -> Result<ToolSpec> {
    let config = config::WebsearchToolConfig::from_value(config)?;
    let mut tool = ToolSpec::new(
        NAME,
        "Search the web using no-API-key providers. Supported providers: duckduckgo for general web search, arxiv for academic papers. Use this when current or external web information is needed.",
        json!({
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
        move |args: Value| tool_impl::websearch(args, config.clone()),
    );
    tool.is_readonly = true;
    tool.examples
        .push(r#"{"query":"Rust async runtime comparison","max_results":5}"#.to_string());
    tool.examples.push(
        r#"{"provider":"arxiv","query":"large language model agents","max_results":5,"sort_by":"submitted_date","sort_order":"descending"}"#.to_string(),
    );
    Ok(tool)
}
