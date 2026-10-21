use super::*;

pub(super) fn apply_config_settings(config: &str, request: SaveConfigSettingsRequest) -> String {
    let mut config = if request.agent_model_id.trim().is_empty() {
        config_with_no_model(config, &["agent", "model"])
    } else {
        config_with_model_id(config, &["agent", "model"], &request.agent_model_id)
    };
    config = config_set_list(&config, &["agent", "rules"], request.agent_rules);
    config = config_set_list(&config, &["tools", "manifests"], request.tools_manifests);
    config_set_number_text(
        &config,
        &["tools", "command_timeout_max_ms"],
        &request.command_timeout_max_ms,
    )
}

pub async fn load_settings_overview(
    state: &Application,
) -> Result<SidecarSettingsOverview, String> {
    let desktop_settings = load_desktop_settings()
        .await
        .map_err(format_command_error)?;
    let workspace_openers = effective_workspace_openers(&desktop_settings);
    let service = core_service(state).await.map_err(format_command_error)?;
    let core_config = service
        .get_config()
        .await
        .context("failed to load core config")
        .map_err(format_command_error)?;
    let data_home_root = service.data_home_root().await;
    let providers = service
        .get_providers()
        .await
        .context("failed to list providers")
        .map_err(format_command_error)?;
    // Fetch models for every provider in one pass. The renderer's
    // "All models" view wants the union; we group by provider id.
    let mut all_models: Vec<ModelData> = Vec::new();
    for provider in providers.iter() {
        let models = service
            .get_models(&provider.id)
            .await
            .with_context(|| format!("failed to list models for provider {}", provider.id))
            .map_err(format_command_error)?;
        all_models.extend(models);
    }
    let mcp_servers = service
        .list_mcp_servers()
        .await
        .context("failed to list MCP servers")
        .map_err(format_command_error)?;
    let rules = service
        .query_rules(QueryData::default())
        .await
        .context("failed to list rules")
        .map_err(format_command_error)?;
    let config_yaml_path = data_home_root.join("config.yaml");
    let config_yaml = read_optional_text(&config_yaml_path)
        .await
        .map_err(format_command_error)?;
    let provider_rows: Vec<SidecarProvider> = providers.iter().map(SidecarProvider::from).collect();
    let model_rows: Vec<SidecarModel> = all_models
        .iter()
        .map(|model| SidecarModel::from_record(model, &providers))
        .collect();

    Ok(SidecarSettingsOverview {
        data_home: desktop_settings
            .data_home
            .clone()
            .unwrap_or_else(|| path_to_config_string(&data_home_root)),
        data_home_resolved: display_path(&data_home_root),
        log_directory: desktop_settings
            .log_dir
            .clone()
            .unwrap_or_else(|| path_to_config_string(data_home_root.join("logs"))),
        log_directory_resolved: display_path(log_directory_from_settings(
            &desktop_settings,
            &data_home_root,
        )),
        global_stop_hotkey: desktop_settings
            .global_stop_hotkey
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(DEFAULT_GLOBAL_STOP_HOTKEY)
            .to_string(),
        session_page_size: effective_session_page_size(&desktop_settings),
        workspace_openers,
        desktop_settings_path: display_path(desktop_settings_path().map_err(format_command_error)?),
        config_yaml_path: display_path(&config_yaml_path),
        config_settings: SidecarConfigSettings::from_yaml(&config_yaml),
        core_config: SidecarCoreConfig {
            main_model_id: core_config.default.main.clone().unwrap_or_default(),
            recovery_model_id: core_config.default.recovery.clone().unwrap_or_default(),
            subagent_model_id: core_config.default.subagent.clone().unwrap_or_default(),
        },
        config_yaml,
        provider_templates: builtin_provider_templates()
            .iter()
            .map(|template| SidecarProviderTemplate {
                id: template.id.to_string(),
                name: template.name.to_string(),
                icon_data_url: provider_icon_data_url(template.icon.data, template.icon.media_type),
                base_urls: template
                    .base_urls
                    .iter()
                    .map(|base_url| SidecarProviderBaseUrlTemplate {
                        id: base_url.id.to_string(),
                        label: base_url.label.to_string(),
                        base_url: base_url.base_url.to_string(),
                    })
                    .collect(),
                api_protocol: template
                    .models
                    .first()
                    .map(|model| model.api_protocol)
                    .unwrap_or_default(),
                models: template
                    .models
                    .iter()
                    .map(|model| SidecarModelTemplate {
                        name: model.name.to_string(),
                        api_model: model.api_model.to_string(),
                        api_protocol: model.api_protocol,
                        max_retries: model.max_retries,
                        max_context_tokens: Some(model.max_context_tokens),
                        max_completion_tokens: Some(model.max_completion_tokens),
                        max_parallel_tool_calls: model.max_parallel_tool_calls,
                        temperature: 0.0,
                        additional_params_schema: template_json_object(
                            model.additional_params_schema,
                        ),
                        default_additional_params: template_json_object(
                            model.default_additional_params,
                        ),
                        input_modalities: model
                            .input_modalities
                            .iter()
                            .map(|modality| modality.as_str().to_string())
                            .collect(),
                        output_modalities: model
                            .output_modalities
                            .iter()
                            .map(|modality| modality.as_str().to_string())
                            .collect(),
                    })
                    .collect(),
            })
            .collect(),
        providers: provider_rows,
        models: model_rows,
        mcp_servers: mcp_servers
            .iter()
            .map(|server| SidecarMcpServer::from_installed(server, &data_home_root))
            .collect::<anyhow::Result<Vec<_>>>()
            .map_err(format_command_error)?,
        rules: rules.items.into_iter().map(SidecarRule::from).collect(),
    })
}

pub async fn save_config_yaml(
    state: &Application,
    request: SaveConfigYamlRequest,
) -> Result<SidecarSettingsOverview, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    let path = service.data_home_root().await.join("config.yaml");
    let content = sanitize_config_yaml(&request.content);
    tokio::fs::create_dir_all(service.data_home_root().await)
        .await
        .map_err(|error| format_command_error(error.into()))?;
    tokio::fs::write(&path, content)
        .await
        .map_err(|error| format_command_error(error.into()))?;
    load_settings_overview(state).await
}

pub async fn save_config_settings(
    state: &Application,
    request: SaveConfigSettingsRequest,
) -> Result<SidecarSettingsOverview, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    let path = service.data_home_root().await.join("config.yaml");
    let current = read_optional_text(&path)
        .await
        .map_err(format_command_error)?;
    let content = apply_config_settings(&current, request);
    tokio::fs::create_dir_all(service.data_home_root().await)
        .await
        .map_err(|error| format_command_error(error.into()))?;
    tokio::fs::write(&path, sanitize_config_yaml(&content))
        .await
        .map_err(|error| format_command_error(error.into()))?;
    load_settings_overview(state).await
}

pub async fn save_core_config(
    state: &Application,
    request: SaveCoreConfigRequest,
) -> Result<SidecarSettingsOverview, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    let config = Config {
        default: ModelDefault {
            main: optional_trimmed_string(&request.main_model_id),
            recovery: optional_trimmed_string(&request.recovery_model_id),
            subagent: optional_trimmed_string(&request.subagent_model_id),
        },
    };
    service
        .update_config(config)
        .await
        .context("failed to update core config")
        .map_err(format_command_error)?;
    load_settings_overview(state).await
}

pub async fn save_provider(
    state: &Application,
    request: SaveProviderRequest,
) -> Result<SidecarSettingsOverview, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    let name = request.name.trim();
    let (icon_data, icon_media_type) =
        provider_icon_from_data_url(request.icon_data_url.as_deref())
            .map_err(format_command_error)?;
    let base_url = request.base_url.trim();
    let key = request.key.trim();
    if base_url.is_empty() {
        return Err("Provider base URL is required".to_string());
    }
    if key.is_empty() {
        return Err("Provider API key is required".to_string());
    }
    let provider_id = request
        .id
        .clone()
        .filter(|id| !id.trim().is_empty())
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    service
        .upsert_provider(ProviderData {
            id: provider_id.clone(),
            name: if name.is_empty() {
                base_url.to_string()
            } else {
                name.to_string()
            },
            icon_data,
            icon_media_type,
            base_url: base_url.to_string(),
            key: key.to_string(),
            api_protocol: request.api_protocol,
        })
        .await
        .context("failed to save provider")
        .map_err(format_command_error)?;
    for model in request.models {
        save_model_record(&service, model.with_provider_id(provider_id.clone()))
            .await
            .context("failed to import provider template model")
            .map_err(format_command_error)?;
    }
    load_settings_overview(state).await
}

pub async fn delete_provider(
    state: &Application,
    request: DeleteProviderRequest,
) -> Result<SidecarSettingsOverview, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    service
        .del_provider(request.id.trim())
        .await
        .context("failed to delete provider")
        .map_err(format_command_error)?;
    load_settings_overview(state).await
}

pub async fn save_model(
    state: &Application,
    request: SaveModelRequest,
) -> Result<SidecarSettingsOverview, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    save_model_record(&service, request)
        .await
        .context("failed to save model")
        .map_err(format_command_error)?;
    load_settings_overview(state).await
}

pub(super) async fn save_model_record(
    service: &CoreService,
    request: SaveModelRequest,
) -> anyhow::Result<()> {
    let provider_id = request.provider_id.trim();
    let name = request.name.trim();
    let api_model = request.api_model.trim();
    if provider_id.is_empty() {
        anyhow::bail!("Provider is required");
    }
    if api_model.is_empty() {
        anyhow::bail!("API model id is required");
    }
    if request.max_context_tokens == Some(0) {
        anyhow::bail!("Max context tokens must be greater than 0 when set");
    }
    if request.max_completion_tokens == Some(0) {
        anyhow::bail!("Max completion tokens must be greater than 0 when set");
    }
    if matches!(
        (request.max_completion_tokens, request.max_context_tokens),
        (Some(completion), Some(context)) if completion >= context
    ) {
        anyhow::bail!("Max completion tokens must be smaller than max context tokens");
    }
    let id = request
        .id
        .filter(|id| !id.trim().is_empty())
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    if !request.additional_params_schema.is_object() {
        anyhow::bail!("Additional parameter schema must be a JSON object");
    }
    if !request.default_additional_params.is_object() {
        anyhow::bail!("Default additional parameters must be a JSON object");
    }
    dolores_infra::model::tools::validate_additional_params(&request.default_additional_params)?;
    let model = ModelData {
        id,
        provider_id: provider_id.to_string(),
        name: if name.is_empty() {
            api_model.to_string()
        } else {
            name.to_string()
        },
        api_model: api_model.to_string(),
        api_protocol: request.api_protocol,
        capabilities: ModelCapabilities {
            web_search: request.web_search,
            modalities: ModelModalities {
                input: parse_modalities(&request.input_modalities),
                output: parse_modalities(&request.output_modalities),
            },
        },
        is_default: request.is_default,
        max_retries: request.max_retries,
        max_context_tokens: request.max_context_tokens.filter(|value| *value > 0),
        max_completion_tokens: request.max_completion_tokens.filter(|value| *value > 0),
        max_parallel_tool_calls: request.max_parallel_tool_calls.unwrap_or(16).max(1),
        temperature: request.temperature.unwrap_or(0.0),
        additional_params_schema: request.additional_params_schema,
        default_additional_params: request.default_additional_params,
    };
    service.upsert_model(model).await?;
    Ok(())
}

pub(super) fn template_json_object(source: &str) -> Value {
    serde_json::from_str::<Value>(source)
        .ok()
        .filter(Value::is_object)
        .unwrap_or_else(empty_json_object)
}

pub async fn delete_model(
    state: &Application,
    request: DeleteModelRequest,
) -> Result<SidecarSettingsOverview, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    service
        .del_model(request.id.trim())
        .await
        .context("failed to delete model")
        .map_err(format_command_error)?;
    load_settings_overview(state).await
}

pub async fn set_default_model(
    state: &Application,
    request: SetDefaultModelRequest,
) -> Result<SidecarSettingsOverview, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    service
        .set_default_model(request.id.trim())
        .await
        .context("failed to set default model")
        .map_err(format_command_error)?;
    load_settings_overview(state).await
}

pub fn config_path_to_absolute(value: &str) -> anyhow::Result<PathBuf> {
    let value = value.trim();
    if let Some(path) = expand_exe_dir_path(value)? {
        return Ok(path);
    }
    let path = PathBuf::from(value);
    if path.is_absolute() {
        Ok(path)
    } else {
        Ok(current_exe_dir()?.join(path))
    }
}

pub(super) fn sanitize_config_yaml(content: &str) -> String {
    let Ok(mut value) = serde_yaml::from_str::<serde_yaml::Value>(content) else {
        return ensure_trailing_newline(content.to_string());
    };
    if let Some(agent) = value
        .as_mapping_mut()
        .and_then(|root| root.get_mut(serde_yaml::Value::String("agent".to_string())))
        .and_then(serde_yaml::Value::as_mapping_mut)
    {
        agent.remove(serde_yaml::Value::String("system_prompt".to_string()));
        agent.remove(serde_yaml::Value::String("identity".to_string()));
    }
    ensure_trailing_newline(serde_yaml::to_string(&value).unwrap_or_else(|_| content.to_string()))
}

pub(super) fn config_model_id(config: &str, path: &[&str]) -> String {
    let value = parse_config_yaml(config);
    let Some(value) = yaml_get_path(&value, path) else {
        return String::new();
    };
    tagged_model_id(value).unwrap_or_default()
}

pub(super) fn config_string(config: &str, path: &[&str]) -> String {
    let value = parse_config_yaml(config);
    let Some(value) = yaml_get_path(&value, path) else {
        return String::new();
    };
    match value {
        serde_yaml::Value::Null => String::new(),
        serde_yaml::Value::Bool(value) => value.to_string(),
        serde_yaml::Value::Number(value) => value.to_string(),
        serde_yaml::Value::String(value) => value.clone(),
        _ => serde_yaml::to_string(value)
            .unwrap_or_default()
            .trim()
            .to_string(),
    }
}

pub(super) fn config_list(config: &str, path: &[&str]) -> Vec<String> {
    let value = parse_config_yaml(config);
    let Some(serde_yaml::Value::Sequence(items)) = yaml_get_path(&value, path) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(serde_yaml::Value::as_str)
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_string)
        .collect()
}

pub(super) fn config_with_model_id(config: &str, path: &[&str], model_id: &str) -> String {
    config_set_value(config, path, yaml_tagged_id(model_id.trim()))
}

pub(super) fn config_with_no_model(config: &str, path: &[&str]) -> String {
    config_set_value(config, path, yaml_tagged_none())
}

pub(super) fn config_set_list(config: &str, path: &[&str], values: Vec<String>) -> String {
    let values = values
        .into_iter()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(serde_yaml::Value::String)
        .collect::<Vec<_>>();
    config_set_value(config, path, serde_yaml::Value::Sequence(values))
}

pub(super) fn config_set_number_text(config: &str, path: &[&str], text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return config_set_value(config, path, serde_yaml::Value::Null);
    }
    let parsed = serde_yaml::from_str::<serde_yaml::Value>(trimmed)
        .ok()
        .filter(|value| matches!(value, serde_yaml::Value::Number(_)))
        .unwrap_or_else(|| serde_yaml::Value::String(trimmed.to_string()));
    config_set_value(config, path, parsed)
}

pub(super) fn config_set_value(config: &str, path: &[&str], next: serde_yaml::Value) -> String {
    let mut value = parse_config_yaml(config);
    yaml_set_path(&mut value, path, next);
    ensure_trailing_newline(serde_yaml::to_string(&value).unwrap_or_else(|_| config.to_string()))
}

pub(super) fn parse_config_yaml(config: &str) -> serde_yaml::Value {
    serde_yaml::from_str(config).unwrap_or_else(|_| serde_yaml::Value::Mapping(Default::default()))
}

pub(super) fn yaml_get_path<'a>(
    value: &'a serde_yaml::Value,
    path: &[&str],
) -> Option<&'a serde_yaml::Value> {
    let mut current = value;
    for key in path {
        let map = current.as_mapping()?;
        current = map.get(serde_yaml::Value::String((*key).to_string()))?;
    }
    Some(current)
}

pub(super) fn yaml_set_path(value: &mut serde_yaml::Value, path: &[&str], next: serde_yaml::Value) {
    if path.is_empty() {
        *value = next;
        return;
    }
    let mapping = match value {
        serde_yaml::Value::Mapping(mapping) => mapping,
        _ => {
            *value = serde_yaml::Value::Mapping(Default::default());
            match value {
                serde_yaml::Value::Mapping(mapping) => mapping,
                _ => return,
            }
        }
    };
    let key = serde_yaml::Value::String(path[0].to_string());
    let entry = mapping
        .entry(key)
        .or_insert_with(|| serde_yaml::Value::Mapping(Default::default()));
    yaml_set_path(entry, &path[1..], next);
}

pub(super) fn yaml_tagged_id(value: &str) -> serde_yaml::Value {
    serde_yaml::Value::Tagged(Box::new(TaggedValue {
        tag: Tag::new("!model_id"),
        value: serde_yaml::Value::String(value.to_string()),
    }))
}

pub(super) fn yaml_tagged_none() -> serde_yaml::Value {
    serde_yaml::Value::Tagged(Box::new(TaggedValue {
        tag: Tag::new("!null_or"),
        value: serde_yaml::Value::Null,
    }))
}

pub(super) fn tagged_model_id(value: &serde_yaml::Value) -> Option<String> {
    if let serde_yaml::Value::Tagged(tagged) = value {
        if matches!(&tagged.tag, t if *t == Tag::new("!model_id")) {
            return match &tagged.value {
                serde_yaml::Value::String(value) => Some(value.clone()),
                _ => None,
            };
        }
    }
    if let serde_yaml::Value::String(value) = value {
        return Some(value.clone());
    }
    None
}

pub(super) fn ensure_trailing_newline(value: String) -> String {
    if value.ends_with('\n') {
        value
    } else {
        let mut v = value;
        v.push('\n');
        v
    }
}

pub(super) fn parse_modalities(values: &[String]) -> Vec<ModelModality> {
    let mut modalities = values
        .iter()
        .filter_map(|value| parse_modality(value))
        .collect::<Vec<_>>();
    if modalities.is_empty() {
        modalities.push(ModelModality::Text);
    }
    modalities.dedup();
    modalities
}

pub(super) fn parse_modality(value: &str) -> Option<ModelModality> {
    match value.trim().to_ascii_lowercase().as_str() {
        "text" => Some(ModelModality::Text),
        "image" => Some(ModelModality::Image),
        "audio" => Some(ModelModality::Audio),
        "video" => Some(ModelModality::Video),
        _ => None,
    }
}

pub async fn list_rules(state: &Application) -> Result<Vec<SidecarRule>, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    let resp = service
        .query_rules(QueryData::default())
        .await
        .map_err(format_command_error)?;
    Ok(resp.items.into_iter().map(SidecarRule::from).collect())
}

pub async fn save_rule(
    state: &Application,
    request: SaveRuleRequest,
) -> Result<SidecarRule, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    let rule = request.rule.trim().to_string();
    if rule.is_empty() {
        return Err("Rule text is required".to_string());
    }
    let id = service
        .upsert_rule(RuleData {
            id: request.id,
            rule,
        })
        .await
        .map_err(format_command_error)?;
    Ok(SidecarRule {
        id,
        rule: request.rule,
    })
}

pub async fn delete_rule(state: &Application, request: DeleteRuleRequest) -> Result<(), String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    service
        .delete_rule(&request.id)
        .await
        .map_err(format_command_error)?;
    Ok(())
}
