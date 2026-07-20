use super::binding::McpToolBinding;
use super::client::McpClient;
use crate::database::model::{AgentKind, McpServerData};
use crate::service::event::McpStateChangedEvent;
use crate::service::notify::ServiceNotification;
use crate::tools::{ToolInvocationContext, ToolSpec};
use serde_json::Value;
use std::collections::BTreeSet;
use std::sync::Arc;

pub struct McpManager {
    servers: Vec<McpServerData>,
}

impl McpManager {
    pub fn new(servers: Vec<McpServerData>) -> McpManager {
        Self { servers }
    }

    pub async fn fetch_tools(
        &self,
        session_id: &str,
        agent_kinds: Vec<AgentKind>,
    ) -> anyhow::Result<Vec<ToolSpec>> {
        let mut tools = Vec::new();
        let mut used_names = BTreeSet::new();
        let agent_kinds = BTreeSet::from_iter(agent_kinds);
        for server in self
            .servers
            .clone()
            .into_iter()
            .filter(|server| server.enabled)
        {
            if server
                .allowed_agent_kinds
                .intersection(&agent_kinds)
                .next()
                .is_none()
            {
                continue;
            }
            let server_name = server.name.clone();
            crate::service::notify::service_notify(ServiceNotification::mcp_state_changed(
                McpStateChangedEvent::Connecting {
                    session_id: session_id.to_string(),
                    name: server_name.clone(),
                },
            ));
            let client = match McpClient::connect(server).await {
                Ok(client) => Arc::new(client),
                Err(exc) => {
                    tracing::warn!("skipping MCP server {server_name}: {exc:#}");
                    crate::service::notify::service_notify(ServiceNotification::mcp_state_changed(
                        McpStateChangedEvent::ConnectError {
                            session_id: session_id.to_string(),
                            name: server_name.clone(),
                            error: exc.to_string(),
                        },
                    ));
                    continue;
                }
            };
            crate::service::notify::service_notify(ServiceNotification::mcp_state_changed(
                McpStateChangedEvent::Connected {
                    session_id: session_id.to_string(),
                    name: server_name.clone(),
                },
            ));
            crate::service::notify::service_notify(ServiceNotification::mcp_state_changed(
                McpStateChangedEvent::FetchingTools {
                    session_id: session_id.to_string(),
                    name: server_name.clone(),
                },
            ));
            let remote_tools = match client.list_tools().await {
                Ok(remote_tools) => remote_tools,
                Err(exc) => {
                    tracing::warn!("skipping MCP server {} tools: {exc:#}", client.name());
                    crate::service::notify::service_notify(ServiceNotification::mcp_state_changed(
                        McpStateChangedEvent::FetchToolsError {
                            session_id: session_id.to_string(),
                            name: server_name.clone(),
                            error: exc.to_string(),
                        },
                    ));
                    continue;
                }
            };
            crate::service::notify::service_notify(ServiceNotification::mcp_state_changed(
                McpStateChangedEvent::FetchedTools {
                    session_id: session_id.to_string(),
                    name: server_name.clone(),
                },
            ));
            for remote_tool in remote_tools {
                if !client.allows_tool(remote_tool.name.as_ref()) {
                    continue;
                }
                let name = unique_tool_name(
                    &mut used_names,
                    &format!(
                        "{}-{}",
                        sanitize_tool_name(client.name()),
                        sanitize_tool_name(remote_tool.name.as_ref())
                    ),
                );
                let description = remote_tool
                    .description
                    .as_ref()
                    .map(|value| value.as_ref().to_string())
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| {
                        format!(
                            "Call MCP tool {} on server {}.",
                            remote_tool.name,
                            client.name()
                        )
                    });
                let input_schema = Value::Object((*remote_tool.input_schema).clone());
                let binding = McpToolBinding {
                    client: Arc::clone(&client),
                    remote_tool_name: remote_tool.name.as_ref().to_string(),
                };
                let mut tool = ToolSpec::new_with_context(
                    name,
                    description,
                    input_schema,
                    move |_context: ToolInvocationContext, arguments: Value| {
                        let binding = binding.clone();
                        async move { binding.call_tool(arguments).await }
                    },
                );
                if remote_tool
                    .annotations
                    .as_ref()
                    .and_then(|annotations| annotations.read_only_hint)
                    .unwrap_or(false)
                {
                    tool.is_readonly = true;
                }
                tools.push(tool);
            }
        }
        Ok(tools)
    }
}

fn unique_tool_name(used_names: &mut BTreeSet<String>, base: &str) -> String {
    let base = if base.trim().is_empty() {
        "mcp_tool".to_string()
    } else {
        base.to_string()
    };
    if used_names.insert(base.clone()) {
        return base;
    }
    for index in 2.. {
        let candidate = format!("{base}_{index}");
        if used_names.insert(candidate.clone()) {
            return candidate;
        }
    }
    unreachable!()
}

fn sanitize_tool_name(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut last_was_underscore = false;
    for ch in value.chars() {
        let valid = ch.is_ascii_alphanumeric() || ch == '_';
        if valid {
            out.push(ch.to_ascii_lowercase());
            last_was_underscore = false;
        } else if !last_was_underscore {
            out.push('_');
            last_was_underscore = true;
        }
    }
    let out = out.trim_matches('_').to_string();
    if out.is_empty() {
        "tool".to_string()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::model::{McpServerTransport, McpToolExposeMode};
    use serde_json::json;
    use std::vec;

    #[tokio::test]
    async fn disabled_servers_are_not_connected_or_exposed() {
        let server = McpServerData {
            id: "disabled-server".to_string(),
            name: "disabled-server".to_string(),
            enabled: false,
            transport: McpServerTransport::Stdio,
            command: Some("command-that-must-never-run".to_string()),
            args: Vec::new(),
            cwd: None,
            env: json!({}),
            url: None,
            headers: json!({}),
            auth: None,
            timeout_ms: None,
            connect_timeout_ms: None,
            tools_include: Vec::new(),
            tools_exclude: Vec::new(),
            expose: McpToolExposeMode::Direct,
            source: "test".to_string(),
            metadata: json!({}),
            allowed_agent_kinds: [AgentKind::Main].into_iter().collect(),
        };

        let tools = McpManager::new(vec![server])
            .fetch_tools("test-session", vec![AgentKind::Main])
            .await
            .expect("disabled servers should be skipped without connecting");

        assert!(tools.is_empty());
    }
}
