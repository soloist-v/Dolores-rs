use crate::runtime::BrowserRuntime;
use dolores_browser::{BrowserError, Target, ToolDefinition, parse_operation, tool_definitions};
use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
        ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerInfo, Tool,
        ToolAnnotations,
    },
    service::RequestContext,
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::Arc};

#[derive(Clone)]
pub struct BrowserMcp {
    pub runtime: Arc<BrowserRuntime>,
    definitions: Arc<Vec<ToolDefinition>>,
}

impl BrowserMcp {
    pub fn new(runtime: Arc<BrowserRuntime>, profiles: BTreeSet<String>) -> Self {
        let mut definitions = tool_definitions(&profiles);
        definitions.push(local_tool("browser_connections", "List connected browser instances, versions and their actual capabilities. Start here before operating a browser.", json!({}), vec![], true));
        definitions.push(local_tool("browser_connect_bidi", "Connect a Firefox Remote Agent WebDriver BiDi endpoint, e.g. ws://127.0.0.1:9222/session. Firefox must have been launched with remote debugging enabled.", json!({"url":{"type":"string"}}), vec!["url"], false));
        definitions.push(local_tool("browser_disconnect", "Disconnect one browser control connection. Does not close browser windows or user tabs.", json!({"connection":{"type":"string"}}), vec!["connection"], false));
        definitions.sort_by(|a, b| a.name.cmp(&b.name));
        Self {
            runtime,
            definitions: Arc::new(definitions),
        }
    }
    fn tool(definition: &ToolDefinition) -> Tool {
        Tool::new(
            definition.name.clone(),
            definition.description.clone(),
            definition.input_schema.as_object().unwrap().clone(),
        )
        .with_annotations(
            ToolAnnotations::new()
                .read_only(definition.read_only)
                .destructive(!definition.read_only)
                .idempotent(definition.read_only)
                .open_world(true),
        )
    }
    async fn execute(
        &self,
        name: &str,
        mut arguments: Value,
        cancellation: tokio_util::sync::CancellationToken,
    ) -> Result<Value, BrowserError> {
        let args = arguments
            .as_object_mut()
            .ok_or_else(|| BrowserError::invalid("Arguments must be an object"))?;
        match name {
            "browser_connections" => {
                if !args.is_empty() {
                    return Err(BrowserError::invalid(
                        "browser_connections takes no arguments",
                    ));
                }
                Ok(json!({"connections":self.runtime.connections().await}))
            }
            "browser_connect_bidi" => {
                let url = take_string(args, "url")?;
                if !args.is_empty() {
                    return Err(BrowserError::invalid("Unknown BiDi connection arguments"));
                }
                Ok(json!(self.runtime.attach_bidi(&url).await?))
            }
            "browser_disconnect" => {
                let id = take_string(args, "connection")?;
                if !args.is_empty() {
                    return Err(BrowserError::invalid("Unknown disconnect arguments"));
                }
                self.runtime.disconnect(&id).await;
                Ok(json!({"disconnected":true}))
            }
            _ => {
                let connection = take_string(args, "connection")?;
                let target = match args.remove("tabId") {
                    Some(Value::String(tab_id)) if !tab_id.is_empty() => Some(Target {
                        tab_id,
                        frame_id: args
                            .remove("frameId")
                            .map(|value| {
                                value.as_str().map(str::to_owned).ok_or_else(|| {
                                    BrowserError::invalid("frameId must be a string")
                                })
                            })
                            .transpose()?,
                    }),
                    None => {
                        if args.remove("frameId").is_some() {
                            return Err(BrowserError::invalid("frameId requires tabId"));
                        }
                        None
                    }
                    _ => return Err(BrowserError::invalid("tabId must be a nonempty string")),
                };
                let timeout = args
                    .remove("timeoutMs")
                    .map(|value| {
                        value.as_u64().ok_or_else(|| {
                            BrowserError::invalid("timeoutMs must be a positive integer")
                        })
                    })
                    .transpose()?
                    .unwrap_or(30_000);
                let action = name
                    .strip_prefix("browser_")
                    .ok_or_else(|| BrowserError::invalid("Unknown browser tool"))?;
                let operation = parse_operation(action, arguments)?;
                self.runtime
                    .execute(&connection, target, operation, timeout, cancellation)
                    .await
            }
        }
    }
}

fn local_tool(
    name: &str,
    description: &str,
    properties: Value,
    required: Vec<&str>,
    read_only: bool,
) -> ToolDefinition {
    ToolDefinition {
        name: name.into(),
        description: description.into(),
        profile: "core".into(),
        input_schema: json!({"type":"object","properties":properties,"required":required,"additionalProperties":false}),
        read_only,
    }
}
fn take_string(
    args: &mut serde_json::Map<String, Value>,
    name: &str,
) -> Result<String, BrowserError> {
    args.remove(name)
        .and_then(|value| {
            value
                .as_str()
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        })
        .ok_or_else(|| BrowserError::invalid(format!("{name} must be a nonempty string")))
}

impl ServerHandler for BrowserMcp {
    fn get_info(&self) -> ServerInfo {
        let mut info = ServerInfo::new(ServerCapabilities::builder().enable_tools().build());
        info.server_info = Implementation::new("dolores-browser-mcp", env!("CARGO_PKG_VERSION"));
        info.instructions = Some("Query browser_connections, choose explicit connection/tabId/frameId, then snapshot and act using its references. A reference belongs to one document and frame; take a fresh snapshot after navigation. Capabilities differ by driver. Do not automatically repeat mutations after outcome_unknown. Logs/events are bounded; inspect their dropped/truncated indicators.".into());
        info
    }
    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.definitions
            .iter()
            .find(|definition| definition.name == name)
            .map(Self::tool)
    }
    async fn list_tools(
        &self,
        request: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let offset = request
            .and_then(|request| request.cursor)
            .map(|cursor| {
                cursor
                    .parse::<usize>()
                    .map_err(|_| ErrorData::invalid_params("Invalid tools cursor", None))
            })
            .transpose()?
            .unwrap_or(0);
        if offset > self.definitions.len() {
            return Err(ErrorData::invalid_params("Tools cursor out of range", None));
        }
        let end = (offset + 24).min(self.definitions.len());
        let mut result = ListToolsResult::with_all_items(
            self.definitions[offset..end]
                .iter()
                .map(Self::tool)
                .collect(),
        );
        if end < self.definitions.len() {
            result.next_cursor = Some(end.to_string());
        }
        Ok(result)
    }
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        if self.get_tool(&request.name).is_none() {
            return Err(ErrorData::invalid_params(
                "Unknown or disabled browser tool",
                None,
            ));
        }
        let arguments = Value::Object(request.arguments.unwrap_or_default().into_iter().collect());
        let result = match self.execute(&request.name, arguments, context.ct).await {
            Ok(mut value) => {
                if value.get("mimeType").and_then(Value::as_str) == Some("image/png") {
                    let data = value
                        .as_object_mut()
                        .and_then(|object| object.remove("data"))
                        .and_then(|value| value.as_str().map(str::to_owned));
                    if let Some(data) = data {
                        let mut result =
                            CallToolResult::success(vec![ContentBlock::image(data, "image/png")]);
                        result.structured_content = Some(value);
                        result
                    } else {
                        CallToolResult::structured(value)
                    }
                } else {
                    CallToolResult::structured(value)
                }
            }
            Err(error) => CallToolResult::structured_error(json!({"error":error})),
        };
        Ok(result.into())
    }
}
