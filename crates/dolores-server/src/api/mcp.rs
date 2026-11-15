use super::*;

pub(super) fn load_mcp_icon_data_url(home_dir: &Path, path: &Path) -> Option<String> {
    const MAX_MCP_ICON_BYTES: u64 = 2 * 1024 * 1024;
    let metadata = std::fs::symlink_metadata(path).ok()?;
    if metadata.file_type().is_symlink()
        || !metadata.is_file()
        || metadata.len() > MAX_MCP_ICON_BYTES
    {
        return None;
    }
    let canonical_home = std::fs::canonicalize(home_dir).ok()?;
    let canonical_icon = std::fs::canonicalize(path).ok()?;
    if !canonical_icon.starts_with(canonical_home) {
        return None;
    }
    let mime = match path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| extension.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        _ => return None,
    };
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() as u64 > MAX_MCP_ICON_BYTES {
        return None;
    }
    Some(format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

pub async fn test_mcp_server(
    state: &Application,
    request: SaveMcpServerRequest,
) -> Result<Vec<TestMcpServerResponse>, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    let (mut manifest, mut registration, mut credential) = mcp_server_from_request(&request)?;
    registration.enabled = true;
    if let Some(value) = credential.as_mut() {
        let test_credential_id = format!(".test-{}", Uuid::now_v7());
        value.id = test_credential_id.clone();
        if let McpServerSpec::StreamableHttp(config) | McpServerSpec::Sse(config) =
            &mut manifest.server
        {
            config.credential = Some(test_credential_id);
        }
    }
    let tools = service
        .test_mcp_server(manifest, registration, credential)
        .await
        .context("failed to test MCP server")
        .map_err(format_command_error)?;
    if tools.is_empty() {
        return Err(
            "MCP test did not discover any tools. Verify the connection settings and tool filters."
                .to_string(),
        );
    }
    Ok(tools)
}

pub(super) fn mcp_server_from_request(
    request: &SaveMcpServerRequest,
) -> Result<
    (
        McpServerManifest,
        McpServerRegistration,
        Option<McpServerCredential>,
    ),
    String,
> {
    let server_name = request.name.trim();
    if server_name.is_empty() {
        return Err("MCP server name is required".to_string());
    }
    let server_id = request
        .id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let allowed_agent_kinds = request
        .allowed_agent_kinds
        .iter()
        .map(|value| match value.trim() {
            "main" => Ok(AgentKind::Main),
            "sub" => Ok(AgentKind::Sub),
            "recovery" => Ok(AgentKind::Recovery),
            other => Err(format!("Unsupported MCP agent kind: {other}")),
        })
        .collect::<Result<BTreeSet<_>, _>>()?;
    if allowed_agent_kinds.is_empty() {
        return Err("Select at least one agent kind for the MCP server".to_string());
    }
    let env = parse_string_map(&request.env_json, "Environment JSON")?;
    let headers = parse_string_map(&request.headers_json, "Headers JSON")?;
    let mut credential = None;
    let server = match request.transport.trim() {
        "stdio" => McpServerSpec::Stdio(StdioMcpCfg {
            program: required_text(&request.command, "MCP stdio server command")?,
            args: parse_text_list(&request.args),
            cwd: optional_trimmed_string(&request.cwd),
            env,
        }),
        transport @ ("streamable_http" | "http" | "streamable-http" | "sse") => {
            let token = optional_trimmed_string(&request.auth);
            let credential_id = if let Some(token) = token {
                credential = Some(McpServerCredential {
                    id: server_id.clone(),
                    bearer_token: token,
                });
                Some(server_id.clone())
            } else if request.has_auth {
                Some(request.credential_ref.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| server_id.clone()))
            } else {
                None
            };
            let config = StreamableHttpMcpCfg {
                url: required_text(&request.url, "MCP HTTP URL")?,
                headers,
                credential: credential_id,
            };
            if transport == "sse" {
                McpServerSpec::Sse(config)
            } else {
                McpServerSpec::StreamableHttp(config)
            }
        }
        "command" => {
            let tools: Vec<CommandSubcommandCfg> =
                serde_json::from_str(if request.command_tools_json.trim().is_empty() {
                    "[]"
                } else {
                    &request.command_tools_json
                })
                .map_err(|error| format!("Command tools JSON is invalid: {error}"))?;
            McpServerSpec::Command(CommandServerCfg {
                program: required_text(&request.command, "Command server program")?,
                base_args: parse_text_list(&request.args),
                cwd: optional_trimmed_string(&request.cwd),
                env,
                default_timeout_ms: parse_optional_u64(&request.timeout_ms, "Command timeout ms")
                    .map_err(format_command_error)?
                    .unwrap_or(30_000),
                tools,
            })
        }
        other => return Err(format!("Unsupported MCP server type: {other}")),
    };
    let manifest = McpServerManifest::new(
        server_id.clone(),
        server_name.to_string(),
        request.description.trim().to_string(),
        normalize_tags(request.tags.clone()),
        server,
    );
    manifest.validate().map_err(format_command_error)?;
    let registration = McpServerRegistration {
        id: server_id.clone(),
        home_dir: format!("${{mcp_servers_dir}}/{server_id}"),
        enabled: request.enabled,
        allowed_agent_kinds,
        tools_include: parse_text_list(&request.tools_include),
        tools_exclude: parse_text_list(&request.tools_exclude),
        source: McpServerSource::User,
        client: McpClientPolicy {
            request_timeout_ms: parse_optional_u64(&request.timeout_ms, "Call timeout ms")
                .map_err(format_command_error)?,
            connect_timeout_ms: parse_optional_u64(
                &request.connect_timeout_ms,
                "Connect timeout ms",
            )
            .map_err(format_command_error)?,
        },
    };
    Ok((manifest, registration, credential))
}

pub(super) fn parse_string_map(
    value: &str,
    label: &str,
) -> Result<BTreeMap<String, String>, String> {
    if value.trim().is_empty() {
        return Ok(BTreeMap::new());
    }
    serde_json::from_str(value)
        .map_err(|error| format!("{label} must map strings to strings: {error}"))
}

pub(super) fn required_text(value: &str, label: &str) -> Result<String, String> {
    optional_trimmed_string(value).ok_or_else(|| format!("{label} is required"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_sse_settings_preserve_transport_headers_and_stored_credential() {
        let mut request: SaveMcpServerRequest = serde_json::from_value(json!({
            "id": "legacy", "name": "Legacy server", "enabled": true,
            "transport": "sse", "command": "", "args": "", "cwd": "",
            "envJson": "{}", "url": "https://example.com/sse",
            "headersJson": "{\"X-Api-Key\":\"test-key\"}",
            "auth": "test-token", "hasAuth": false,
            "timeoutMs": "2000", "connectTimeoutMs": "1000",
            "toolsInclude": "", "toolsExclude": "", "allowedAgentKinds": ["main"]
        }))
        .unwrap();
        let (manifest, registration, credential) = mcp_server_from_request(&request).unwrap();
        assert_eq!(credential.unwrap().bearer_token, "test-token");
        assert!(
            matches!(&manifest.server, McpServerSpec::Sse(cfg) if cfg.credential.as_deref() == Some("legacy"))
        );
        let temp = tempfile::tempdir().unwrap();
        let settings = SidecarMcpServer::from_installed(
            &InstalledMcpServer {
                manifest,
                registration,
            },
            temp.path(),
        )
        .unwrap();
        assert_eq!(settings.transport, "sse");
        assert_eq!(settings.details, "https://example.com/sse");
        assert_eq!(
            serde_json::from_str::<Value>(&settings.headers_json).unwrap()["X-Api-Key"],
            "test-key"
        );
        assert!(settings.has_auth);
        assert!(settings.auth.is_empty());

        request.auth.clear();
        request.has_auth = true;
        let (manifest, _, credential) = mcp_server_from_request(&request).unwrap();
        assert!(credential.is_none());
        assert!(
            matches!(manifest.server, McpServerSpec::Sse(cfg) if cfg.credential.as_deref() == Some("legacy"))
        );
        request.has_auth = false;
        let (manifest, _, _) = mcp_server_from_request(&request).unwrap();
        assert!(matches!(manifest.server, McpServerSpec::Sse(cfg) if cfg.credential.is_none()));
    }
}

pub async fn save_mcp_server(
    state: &Application,
    request: SaveMcpServerRequest,
) -> Result<SidecarSettingsOverview, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    let (manifest, registration, credential) = mcp_server_from_request(&request)?;
    service
        .save_mcp_server(manifest, registration, credential)
        .await
        .context("failed to save MCP server")
        .map_err(format_command_error)?;
    load_settings_overview(state).await
}

pub async fn delete_mcp_server(
    state: &Application,
    request: DeleteMcpServerRequest,
) -> Result<SidecarSettingsOverview, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    service
        .delete_mcp_server(request.id.trim())
        .await
        .context("failed to delete MCP server")
        .map_err(format_command_error)?;
    load_settings_overview(state).await
}

pub async fn install_mcp_server(
    state: &Application,
    request: InstallMcpServerRequest,
) -> Result<SidecarSettingsOverview, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    let pkg_path = request.pkg_path.trim();
    if pkg_path.is_empty() {
        return Err("MCP server package path is required".to_string());
    }
    service
        .install_mcp_server(PathBuf::from(pkg_path))
        .await
        .context("failed to install MCP server package")
        .map_err(format_command_error)?;
    load_settings_overview(state).await
}

pub async fn set_mcp_server_enabled(
    state: &Application,
    request: SetMcpServerEnabledRequest,
) -> Result<SidecarSettingsOverview, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    service
        .set_mcp_server_enabled(request.id.trim(), request.enabled)
        .await
        .context("failed to update MCP server enabled state")
        .map_err(format_command_error)?;
    load_settings_overview(state).await
}

#[cfg(test)]
mod credential_reference_tests {
    use super::*;
    #[test]
    fn unchanged_environment_credential_references_survive_settings_roundtrips() {
        let request: SaveMcpServerRequest = serde_json::from_value(json!({
            "id":"remote","name":"remote","description":"","tags":[],"enabled":true,
            "transport":"streamable_http","command":"","args":"","cwd":"","envJson":"{}",
            "url":"https://example.com/mcp","headersJson":"{}","auth":"","hasAuth":true,"credentialRef":"env:MCP_TOKEN",
            "timeoutMs":"","connectTimeoutMs":"","toolsInclude":"","toolsExclude":"","allowedAgentKinds":["main","sub"],"commandToolsJson":"[]"
        })).unwrap();
        let (manifest,registration,credential)=mcp_server_from_request(&request).unwrap();
        assert!(credential.is_none());
        assert!(matches!(&manifest.server,McpServerSpec::StreamableHttp(cfg) if cfg.credential.as_deref()==Some("env:MCP_TOKEN")));
        let settings=SidecarMcpServer::from_installed(&InstalledMcpServer {manifest,registration}, tempfile::tempdir().unwrap().path()).unwrap();
        assert_eq!(settings.credential_ref.as_deref(),Some("env:MCP_TOKEN"));
    }
}
