//! HTTP request decoding delegates to application operations.
use crate::{api::*, runtime::Application};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;

pub async fn dispatch(
    state: Arc<Application>,
    operation: &str,
    parameters: Value,
) -> Result<Value, String> {
    let session_id = parameters.pointer("/request/sessionId").cloned();
    let result = match operation {
        "list_sessions" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: ListSessionsRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(list_sessions(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "list_projects" => {
            serde_json::to_value(list_projects(&state).await?).map_err(|error| error.to_string())
        }
        "create_project" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: CreateProjectRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(create_project(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "load_session_summary" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                session_id: String,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(load_session_summary(&state, args.session_id).await?)
                .map_err(|error| error.to_string())
        }
        "list_child_sessions" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: ListChildSessionsRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(list_child_sessions(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "list_session_references" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: ListSessionReferencesRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(list_session_references(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "list_reference_directory" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: ListReferenceDirectoryRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(list_reference_directory(args.request).await?)
                .map_err(|error| error.to_string())
        }
        "load_session_timeline" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                session_id: String,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(load_session_timeline(&state, args.session_id).await?)
                .map_err(|error| error.to_string())
        }
        "load_session_timeline_before" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                session_id: String,
                before_cursor: String,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(
                load_session_timeline_before(&state, args.session_id, args.before_cursor).await?,
            )
            .map_err(|error| error.to_string())
        }
        "load_session_timeline_entries" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: LoadTimelineEntriesRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(load_session_timeline_entries(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "get_tool_runtime_state" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                session_id: String,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(get_tool_runtime_state(&state, &args.session_id).await?)
                .map_err(|error| error.to_string())
        }
        "query_tool_icons" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: QueryToolIconsRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(query_tool_icons(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "load_session_stream_preview" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                session_id: String,
                cursor: Option<String>,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(
                load_session_stream_preview(&state, args.session_id, args.cursor).await?,
            )
            .map_err(|error| error.to_string())
        }
        "load_subagent_timeline" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: LoadSubagentTimelineRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(load_subagent_timeline(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "send_user_input" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: SendUserInputRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(send_user_input(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "open_session" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: OpenSessionRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(open_session(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "interrupt_session" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: SessionActionRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(interrupt_session(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "stop_session" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: SessionActionRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(stop_session(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "resume_session" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: SessionActionRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(resume_session(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "truncate_conversation" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: TruncateConversationRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(truncate_conversation(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "load_tool_call" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                session_id: String,
                tool_call_db_id: i64,
                tool_call_id: Option<String>,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(
                load_tool_call(
                    &state,
                    args.session_id,
                    args.tool_call_db_id,
                    args.tool_call_id,
                )
                .await?,
            )
            .map_err(|error| error.to_string())
        }
        "list_pending_agent_input" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: SessionActionRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(list_pending_agent_input(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "answer_agent_input" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: AnswerAgentInputRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(answer_agent_input(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "cancel_agent_input" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: AgentInputActionRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(cancel_agent_input(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "get_agent_plan" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: SessionActionRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(get_agent_plan(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "get_session_resource_settings" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: SessionActionRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(get_session_resource_settings(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "get_session_model_settings" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: SessionActionRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(get_session_model_settings(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "save_session_model_settings" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: SaveSessionModelSettingsRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(save_session_model_settings(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "save_session_resource_rule" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: SaveSessionResourceRuleRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(save_session_resource_rule(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "delete_session_resource_rule" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: DeleteSessionResourceRuleRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(delete_session_resource_rule(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "delete_session" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: DeleteSessionRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(delete_session(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "rename_session" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: RenameSessionRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(rename_session(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "load_settings_overview" => serde_json::to_value(load_settings_overview(&state).await?)
            .map_err(|error| error.to_string()),
        "save_desktop_settings" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: SaveDesktopSettingsRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(save_desktop_settings(args.request).await?)
                .map_err(|error| error.to_string())
        }
        "load_session_page_size" => {
            serde_json::to_value(load_session_page_size().await?).map_err(|error| error.to_string())
        }
        "save_config_yaml" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: SaveConfigYamlRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(save_config_yaml(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "save_config_settings" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: SaveConfigSettingsRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(save_config_settings(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "save_core_config" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: SaveCoreConfigRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(save_core_config(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "save_provider" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: SaveProviderRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(save_provider(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "delete_provider" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: DeleteProviderRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(delete_provider(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "save_model" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: SaveModelRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(save_model(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "delete_model" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: DeleteModelRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(delete_model(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "set_default_model" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: SetDefaultModelRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(set_default_model(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "test_mcp_server" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: SaveMcpServerRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(test_mcp_server(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "list_node_environments" => serde_json::to_value(list_node_environments(&state).await?)
            .map_err(|error| error.to_string()),
        "save_node_environment" => {
            #[derive(Deserialize)]
            struct Args {
                request: SaveNodeEnvironmentRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            save_node_environment(&state, args.request).await?;
            Ok(serde_json::Value::Null)
        }
        "install_node_environment" => {
            #[derive(Deserialize)]
            struct Args {
                request: InstallNodeEnvironmentRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            install_node_environment(&state, args.request).await?;
            Ok(serde_json::Value::Null)
        }
        "set_default_node_environment" => {
            #[derive(Deserialize)]
            struct Args {
                request: NodeEnvironmentIdRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            set_default_node_environment(&state, args.request).await?;
            Ok(serde_json::Value::Null)
        }
        "delete_node_environment" => {
            #[derive(Deserialize)]
            struct Args {
                request: NodeEnvironmentIdRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            delete_node_environment(&state, args.request).await?;
            Ok(serde_json::Value::Null)
        }
        "save_mcp_server" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: SaveMcpServerRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(save_mcp_server(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "delete_mcp_server" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: DeleteMcpServerRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(delete_mcp_server(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "install_mcp_server" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: InstallMcpServerRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(install_mcp_server(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "set_mcp_server_enabled" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: SetMcpServerEnabledRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(set_mcp_server_enabled(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "normalize_config_path" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: NormalizeConfigPathRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(normalize_config_path(args.request)?)
                .map_err(|error| error.to_string())
        }
        "list_rules" => {
            serde_json::to_value(list_rules(&state).await?).map_err(|error| error.to_string())
        }
        "save_rule" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: SaveRuleRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(save_rule(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "delete_rule" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Args {
                request: DeleteRuleRequest,
            }
            let args: Args =
                serde_json::from_value(parameters).map_err(|error| error.to_string())?;
            serde_json::to_value(delete_rule(&state, args.request).await?)
                .map_err(|error| error.to_string())
        }
        "report_frontend_error" => crate::diagnostics::report(&state, parameters).await,
        "event_state" => state.events.read_state(parameters),
        "event_states" => Ok(state.events.read_states()),
        _ => Err(format!("Unknown operation: {operation}")),
    };
    if result.is_ok()
        && [
            "save_config_yaml",
            "save_config_settings",
            "save_core_config",
            "save_provider",
            "delete_provider",
            "save_model",
            "delete_model",
            "set_default_model",
            "save_mcp_server",
            "delete_mcp_server",
            "install_mcp_server",
            "set_mcp_server_enabled",
            "save_rule",
            "delete_rule",
            "save_desktop_settings",
        ]
        .contains(&operation)
    {
        state.events.emit(
            "sidecar://data-changed",
            serde_json::json!({"entityKind":"settings"}),
        )?;
    }
    if result.is_ok()
        && [
            "save_session_resource_rule",
            "delete_session_resource_rule",
            "save_session_model_settings",
        ]
        .contains(&operation)
    {
        state.events.emit(
            "sidecar://data-changed",
            serde_json::json!({"entityKind":"session", "sessionId":session_id}),
        )?;
    }
    result
}
