use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures_util::stream::{self, StreamExt};
use rmcp::model::ResourceContents;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

use super::McpRuntime;
use super::client::McpClient;
use crate::tools::core::error::ToolError;
use crate::tools::{Invocation, SideEffect, ToolOutput, ToolSchema};

const INLINE_TEXT_BYTES: usize = 64 * 1024;
const MAX_RESOURCE_BYTES: usize = 16 * 1024 * 1024;
const MAX_LIST_RESULT_BYTES: usize = 1024 * 1024;
const MAX_CURSOR_BYTES: usize = 16 * 1024;
const MAX_CONCURRENT_SERVERS: usize = 4;

pub fn create_mcp_resource_tools(runtime: McpRuntime) -> Vec<crate::tools::Tool> {
    vec![
        (ListMcpResources {
            runtime: runtime.clone(),
        })
        .into_tool(),
        (ListMcpResourceTemplates {
            runtime: runtime.clone(),
        })
        .into_tool(),
        (ReadMcpResource { runtime }).into_tool(),
    ]
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ListArgs {
    #[serde(default)]
    server: Option<String>,
    #[serde(default)]
    cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadArgs {
    server: String,
    uri: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct CursorEnvelope {
    version: u8,
    kind: String,
    servers: BTreeMap<String, Option<String>>,
}

#[derive(Clone, Copy)]
enum ListKind {
    Resources,
    Templates,
}

impl ListKind {
    fn name(self) -> &'static str {
        match self {
            Self::Resources => "list_mcp_resources",
            Self::Templates => "list_mcp_resource_templates",
        }
    }

    fn cursor_kind(self) -> &'static str {
        match self {
            Self::Resources => "resources",
            Self::Templates => "resource_templates",
        }
    }
}

struct ListMcpResources {
    runtime: McpRuntime,
}
struct ListMcpResourceTemplates {
    runtime: McpRuntime,
}
struct ReadMcpResource {
    runtime: McpRuntime,
}

impl ListMcpResources {
    pub(crate) fn into_tool(self) -> crate::tools::Tool {
        let schema = { list_schema(ListKind::Resources) };
        let mut metadata = crate::tools::ToolMetadata::new(schema, "mcp_resources");
        metadata.policy.side_effect = SideEffect::Network;
        metadata.policy.parallel_safe = true;
        metadata.policy.idempotent = true;
        metadata.emoji = "@";
        crate::tools::Tool::client(metadata, self)
    }
}

#[async_trait]
impl crate::tools::ToolExecutor for ListMcpResources {
    async fn execute(&self, args: Value, ctx: &Invocation) -> Result<ToolOutput, ToolError> {
        execute_list(&self.runtime, ListKind::Resources, args, ctx).await
    }
}

impl ListMcpResourceTemplates {
    pub(crate) fn into_tool(self) -> crate::tools::Tool {
        let schema = { list_schema(ListKind::Templates) };
        let mut metadata = crate::tools::ToolMetadata::new(schema, "mcp_resources");
        metadata.policy.side_effect = SideEffect::Network;
        metadata.policy.parallel_safe = true;
        metadata.policy.idempotent = true;
        metadata.emoji = "@";
        crate::tools::Tool::client(metadata, self)
    }
}

#[async_trait]
impl crate::tools::ToolExecutor for ListMcpResourceTemplates {
    async fn execute(&self, args: Value, ctx: &Invocation) -> Result<ToolOutput, ToolError> {
        execute_list(&self.runtime, ListKind::Templates, args, ctx).await
    }
}

impl ReadMcpResource {
    pub(crate) fn into_tool(self) -> crate::tools::Tool {
        let name = "read_mcp_resource".to_string();
        let schema = {
            ToolSchema {
            name: name.as_str().to_string(),
            description: "Read an exact resource URI from an MCP server already activated with mcp.load. This never starts an unloaded server.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "server": { "type": "string", "minLength": 1 },
                    "uri": { "type": "string", "minLength": 1 }
                },
                "required": ["server", "uri"],
                "additionalProperties": false
            }),
            strict: Some(true),
        }
        };
        let mut metadata = crate::tools::ToolMetadata::new(schema, "mcp_resources");
        metadata.policy.side_effect = SideEffect::Network;
        metadata.policy.parallel_safe = true;
        metadata.policy.idempotent = true;
        metadata.emoji = "@";
        crate::tools::Tool::client(metadata, self)
    }
}

#[async_trait]
impl crate::tools::ToolExecutor for ReadMcpResource {
    async fn execute(&self, args: Value, ctx: &Invocation) -> Result<ToolOutput, ToolError> {
        let args: ReadArgs = parse_args("read_mcp_resource", args)?;
        if args.server.trim().is_empty() || args.uri.trim().is_empty() {
            return Err(invalid(
                "read_mcp_resource",
                "server and uri must not be empty",
            ));
        }
        let connection = self
            .runtime
            .connections(ctx)
            .remove(&args.server)
            .ok_or_else(|| {
                invalid(
                    "read_mcp_resource",
                    format!(
                        "MCP server is not loaded: {}. Use mcp.load first",
                        args.server
                    ),
                )
            })?;
        let client = connection.lease().await?;
        if !client.supports_resources().await {
            return Err(invalid(
                "read_mcp_resource",
                format!("MCP server does not advertise resources: {}", args.server),
            ));
        }
        let result = client
            .read_resource(&args.uri)
            .await
            .map_err(|error| ToolError::other(error.to_string()))?;
        let contents = materialize_contents(result.contents, ctx)
            .await
            .map_err(|error| ToolError::other(error.to_string()))?;
        connection.spec().definition.record_success("resources/read", ctx);
        Ok(ToolOutput::Json(json!({
            "server_id": args.server,
            "uri": args.uri,
            "contents": contents
        })))
    }
}

fn list_schema(kind: ListKind) -> ToolSchema {
    ToolSchema {
        name: kind.name().to_string(),
        description: format!(
            "List MCP {} from one or all already loaded servers. Results preserve per-server errors and use an opaque cursor. This never starts unloaded servers.",
            match kind {
                ListKind::Resources => "resources",
                ListKind::Templates => "resource templates",
            }
        ),
        parameters: json!({
            "type": "object",
            "properties": {
                "server": { "type": ["string", "null"] },
                "cursor": { "type": ["string", "null"] }
            },
            "additionalProperties": false
        }),
        strict: Some(true),
    }
}

async fn execute_list(
    runtime: &McpRuntime,
    kind: ListKind,
    args: Value,
    ctx: &Invocation,
) -> Result<ToolOutput, ToolError> {
    let args: ListArgs = parse_args(kind.name(), args)?;
    let all_clients = runtime.connections(ctx);
    let clients = match args.server.as_deref() {
        Some(server) if server.trim().is_empty() => {
            return Err(invalid(kind.name(), "server must not be empty"));
        }
        Some(server) => BTreeMap::from([(
            server.to_string(),
            all_clients.get(server).cloned().ok_or_else(|| {
                invalid(
                    kind.name(),
                    format!("MCP server is not loaded: {server}. Use mcp.load first"),
                )
            })?,
        )]),
        None => all_clients,
    };
    let server_ids: BTreeSet<String> = clients.keys().cloned().collect();
    let prior = decode_cursor(kind, args.cursor.as_deref(), &server_ids)?;

    let calls = clients.into_iter().filter_map(|(server_id, client)| {
        let cursor = prior
            .as_ref()
            .and_then(|state| state.servers.get(&server_id).cloned())
            .flatten();
        if prior.is_some() && cursor.is_none() {
            return None;
        }
        Some(async move {
            let result = async {
                let client = client.lease().await?;
                let supported = client.supports_resources().await;
                let result = if !supported {
                    Err(anyhow::anyhow!("server does not advertise MCP resources"))
                } else {
                    list_one(&client, kind, cursor.clone()).await
                };
                result
            }
            .await;
            (server_id, cursor, result)
        })
    });
    let mut results = stream::iter(calls)
        .buffer_unordered(MAX_CONCURRENT_SERVERS)
        .collect::<Vec<_>>()
        .await;
    results.sort_by(|left, right| left.0.cmp(&right.0));

    let mut next_state: BTreeMap<String, Option<String>> =
        server_ids.iter().map(|id| (id.clone(), None)).collect();
    let mut servers = Vec::with_capacity(results.len());
    for (server_id, input_cursor, result) in results {
        match result {
            Ok((items, next_cursor)) => {
                next_state.insert(server_id.clone(), next_cursor);
                let items = items
                    .into_iter()
                    .map(|mut item| {
                        if let Some(object) = item.as_object_mut() {
                            object
                                .insert("server_id".to_string(), Value::String(server_id.clone()));
                        }
                        item
                    })
                    .collect::<Vec<_>>();
                servers.push(json!({ "server_id": server_id, "items": items }));
            }
            Err(error) => {
                next_state.insert(server_id.clone(), input_cursor);
                servers.push(
                    json!({ "server_id": server_id, "items": [], "error": error.to_string() }),
                );
            }
        }
    }
    let next = if next_state.values().any(Option::is_some) {
        Some(encode_cursor(CursorEnvelope {
            version: 1,
            kind: kind.cursor_kind().to_string(),
            servers: next_state,
        })?)
    } else {
        None
    };
    Ok(ToolOutput::Json(
        json!({ "servers": servers, "next": next }),
    ))
}

async fn list_one(
    client: &McpClient,
    kind: ListKind,
    cursor: Option<String>,
) -> anyhow::Result<(Vec<Value>, Option<String>)> {
    match kind {
        ListKind::Resources => {
            let result = client.list_resources(cursor).await?;
            let items = result
                .resources
                .into_iter()
                .map(serde_json::to_value)
                .collect::<Result<Vec<Value>, _>>()?;
            validate_list_size(&items)?;
            Ok((items, result.next_cursor))
        }
        ListKind::Templates => {
            let result = client.list_resource_templates(cursor).await?;
            let items = result
                .resource_templates
                .into_iter()
                .map(serde_json::to_value)
                .collect::<Result<Vec<Value>, _>>()?;
            validate_list_size(&items)?;
            Ok((items, result.next_cursor))
        }
    }
}

fn validate_list_size(items: &[Value]) -> anyhow::Result<()> {
    let bytes = serde_json::to_vec(items)?.len();
    if bytes > MAX_LIST_RESULT_BYTES {
        anyhow::bail!(
            "MCP resource list page exceeds the {} byte limit",
            MAX_LIST_RESULT_BYTES
        );
    }
    Ok(())
}

fn decode_cursor(
    kind: ListKind,
    cursor: Option<&str>,
    servers: &BTreeSet<String>,
) -> Result<Option<CursorEnvelope>, ToolError> {
    let Some(cursor) = cursor else {
        return Ok(None);
    };
    if cursor.len() > MAX_CURSOR_BYTES {
        return Err(invalid(kind.name(), "cursor is too large"));
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(cursor)
        .map_err(|_| invalid(kind.name(), "invalid opaque cursor"))?;
    let state: CursorEnvelope = serde_json::from_slice(&bytes)
        .map_err(|_| invalid(kind.name(), "invalid opaque cursor"))?;
    let cursor_servers: BTreeSet<String> = state.servers.keys().cloned().collect();
    if state.version != 1 || state.kind != kind.cursor_kind() || cursor_servers != *servers {
        return Err(invalid(
            kind.name(),
            "cursor is stale or belongs to another resource query",
        ));
    }
    Ok(Some(state))
}

fn encode_cursor(cursor: CursorEnvelope) -> Result<String, ToolError> {
    let bytes = serde_json::to_vec(&cursor).map_err(|error| ToolError::other(error.to_string()))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

async fn materialize_contents(
    contents: Vec<ResourceContents>,
    ctx: &Invocation,
) -> anyhow::Result<Vec<Value>> {
    let mut output = Vec::with_capacity(contents.len());
    let mut artifact_dir = None;
    for (index, content) in contents.into_iter().enumerate() {
        match content {
            ResourceContents::TextResourceContents {
                uri,
                mime_type,
                text,
                ..
            } => {
                let bytes = text.as_bytes();
                if bytes.len() > MAX_RESOURCE_BYTES {
                    anyhow::bail!(
                        "MCP text resource exceeds the {} byte limit",
                        MAX_RESOURCE_BYTES
                    );
                }
                if bytes.len() <= INLINE_TEXT_BYTES {
                    output.push(json!({ "type": "text", "uri": uri, "mime_type": mime_type, "text": text, "bytes": bytes.len() }));
                } else {
                    let dir = ensure_artifact_dir(ctx, &mut artifact_dir).await?;
                    let path = dir.join(format!("resource-{index}.txt"));
                    tokio::fs::write(&path, bytes).await?;
                    output.push(json!({
                        "type": "artifact", "content_type": "text", "uri": uri,
                        "mime_type": mime_type, "bytes": bytes.len(), "path": path.to_string_lossy()
                    }));
                }
            }
            ResourceContents::BlobResourceContents {
                uri,
                mime_type,
                blob,
                ..
            } => {
                let estimated = blob.len().div_ceil(4).saturating_mul(3);
                if estimated > MAX_RESOURCE_BYTES {
                    anyhow::bail!(
                        "MCP binary resource exceeds the {} byte limit",
                        MAX_RESOURCE_BYTES
                    );
                }
                let bytes = base64::engine::general_purpose::STANDARD.decode(&blob)?;
                if bytes.len() > MAX_RESOURCE_BYTES {
                    anyhow::bail!(
                        "MCP binary resource exceeds the {} byte limit",
                        MAX_RESOURCE_BYTES
                    );
                }
                let dir = ensure_artifact_dir(ctx, &mut artifact_dir).await?;
                let path = dir.join(format!("resource-{index}.bin"));
                tokio::fs::write(&path, &bytes).await?;
                output.push(json!({
                    "type": "artifact", "content_type": "binary", "uri": uri,
                    "mime_type": mime_type, "bytes": bytes.len(), "path": path.to_string_lossy()
                }));
            }
            _ => anyhow::bail!("MCP server returned an unsupported resource content type"),
        }
    }
    Ok(output)
}

async fn ensure_artifact_dir<'a>(
    ctx: &Invocation,
    current: &'a mut Option<std::path::PathBuf>,
) -> anyhow::Result<&'a std::path::PathBuf> {
    if current.is_none() {
        *current = Some(
            ctx.private_dir
                .creat_attachments_dir(&format!("mcp-resource-{}", uuid::Uuid::now_v7()))
                .await?,
        );
    }
    Ok(current.as_ref().expect("artifact directory initialized"))
}

fn parse_args<T: for<'de> Deserialize<'de>>(tool: &str, args: Value) -> Result<T, ToolError> {
    serde_json::from_value(args).map_err(|error| invalid(tool, error.to_string()))
}

fn invalid(tool: &str, message: impl Into<String>) -> ToolError {
    ToolError::InvalidArgs {
        tool: tool.to_string(),
        message: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aggregate_cursor_rejects_a_different_server_set() {
        let encoded = encode_cursor(CursorEnvelope {
            version: 1,
            kind: "resources".to_string(),
            servers: BTreeMap::from([("one".to_string(), Some("next".to_string()))]),
        })
        .unwrap();
        let error = decode_cursor(
            ListKind::Resources,
            Some(&encoded),
            &BTreeSet::from(["two".to_string()]),
        )
        .unwrap_err();
        assert!(error.to_string().contains("stale"));
    }
}
