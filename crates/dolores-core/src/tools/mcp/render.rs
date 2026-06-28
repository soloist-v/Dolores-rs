use crate::config::{render_config_template, ConfigTemplateContext};
use crate::database::model::{McpServerData, McpServerTransport};
use anyhow::Context;
use serde_json::{Map, Value};

pub(super) fn render_server_templates(
    mut server: McpServerData,
    context: &ConfigTemplateContext,
) -> anyhow::Result<McpServerData> {
    server.command = render_optional_template(server.command.as_deref(), context)
        .with_context(|| format!("MCP server {} command template failed", server.name))?;
    server.args = render_vec_templates(&server.args, context)
        .with_context(|| format!("MCP server {} args template failed", server.name))?;
    server.cwd = render_optional_template(server.cwd.as_deref(), context)
        .with_context(|| format!("MCP server {} cwd template failed", server.name))?;
    if server.transport == McpServerTransport::Stdio
        && server
            .cwd
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .is_none()
    {
        server.cwd = Some(render_config_template("${workspace}", context)?);
    }
    server.env = render_json_templates(&server.env, context)
        .with_context(|| format!("MCP server {} env template failed", server.name))?;
    server.url = render_optional_template(server.url.as_deref(), context)
        .with_context(|| format!("MCP server {} url template failed", server.name))?;
    server.headers = render_json_templates(&server.headers, context)
        .with_context(|| format!("MCP server {} headers template failed", server.name))?;
    server.auth = render_optional_template(server.auth.as_deref(), context)
        .with_context(|| format!("MCP server {} auth template failed", server.name))?;
    server.tools_include = render_vec_templates(&server.tools_include, context)
        .with_context(|| format!("MCP server {} include tools template failed", server.name))?;
    server.tools_exclude = render_vec_templates(&server.tools_exclude, context)
        .with_context(|| format!("MCP server {} exclude tools template failed", server.name))?;
    Ok(server)
}

fn render_optional_template(
    value: Option<&str>,
    context: &ConfigTemplateContext,
) -> anyhow::Result<Option<String>> {
    value
        .map(|value| render_config_template(value, context))
        .transpose()
}

fn render_vec_templates(
    values: &[String],
    context: &ConfigTemplateContext,
) -> anyhow::Result<Vec<String>> {
    values
        .iter()
        .map(|value| render_config_template(value, context))
        .collect()
}

fn render_json_templates(value: &Value, context: &ConfigTemplateContext) -> anyhow::Result<Value> {
    match value {
        Value::String(text) => Ok(Value::String(render_config_template(text, context)?)),
        Value::Array(items) => Ok(Value::Array(
            items
                .iter()
                .map(|item| render_json_templates(item, context))
                .collect::<anyhow::Result<Vec<_>>>()?,
        )),
        Value::Object(map) => Ok(Value::Object(
            map.iter()
                .map(|(key, value)| Ok((key.clone(), render_json_templates(value, context)?)))
                .collect::<anyhow::Result<Map<String, Value>>>()?,
        )),
        other => Ok(other.clone()),
    }
}
