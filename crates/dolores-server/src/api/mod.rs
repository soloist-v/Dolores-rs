//! Application API, independent of Tauri and HTTP extraction.
use crate::application::CoreService;
use crate::application::mcp::TestMcpServerResponse;
use crate::events::EventHub;
use crate::runtime::Application;
use anyhow::{Context, anyhow, bail};
use base64::Engine;
use chrono::{DateTime, Utc};
use dolores_infra::agent::{AgentRunError, AgentRunState};
use dolores_infra::config::{Config, ModelDefault};
use dolores_infra::database::model::{
    AgentInputRequestData, AgentKind, AgentPlanData, CommandServerCfg, CommandSubcommandCfg,
    ConversationData, DEFAULT_PROJECT_ID, InstalledMcpServer, McpClientPolicy, McpServerCredential,
    McpServerManifest, McpServerRegistration, McpServerSource, McpServerSpec, MessageType,
    ModelData, ProjectData, ProviderData, RuleData, SessionData, StdioMcpCfg, StreamableHttpMcpCfg,
};
use dolores_infra::domain::request::{
    CreateSessionContext, CreateSessionReq, ProjectContext as CoreProjectContext,
    QueryConversationReq, QueryData, QuerySessionReq, SendInputReq, UpdateSessionReq,
};
use dolores_infra::domain::response::{AgentLiveStatus, CoreSessionSummary};
use dolores_infra::events::event::{ContextRecoveryEvent, DataChangedEvent, McpStateChangedEvent};
use dolores_infra::events::notify::ServiceNotification;
use dolores_infra::input::{
    document_media_type, file_path_to_url, image_media_type, infer_mime_type, is_image_mime,
};
use dolores_infra::model::builtin_provider_templates;
use dolores_infra::model::{ApiProtocol, ModelCapabilities, ModelModalities, ModelModality};
use dolores_infra::session::resource::{SessionResourceKind, SessionRuleEffect};
use dolores_infra::tools::{ToolIcon, ToolOrigin};
pub use dolores_infra::utils::paths::current_exe_dir;
use fnm::{InstallNodeOptions, NodeInstallEvent, NodeInstallStage};
use image::{GenericImageView, ImageFormat};
use rig_core::message::{AssistantContent, Message, ToolCall, ToolResultContent, UserContent};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use serde_yaml::value::{Tag, TaggedValue};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Mutex;
use uuid::Uuid;

mod contracts;
pub use contracts::*;
mod projection;
use projection::*;
mod sessions;
pub use sessions::*;
mod settings;
pub use settings::*;
mod mcp;
pub use mcp::*;
mod node;
pub use node::*;
mod paths;
pub use paths::*;
mod events;
pub use events::emit_service_notification;
use events::*;

#[cfg(test)]
mod provider_icon_tests {
    use super::*;
    use image::{ColorType, ImageEncoder, codecs::png::PngEncoder};

    fn png_data_url(width: u32, height: u32) -> String {
        let mut data = Vec::new();
        let pixels = vec![0_u8; (width * height * 4) as usize];
        PngEncoder::new(&mut data)
            .write_image(&pixels, width, height, ColorType::Rgba8.into())
            .unwrap();
        provider_icon_data_url(&data, "image/png").unwrap()
    }

    #[test]
    fn provider_icon_data_url_round_trips() {
        let data_url = png_data_url(16, 16);

        let (data, media_type) = provider_icon_from_data_url(Some(&data_url)).unwrap();

        assert!(!data.is_empty());
        assert_eq!(media_type, "image/png");
    }

    #[test]
    fn provider_icon_rejects_images_larger_than_the_dimension_limit() {
        let data_url = png_data_url(MAX_PROVIDER_ICON_DIMENSION + 1, 1);

        assert!(provider_icon_from_data_url(Some(&data_url)).is_err());
    }
}

#[cfg(test)]
mod data_changed_tests {
    use super::*;

    #[test]
    fn session_changes_identify_the_session_for_window_filtering() {
        let payload = data_changed_payload(DataChangedEvent::Session {
            id: "session-1".into(),
        });
        assert_eq!(payload["entityKind"], "session");
        assert_eq!(payload["entityId"], "session-1");
        assert_eq!(payload["sessionId"], "session-1");
    }

    #[test]
    fn list_changes_are_global_and_use_the_backend_category() {
        let payload = data_changed_payload(DataChangedEvent::Session { id: String::new() });
        assert_eq!(payload["entityKind"], "session_list");
        assert!(payload["entityId"].is_null());
        assert!(payload["sessionId"].is_null());
    }
}

#[cfg(test)]
mod tool_status_tests {
    use super::*;

    fn tool_result_row(ext_data: Option<Value>) -> ConversationData {
        ConversationData::from_message(
            Utc::now(),
            0,
            "test-run",
            Message::User {
                content: vec![UserContent::Text(rig_core::message::Text::new("result"))],
            },
            None,
            false,
            ext_data,
        )
    }

    #[test]
    fn tool_status_is_derived_from_the_persisted_result() {
        assert_eq!(tool_call_status(None), "pending");
        assert_eq!(tool_call_status(Some(&tool_result_row(None))), "completed");
        assert_eq!(
            tool_call_status(Some(&tool_result_row(Some(json!({
                "tool_execution": { "ok": true }
            }))))),
            "completed"
        );
        assert_eq!(
            tool_call_status(Some(&tool_result_row(Some(json!({
                "tool_execution": { "ok": false }
            }))))),
            "error"
        );
    }
}

#[cfg(test)]
mod workspace_opener_tests {
    use super::*;

    #[test]
    fn defaults_always_include_file_manager() {
        let openers = default_workspace_openers();
        assert_eq!(openers.default_id, "file-manager");
        assert!(openers.items.iter().any(|item| {
            item.id == "file-manager" && item.kind == "fileManager" && item.enabled
        }));
    }

    #[test]
    fn session_page_size_uses_supported_values_or_the_default() {
        let mut settings = SidecarDesktopSettings::default();
        assert_eq!(effective_session_page_size(&settings), 10);
        for page_size in [10, 20, 50] {
            settings.session_page_size = Some(page_size);
            assert_eq!(effective_session_page_size(&settings), page_size);
        }
        settings.session_page_size = Some(25);
        assert_eq!(effective_session_page_size(&settings), 10);
    }

    #[test]
    fn default_data_home_uses_data_directory() {
        assert_eq!(
            default_data_home()
                .file_name()
                .and_then(|name| name.to_str()),
            Some("data")
        );
    }

    #[test]
    fn default_vscode_uses_the_command_opener_contract() {
        let openers = default_workspace_openers();
        let vscode = openers
            .items
            .iter()
            .find(|item| item.id == "vscode")
            .expect("VS Code opener must exist");
        assert_eq!(vscode.kind, "command");
        assert_eq!(vscode.command, "code");
        assert_eq!(vscode.args, ["{workspace}"]);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_defaults_include_requested_openers() {
        let openers = default_workspace_openers();
        for id in ["terminal", "vscode", "zed", "wsl"] {
            assert!(openers.items.iter().any(|item| item.id == id));
        }
    }

    #[test]
    fn normalization_repairs_an_unavailable_default() {
        let mut openers = default_workspace_openers();
        openers.default_id = "missing".to_string();
        let normalized = normalize_workspace_openers(openers).expect("valid opener settings");
        assert_eq!(normalized.default_id, "file-manager");
    }

    #[test]
    fn normalization_rejects_duplicate_ids() {
        let mut openers = default_workspace_openers();
        openers.items.push(openers.items[0].clone());
        let error = normalize_workspace_openers(openers).expect_err("duplicate IDs must fail");
        assert!(error.to_string().contains("must be unique"));
    }

    #[test]
    fn normalization_preserves_valid_custom_icon_references() {
        let mut openers = default_workspace_openers();
        let custom_icon = format!("custom:{}", "a".repeat(64));
        openers.items[0].icon = custom_icon.clone();

        let normalized = normalize_workspace_openers(openers).expect("valid opener settings");

        assert_eq!(normalized.items[0].icon, custom_icon);
        assert!(!valid_workspace_opener_icon(&format!(
            "custom:{}",
            "z".repeat(64)
        )));
    }

    #[test]
    fn context_references_are_appended_after_the_current_request() {
        assert_eq!(
            compose_user_text(
                "Do the work",
                Some("<context_references>[]</context_references>")
            )
            .as_deref(),
            Some("Do the work\n\n<context_references>[]</context_references>")
        );
        assert_eq!(
            compose_user_text("", Some("context only")).as_deref(),
            Some("context only")
        );
    }

    #[test]
    fn send_user_input_accepts_camel_case_existing_project_context() {
        let request = serde_json::from_value::<SendUserInputRequest>(serde_json::json!({
            "sessionId": null,
            "sessionContext": {
                "project": {
                    "kind": "existing",
                    "projectId": "project-123"
                }
            },
            "text": "Analyze this project",
            "attachments": [],
            "references": []
        }))
        .expect("the renderer request shape must deserialize");

        let project = request
            .session_context
            .and_then(|context| context.project)
            .expect("project context must be present");
        match project {
            SidecarProjectContext::Existing { project_id } => {
                assert_eq!(project_id, "project-123");
            }
            SidecarProjectContext::Draft { .. } => panic!("expected an existing project"),
        }
    }

    #[tokio::test]
    async fn project_workspace_is_only_accepted_for_new_sessions() {
        let workspace = std::env::temp_dir().join(format!(
            "dolores-sidecar-project-test-{}",
            uuid::Uuid::new_v4()
        ));
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        let workspace_text = workspace.to_string_lossy().into_owned();

        let selected = validate_new_session_workspace(None, Some(&workspace_text))
            .await
            .unwrap();
        assert_eq!(selected.as_deref(), Some(workspace.as_path()));

        let error = validate_new_session_workspace(Some("existing-session"), Some(&workspace_text))
            .await
            .expect_err("an existing session cannot replace its workspace");
        assert!(error.to_string().contains("only be used when creating"));

        tokio::fs::remove_dir_all(workspace).await.unwrap();
    }

    #[tokio::test]
    async fn missing_project_workspace_keeps_managed_workspace_behavior() {
        assert!(
            validate_new_session_workspace(None, None)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            validate_new_session_workspace(None, Some("   "))
                .await
                .unwrap()
                .is_none()
        );
    }
}

async fn core_service(state: &Application) -> anyhow::Result<Arc<CoreService>> {
    state.core().await
}

type ToolResultMap = HashMap<(i64, String), ConversationData>;
