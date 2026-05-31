use crate::tools::ToolSpec;
use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use websearch::providers::{ArxivProvider, DuckDuckGoProvider};
use websearch::types::{SafeSearch, SearchProvider, SortBy, SortOrder};
use websearch::{SearchOptions, web_search};

const DEFAULT_MAX_RESULTS: u32 = 5;
const MAX_RESULTS_LIMIT: u32 = 20;

pub fn create_websearch_tool(_config: Option<Value>) -> Result<ToolSpec> {
    let mut tool = ToolSpec::new(
        "websearch",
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
        move |args: Value| async move { run_websearch(args).await },
    );
    tool.is_readonly = true;
    tool.examples
        .push(r#"{"query":"Rust async runtime comparison","max_results":5}"#.to_string());
    tool.examples.push(
        r#"{"provider":"arxiv","query":"large language model agents","max_results":5,"sort_by":"submitted_date","sort_order":"descending"}"#.to_string(),
    );
    Ok(tool)
}

async fn run_websearch(args: Value) -> Result<Value> {
    let provider_name = args
        .get("provider")
        .and_then(Value::as_str)
        .unwrap_or("duckduckgo")
        .trim()
        .to_ascii_lowercase();
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let id_list = optional_string(args.get("id_list"));
    if query.is_empty() && id_list.is_none() {
        bail!("websearch requires query, or id_list for provider=arxiv");
    }

    let max_results = args
        .get("max_results")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_MAX_RESULTS as u64)
        .min(MAX_RESULTS_LIMIT as u64) as u32;
    let timeout_ms = args
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .unwrap_or(15_000)
        .min(30_000);

    let provider: Box<dyn SearchProvider> = match provider_name.as_str() {
        "duckduckgo" | "ddg" => Box::new(DuckDuckGoProvider::new()),
        "arxiv" => Box::new(ArxivProvider::new()),
        other => bail!("unsupported no-key websearch provider: {other}"),
    };

    let results = web_search(SearchOptions {
        query,
        id_list,
        max_results: Some(max_results),
        language: optional_string(args.get("language")),
        region: optional_string(args.get("region")),
        safe_search: parse_safe_search(args.get("safe_search"))?,
        start: optional_u32(args.get("start"))?,
        sort_by: parse_sort_by(args.get("sort_by"))?,
        sort_order: parse_sort_order(args.get("sort_order"))?,
        timeout: Some(timeout_ms),
        provider,
        ..Default::default()
    })
    .await?;

    let count = results.len();
    Ok(json!({
        "provider": provider_name,
        "results": results,
        "count": count,
        "max_results": max_results,
    }))
}

fn optional_string(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToString::to_string)
}

fn optional_u32(value: Option<&Value>) -> Result<Option<u32>> {
    value
        .map(|value| {
            value
                .as_u64()
                .ok_or_else(|| anyhow!("expected integer"))
                .and_then(|value| u32::try_from(value).map_err(|_| anyhow!("integer too large")))
        })
        .transpose()
}

fn parse_safe_search(value: Option<&Value>) -> Result<Option<SafeSearch>> {
    let Some(value) = optional_string(value) else {
        return Ok(None);
    };
    match value.to_ascii_lowercase().as_str() {
        "off" => Ok(Some(SafeSearch::Off)),
        "moderate" => Ok(Some(SafeSearch::Moderate)),
        "strict" => Ok(Some(SafeSearch::Strict)),
        other => bail!("unsupported safe_search: {other}"),
    }
}

fn parse_sort_by(value: Option<&Value>) -> Result<Option<SortBy>> {
    let Some(value) = optional_string(value) else {
        return Ok(None);
    };
    match value.to_ascii_lowercase().replace('-', "_").as_str() {
        "relevance" => Ok(Some(SortBy::Relevance)),
        "submitted_date" | "submitteddate" => Ok(Some(SortBy::SubmittedDate)),
        "last_updated_date" | "lastupdateddate" => Ok(Some(SortBy::LastUpdatedDate)),
        other => bail!("unsupported sort_by: {other}"),
    }
}

fn parse_sort_order(value: Option<&Value>) -> Result<Option<SortOrder>> {
    let Some(value) = optional_string(value) else {
        return Ok(None);
    };
    match value.to_ascii_lowercase().as_str() {
        "ascending" | "asc" => Ok(Some(SortOrder::Ascending)),
        "descending" | "desc" => Ok(Some(SortOrder::Descending)),
        other => bail!("unsupported sort_order: {other}"),
    }
}
