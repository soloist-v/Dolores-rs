use crate::agent::{AgentFactory, AgentRuntimeConfig, AutonomousAgent};
use crate::config::{AgentProfileConfig, BootstrapSchemaConfig};
use crate::context::AgentContext;
use crate::storage::{PrivateDir, SessionStore};
use crate::tools::{
    AgentBuilderToolsConfig, create_agent_builder_tools, create_builtin_workspace_tools,
};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentBootstrapState {
    #[serde(default)]
    pub goal: String,
    #[serde(default)]
    pub progress: String,
}

impl AgentBootstrapState {
    pub fn apply_to_context(self, ctx: &mut AgentContext) {
        ctx.set_goal(self.goal);
        ctx.set_progress(self.progress);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidationIssue {
    pub path: String,
    pub message: String,
    #[serde(default)]
    pub value_preview: String,
    #[serde(default)]
    pub expected: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SizeDiagnostics {
    pub chars: usize,
    pub target_chars: usize,
    pub hard_max_chars: usize,
    pub within_target: bool,
    pub within_hard_limit: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BootstrapValidationReport {
    pub ok: bool,
    pub errors: Vec<ValidationIssue>,
    pub warnings: Vec<ValidationIssue>,
    pub size: SizeDiagnostics,
}

pub fn validate_bootstrap_json(
    text: &str,
    target_chars: usize,
    hard_max_chars: usize,
    schema: &BootstrapSchemaConfig,
) -> Result<(AgentBootstrapState, BootstrapValidationReport)> {
    let value: Value = serde_json::from_str(text).map_err(|exc| {
        Error::BootstrapInvalid(format!(
            "invalid JSON at line {}, column {}: {}",
            exc.line(),
            exc.column(),
            exc
        ))
    })?;
    let Some(obj) = value.as_object() else {
        return Err(Error::BootstrapInvalid(
            "bootstrap JSON root must be an object".into(),
        ));
    };
    validate_bootstrap_object(obj, target_chars, hard_max_chars, schema)
}

fn validate_bootstrap_object(
    obj: &Map<String, Value>,
    target_chars: usize,
    hard_max_chars: usize,
    schema: &BootstrapSchemaConfig,
) -> Result<(AgentBootstrapState, BootstrapValidationReport)> {
    let state: AgentBootstrapState = serde_json::from_value(Value::Object(obj.clone()))
        .map_err(|exc| Error::BootstrapInvalid(format!("bootstrap schema decode failed: {exc}")))?;
    let mut report = validate_bootstrap_state(&state, target_chars, hard_max_chars, schema);
    if !report.ok {
        return Err(Error::BootstrapInvalid(issue_summary(&report)));
    }
    Ok((normalize_bootstrap_state(state, &mut report), report))
}

fn validate_bootstrap_state(
    state: &AgentBootstrapState,
    target_chars: usize,
    hard_max_chars: usize,
    schema: &BootstrapSchemaConfig,
) -> BootstrapValidationReport {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    validate_required_text("$ .goal", &state.goal, schema.max_goal_chars, &mut errors);
    validate_required_text(
        "$ .progress",
        &state.progress,
        schema.max_progress_chars,
        &mut errors,
    );

    let canonical = canonical_bootstrap_json(state);
    let size = SizeDiagnostics {
        chars: canonical.chars().count(),
        target_chars,
        hard_max_chars,
        within_target: canonical.chars().count() <= target_chars,
        within_hard_limit: canonical.chars().count() <= hard_max_chars,
    };
    if !size.within_hard_limit {
        errors.push(issue(
            "$",
            "Bootstrap JSON exceeds hard_max_chars",
            size.chars.to_string(),
            format!("<= {hard_max_chars} chars"),
        ));
    } else if !size.within_target {
        warnings.push(issue(
            "$",
            "Bootstrap JSON exceeds target_chars; compress if possible",
            size.chars.to_string(),
            format!("<= {target_chars} chars"),
        ));
    }

    BootstrapValidationReport {
        ok: errors.is_empty(),
        errors,
        warnings,
        size,
    }
}

fn normalize_bootstrap_state(
    mut state: AgentBootstrapState,
    _report: &mut BootstrapValidationReport,
) -> AgentBootstrapState {
    state.goal = state.goal.trim().to_string();
    state.progress = state.progress.trim().to_string();
    state
}

fn validate_text_len(path: &str, value: &str, max: usize, errors: &mut Vec<ValidationIssue>) {
    if value.chars().count() > max {
        errors.push(issue(
            path,
            "text is too long",
            preview(value),
            format!("<= {max} chars"),
        ));
    }
}

fn validate_required_text(
    path: &str,
    value: &str,
    max_chars: usize,
    errors: &mut Vec<ValidationIssue>,
) {
    if value.trim().is_empty() {
        errors.push(issue(path, "value must not be empty", "", "non-empty text"));
    }
    validate_text_len(path, value, max_chars, errors);
}

fn issue(
    path: impl Into<String>,
    message: impl Into<String>,
    value_preview: impl Into<String>,
    expected: impl Into<String>,
) -> ValidationIssue {
    ValidationIssue {
        path: path.into().replace("$ ", "$"),
        message: message.into(),
        value_preview: value_preview.into(),
        expected: expected.into(),
    }
}

fn preview(value: &str) -> String {
    value.chars().take(120).collect()
}

fn issue_summary(report: &BootstrapValidationReport) -> String {
    report
        .errors
        .iter()
        .map(|issue| format!("{}: {}", issue.path, issue.message))
        .collect::<Vec<_>>()
        .join("; ")
}

pub fn canonical_bootstrap_json(state: &AgentBootstrapState) -> String {
    serde_json::to_string(state).unwrap_or_else(|_| "{}".into())
}

pub async fn load_valid_bootstrap_state(
    private_dir: &PrivateDir,
    bootstrap_path: &str,
    target_chars: usize,
    hard_max_chars: usize,
    schema: &BootstrapSchemaConfig,
) -> Result<(AgentBootstrapState, BootstrapValidationReport)> {
    let content = private_dir
        .read_file_if_exists(bootstrap_path)
        .await
        .ok_or_else(|| Error::BootstrapMissing(bootstrap_path.to_string()))?;
    validate_bootstrap_json(&content, target_chars, hard_max_chars, schema)
}

pub struct AgentBuilderRequest {
    pub private_dir: PrivateDir,
    pub bootstrap_path: String,
    pub target_chars: usize,
    pub hard_max_chars: usize,
    pub schema: BootstrapSchemaConfig,
    pub reboot_depth: usize,
}

pub async fn create_agent_builder_agent(
    factory: &AgentFactory,
    request: AgentBuilderRequest,
) -> Result<AutonomousAgent> {
    let AgentBuilderRequest {
        private_dir,
        bootstrap_path,
        target_chars,
        hard_max_chars,
        schema,
        reboot_depth,
    } = request;

    let mut config: AgentRuntimeConfig = factory.config().clone();
    config.private_dir = private_dir.clone();
    config.private_dir_id = factory.private_dir_id().to_string();
    config.session_store =
        create_rebuilder_session_store(&factory.config().session_store, reboot_depth).await?;
    let mut tool_registry = create_agent_builder_tools(AgentBuilderToolsConfig {
        private_dir,
        bootstrap_path: bootstrap_path.clone(),
        target_chars,
        hard_max_chars,
        schema,
    })?;
    if let Some(workspace_root) = config.workspace_root.clone() {
        let names = rebuilder_workspace_tool_names();
        tool_registry.merge(create_builtin_workspace_tools(workspace_root, &names).await?)?;
    }
    config.tool_registry = Some(tool_registry);
    if let Some(app_config) = &config.app_config {
        config.max_facts = Some(app_config.agent.rebuilder.profile.max_facts);
    }
    let builder_factory = AgentFactory::create(config).await?;
    let profile = factory
        .config()
        .app_config
        .as_ref()
        .map(|cfg| cfg.agent.rebuilder.profile.clone())
        .unwrap_or_else(AgentProfileConfig::rebuilder_default);
    let context =
        builder_factory.create_context(&profile.system_prompt, &profile.identity, profile.rules);
    let agent = builder_factory.create_execution_agent(context);
    Ok(AutonomousAgent::with_reboot_state(
        builder_factory,
        agent,
        0,
        reboot_depth + 1,
    ))
}

async fn create_rebuilder_session_store(
    main_store: &SessionStore,
    reboot_depth: usize,
) -> Result<SessionStore> {
    let root = main_store.root().await;
    let rebuilder_root = root.join("rebuilders").join(format!(
        "rebuild-depth-{reboot_depth}-{}",
        Uuid::new_v4().simple()
    ));
    Ok(SessionStore::create(rebuilder_root).await?)
}

pub fn rebuild_task_text(
    bootstrap_path: &str,
    conversation_log_path: &str,
    target_chars: usize,
    hard_max_chars: usize,
    reason: &str,
) -> String {
    let reason_text = if reason.trim().is_empty() {
        String::new()
    } else {
        format!("\nReason for reboot: {}", reason.trim())
    };
    format!(
        "Rebuild a clean next-Agent wake-up state from the saved session context. Write the fixed JSON file at {bootstrap_path}, validate it, and revise until validation succeeds.\nTarget canonical JSON chars: {target_chars}.\nHard maximum canonical JSON chars: {hard_max_chars}.{reason_text}\n\nRequired JSON object fields:\n- goal: string, the user's durable final objective\n- progress: string, what has already happened and what situation the next agent is waking up to\n\nDo not reconstruct conversation history. Do not write next_actions; planning belongs to the next agent. Keep the bootstrap compact and operational.\n\nThe complete conversation history is available at {conversation_log_path}. Consult it only when the current saved context is insufficient to rebuild goal and progress. Use workspace tools such as shell_command with rg, glob, list_files, and read_file as needed for targeted evidence. Use write_bootstrap_state, validate_bootstrap_state, and edit_bootstrap_state until validation ok=true."
    )
}

fn rebuilder_workspace_tool_names() -> Vec<String> {
    ["list_files", "glob", "read_file", "shell_command"]
        .into_iter()
        .map(str::to_string)
        .collect()
}

pub fn report_to_value(report: &BootstrapValidationReport) -> Value {
    json!(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_bootstrap() -> String {
        serde_json::to_string(&json!({
            "goal": "goal",
            "progress": "continue from here"
        }))
        .unwrap()
    }

    #[test]
    fn validates_bootstrap_schema() {
        let (_state, report) = validate_bootstrap_json(
            &valid_bootstrap(),
            8000,
            12000,
            &BootstrapSchemaConfig::default(),
        )
        .unwrap();
        assert!(report.ok);
    }

    #[test]
    fn rejects_invalid_json_and_message_shape() {
        assert!(
            validate_bootstrap_json("[]", 8000, 12000, &BootstrapSchemaConfig::default()).is_err()
        );
        let err = validate_bootstrap_json(
            &serde_json::to_string(&json!({"goal": "goal", "progress": ""})).unwrap(),
            8000,
            12000,
            &BootstrapSchemaConfig::default(),
        )
        .unwrap_err();
        assert!(matches!(err, Error::BootstrapInvalid(_)));
    }

    #[test]
    fn validates_goal_and_progress_field_limits() {
        let schema = BootstrapSchemaConfig {
            max_goal_chars: 4,
            max_progress_chars: 8,
        };
        let err = validate_bootstrap_json(
            &serde_json::to_string(&json!({"goal": "too long", "progress": "continue"})).unwrap(),
            8000,
            12000,
            &schema,
        )
        .unwrap_err();
        let Error::BootstrapInvalid(message) = err else {
            panic!("expected BootstrapInvalid");
        };
        assert!(message.contains("$.goal"));
    }

    #[tokio::test]
    async fn rebuilder_session_store_does_not_write_main_session_files() {
        let tmp = tempfile::tempdir().unwrap();
        let main_store = SessionStore::create(tmp.path().join("session"))
            .await
            .unwrap();
        let rebuilder_store = create_rebuilder_session_store(&main_store, 2)
            .await
            .unwrap();
        let message = rig_core::message::Message::user("rebuild task");

        let append_result = rebuilder_store.append_message(&message).await.unwrap();
        assert!(
            append_result
                .conversation_path
                .ends_with("conversation.jsonl")
        );
        let mut ctx = AgentContext::new("sys", "rebuilder", vec![], Some(40));
        ctx.set_goal("rebuild");
        ctx.set_progress("writing bootstrap");
        rebuilder_store.save_context(&ctx).await.unwrap();

        assert!(main_store.read_conversation_file().await.unwrap().is_none());
        let rebuilder_root = rebuilder_store.root().await;
        assert!(rebuilder_root.starts_with(tmp.path().join("session/rebuilders")));
        assert!(
            rebuilder_store
                .read_conversation_file()
                .await
                .unwrap()
                .unwrap()
                .contains("rebuild task")
        );
        let restored = rebuilder_store
            .load_context(Some(40))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(restored.progress(), "writing bootstrap");
    }
}
