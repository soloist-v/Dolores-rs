use crate::tools::ToolSpec;
use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use websearch::providers::{ArxivProvider, DuckDuckGoProvider};
use websearch::types::{SafeSearch, SearchProvider, SortBy, SortOrder};
use websearch::{SearchOptions, web_search};

const DEFAULT_MAX_RESULTS: u32 = 5;
const MAX_RESULTS_LIMIT: u32 = 20;
const DEFAULT_RETRY_COUNT: u32 = 5;
const MAX_RETRY_COUNT: u32 = 20;
const RETRY_DELAY_MS: u64 = 1_000;

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
struct WebsearchToolConfig {
    retry_count: u32,
}

impl Default for WebsearchToolConfig {
    fn default() -> Self {
        Self {
            retry_count: DEFAULT_RETRY_COUNT,
        }
    }
}

impl WebsearchToolConfig {
    fn from_value(value: Option<Value>) -> Result<Self> {
        let config = match value {
            Some(value) => serde_json::from_value(value)
                .context("websearch builtin config must be an object")?,
            None => Self::default(),
        };
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        if self.retry_count > MAX_RETRY_COUNT {
            bail!("websearch config retry_count must be <= {MAX_RETRY_COUNT}");
        }
        Ok(())
    }
}

pub fn create_websearch_tool(config: Option<Value>) -> Result<ToolSpec> {
    let config = WebsearchToolConfig::from_value(config)?;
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
        move |args: Value| {
            let config = config.clone();
            async move { run_websearch(args, config).await }
        },
    );
    tool.is_readonly = true;
    tool.examples
        .push(r#"{"query":"Rust async runtime comparison","max_results":5}"#.to_string());
    tool.examples.push(
        r#"{"provider":"arxiv","query":"large language model agents","max_results":5,"sort_by":"submitted_date","sort_order":"descending"}"#.to_string(),
    );
    Ok(tool)
}

async fn run_websearch(args: Value, config: WebsearchToolConfig) -> Result<Value> {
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

    validate_provider_name(&provider_name)?;
    let request = WebsearchRequest {
        provider_name,
        query,
        id_list,
        max_results,
        language: optional_string(args.get("language")),
        region: optional_string(args.get("region")),
        safe_search: parse_safe_search(args.get("safe_search"))?,
        start: optional_u32(args.get("start"))?,
        sort_by: parse_sort_by(args.get("sort_by"))?,
        sort_order: parse_sort_order(args.get("sort_order"))?,
        timeout_ms,
    };
    let retry_count = config.retry_count;
    let results = search_with_retries(&request, retry_count).await?;

    let count = results.len();
    Ok(json!({
        "provider": request.provider_name,
        "results": results,
        "count": count,
        "max_results": max_results,
        "retry_count": retry_count,
    }))
}

struct WebsearchRequest {
    provider_name: String,
    query: String,
    id_list: Option<String>,
    max_results: u32,
    language: Option<String>,
    region: Option<String>,
    safe_search: Option<SafeSearch>,
    start: Option<u32>,
    sort_by: Option<SortBy>,
    sort_order: Option<SortOrder>,
    timeout_ms: u64,
}

async fn search_with_retries(
    request: &WebsearchRequest,
    retry_count: u32,
) -> Result<Vec<websearch::types::SearchResult>> {
    let max_attempts = retry_count.saturating_add(1);
    let mut last_error = None;
    for attempt in 1..=max_attempts {
        match web_search(SearchOptions {
            query: request.query.clone(),
            id_list: request.id_list.clone(),
            max_results: Some(request.max_results),
            language: request.language.clone(),
            region: request.region.clone(),
            safe_search: request.safe_search.clone(),
            start: request.start,
            sort_by: request.sort_by.clone(),
            sort_order: request.sort_order.clone(),
            timeout: Some(request.timeout_ms),
            provider: create_provider(&request.provider_name)?,
            ..Default::default()
        })
        .await
        {
            Ok(results) => return Ok(results),
            Err(exc) => {
                last_error = Some(exc);
                if attempt < max_attempts {
                    tokio::time::sleep(std::time::Duration::from_millis(RETRY_DELAY_MS)).await;
                }
            }
        }
    }
    Err(last_error
        .map(Into::into)
        .unwrap_or_else(|| anyhow!("websearch failed without an error")))
}

fn validate_provider_name(provider_name: &str) -> Result<()> {
    create_provider(provider_name).map(|_| ())
}

fn create_provider(provider_name: &str) -> Result<Box<dyn SearchProvider>> {
    match provider_name {
        "duckduckgo" | "ddg" => Ok(Box::new(DuckDuckGoProvider::new())),
        "arxiv" => Ok(Box::new(ArxivProvider::new())),
        other => bail!("unsupported no-key websearch provider: {other}"),
    }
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
