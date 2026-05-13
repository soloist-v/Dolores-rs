use crate::agent::{AgentFactory, AgentRuntimeConfig, AutonomousAgent};
use crate::config::{AgentProfileConfig, BootstrapSchemaConfig};
use crate::context::{AgentContext, ContextMessage};
use crate::storage::PrivateDir;
use crate::tools::create_agent_builder_tools;
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BootstrapClaim {
    pub key: String,
    pub value: String,
    #[serde(default)]
    pub evidence: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BootstrapConflict {
    pub topic: String,
    pub options: Vec<String>,
    pub evidence: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentBootstrapState {
    #[serde(default)]
    pub system_prompt: String,
    #[serde(default)]
    pub identity: String,
    #[serde(default)]
    pub rules: Vec<String>,
    #[serde(default)]
    pub goal: String,
    #[serde(default)]
    pub output_contract: String,
    #[serde(default)]
    pub facts: BTreeMap<String, String>,
    #[serde(default)]
    pub working_memory: Vec<String>,
    #[serde(default)]
    pub history: Vec<ContextMessage>,
    #[serde(default)]
    pub confirmed: Vec<BootstrapClaim>,
    #[serde(default)]
    pub uncertain: Vec<BootstrapClaim>,
    #[serde(default)]
    pub conflicts: Vec<BootstrapConflict>,
    #[serde(default)]
    pub discarded: Vec<BootstrapClaim>,
    #[serde(default)]
    pub next_actions: Vec<String>,
}

impl AgentBootstrapState {
    pub fn to_context(self, max_facts: Option<usize>) -> AgentContext {
        let mut ctx = AgentContext::new(
            self.system_prompt,
            self.identity,
            self.rules,
            self.goal,
            self.output_contract,
            max_facts,
        );
        for (k, v) in self.facts {
            let _ = ctx.set_fact(k, v);
        }
        for note in self.working_memory {
            ctx.remember(note);
        }
        for msg in self.history {
            let _ = ctx.add_message(
                msg.role,
                msg.content,
                msg.tool_calls,
                msg.tool_call_id,
                msg.reasoning,
            );
        }
        ctx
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

    validate_text_len(
        "$ .system_prompt",
        &state.system_prompt,
        schema.max_prompt_chars,
        &mut errors,
    );
    validate_text_len(
        "$ .identity",
        &state.identity,
        schema.max_short_text_chars,
        &mut errors,
    );
    validate_text_len("$ .goal", &state.goal, schema.max_prompt_chars, &mut errors);
    validate_text_len(
        "$ .output_contract",
        &state.output_contract,
        schema.max_prompt_chars,
        &mut errors,
    );
    validate_text_list(
        "$ .rules",
        &state.rules,
        schema.max_rules,
        schema.max_text_chars,
        &mut errors,
    );
    validate_text_list(
        "$ .working_memory",
        &state.working_memory,
        schema.max_working_memory,
        schema.max_text_chars,
        &mut errors,
    );
    validate_text_list(
        "$ .next_actions",
        &state.next_actions,
        schema.max_next_actions,
        schema.max_text_chars,
        &mut errors,
    );
    validate_facts(&state.facts, schema, &mut errors);
    validate_history(&state.history, schema, &mut errors);
    validate_claims("$ .confirmed", &state.confirmed, schema, &mut errors);
    validate_claims("$ .uncertain", &state.uncertain, schema, &mut errors);
    validate_claims("$ .discarded", &state.discarded, schema, &mut errors);
    validate_conflicts(&state.conflicts, schema, &mut errors);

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
    state.system_prompt = state.system_prompt.trim().to_string();
    state.identity = state.identity.trim().to_string();
    state.goal = state.goal.trim().to_string();
    state.output_contract = state.output_contract.trim().to_string();
    state.rules = clean_list(state.rules);
    state.working_memory = clean_list(state.working_memory);
    state.next_actions = clean_list(state.next_actions);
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

fn validate_text_list(
    path: &str,
    values: &[String],
    max_items: usize,
    max_chars: usize,
    errors: &mut Vec<ValidationIssue>,
) {
    if values.len() > max_items {
        errors.push(issue(
            path,
            "too many entries",
            values.len().to_string(),
            format!("<= {max_items} entries"),
        ));
    }
    for (idx, value) in values.iter().enumerate() {
        let item_path = format!("{path}[{idx}]");
        if value.trim().is_empty() {
            errors.push(issue(
                &item_path,
                "entry must not be empty",
                "",
                "non-empty text",
            ));
        }
        validate_text_len(&item_path, value, max_chars, errors);
    }
}

fn validate_facts(
    facts: &BTreeMap<String, String>,
    schema: &BootstrapSchemaConfig,
    errors: &mut Vec<ValidationIssue>,
) {
    if facts.len() > schema.max_facts {
        errors.push(issue(
            "$ .facts",
            "too many facts",
            facts.len().to_string(),
            format!("<= {} facts", schema.max_facts),
        ));
    }
    for (key, value) in facts {
        if key.trim().is_empty() {
            errors.push(issue(
                "$ .facts",
                "fact key must not be empty",
                "",
                "non-empty key",
            ));
        }
        if key.chars().count() > schema.max_short_text_chars {
            errors.push(issue(
                "$ .facts",
                "fact key is too long",
                preview(key),
                format!("<= {} chars", schema.max_short_text_chars),
            ));
        }
        if value.trim().is_empty() {
            errors.push(issue(
                "$ .facts",
                "fact value must not be empty",
                key,
                "non-empty value",
            ));
        }
        validate_text_len("$ .facts", value, schema.max_text_chars, errors);
    }
}

fn validate_history(
    history: &[ContextMessage],
    schema: &BootstrapSchemaConfig,
    errors: &mut Vec<ValidationIssue>,
) {
    if history.len() > schema.max_history_messages {
        errors.push(issue(
            "$ .history",
            "too many history messages",
            history.len().to_string(),
            format!("<= {} messages", schema.max_history_messages),
        ));
    }
    for (idx, msg) in history.iter().enumerate() {
        let path = format!("$ .history[{idx}]");
        if !matches!(msg.role.as_str(), "user" | "assistant" | "tool") {
            errors.push(issue(
                &path,
                "role must be user, assistant, or tool",
                &msg.role,
                "",
            ));
        }
        if msg.role == "tool" && msg.tool_call_id.trim().is_empty() {
            errors.push(issue(&path, "tool messages require tool_call_id", "", ""));
        }
        if msg.role != "tool" && !msg.tool_call_id.trim().is_empty() {
            errors.push(issue(
                &path,
                "tool_call_id is only valid for tool messages",
                &msg.tool_call_id,
                "",
            ));
        }
        if msg.role != "assistant" && !msg.tool_calls.is_empty() {
            errors.push(issue(
                &path,
                "tool_calls are only valid for assistant messages",
                "",
                "",
            ));
        }
        if msg.role != "assistant" && !msg.reasoning.trim().is_empty() {
            errors.push(issue(
                &path,
                "reasoning is only valid for assistant messages",
                "",
                "",
            ));
        }
        if msg.content.trim().is_empty() && msg.tool_calls.is_empty() {
            errors.push(issue(
                &path,
                "content must not be empty unless assistant tool_calls are present",
                "",
                "",
            ));
        }
        validate_text_len(
            &format!("{path}.content"),
            &msg.content,
            schema.max_history_content_chars,
            errors,
        );
    }
}

fn validate_claims(
    path: &str,
    claims: &[BootstrapClaim],
    schema: &BootstrapSchemaConfig,
    errors: &mut Vec<ValidationIssue>,
) {
    if claims.len() > schema.max_claims {
        errors.push(issue(
            path,
            "too many claims",
            claims.len().to_string(),
            format!("<= {} claims", schema.max_claims),
        ));
    }
    for (idx, claim) in claims.iter().enumerate() {
        let base = format!("{path}[{idx}]");
        validate_required_text(
            &format!("{base}.key"),
            &claim.key,
            schema.max_short_text_chars,
            errors,
        );
        validate_required_text(
            &format!("{base}.value"),
            &claim.value,
            schema.max_text_chars,
            errors,
        );
        validate_text_list(
            &format!("{base}.evidence"),
            &claim.evidence,
            schema.max_evidence_items,
            schema.max_text_chars,
            errors,
        );
    }
}

fn validate_conflicts(
    conflicts: &[BootstrapConflict],
    schema: &BootstrapSchemaConfig,
    errors: &mut Vec<ValidationIssue>,
) {
    if conflicts.len() > schema.max_conflicts {
        errors.push(issue(
            "$ .conflicts",
            "too many conflicts",
            conflicts.len().to_string(),
            format!("<= {} conflicts", schema.max_conflicts),
        ));
    }
    for (idx, conflict) in conflicts.iter().enumerate() {
        let base = format!("$ .conflicts[{idx}]");
        validate_required_text(
            &format!("{base}.topic"),
            &conflict.topic,
            schema.max_short_text_chars,
            errors,
        );
        if conflict.options.len() < 2 || conflict.options.len() > schema.max_conflict_options {
            errors.push(issue(
                format!("{base}.options"),
                "conflict options must contain 2-8 entries",
                conflict.options.len().to_string(),
                format!("2..={} entries", schema.max_conflict_options),
            ));
        }
        validate_text_list(
            &format!("{base}.options"),
            &conflict.options,
            schema.max_conflict_options,
            schema.max_text_chars,
            errors,
        );
        if conflict.evidence.is_empty() {
            errors.push(issue(
                format!("{base}.evidence"),
                "evidence is required",
                "",
                "",
            ));
        }
        validate_text_list(
            &format!("{base}.evidence"),
            &conflict.evidence,
            schema.max_evidence_items,
            schema.max_text_chars,
            errors,
        );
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

fn clean_list(values: Vec<String>) -> Vec<String> {
    values
        .into_iter()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .collect()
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

pub fn serialize_reboot_snapshot(snapshot: &Value) -> String {
    let mut sections = Vec::new();
    for key in [
        "system_prompt",
        "identity",
        "goal",
        "output_contract",
        "private_dir_overview",
        "context_archive_dir",
    ] {
        if let Some(value) = snapshot.get(key).and_then(Value::as_str)
            && !value.trim().is_empty()
        {
            sections.push(format!("## {key}\n{value}"));
        }
    }
    for key in [
        "rules",
        "facts",
        "working_memory",
        "tool_results",
        "history",
    ] {
        if let Some(value) = snapshot.get(key)
            && !value.is_null()
            && value.as_array().map(|a| !a.is_empty()).unwrap_or(true)
            && value.as_object().map(|o| !o.is_empty()).unwrap_or(true)
        {
            sections.push(format!(
                "## {key}\n{}",
                serde_json::to_string_pretty(value).unwrap_or_else(|_| "null".into())
            ));
        }
    }
    if sections.is_empty() {
        "(empty context snapshot)".into()
    } else {
        sections.join("\n\n")
    }
}

pub async fn archive_bootstrap_state(
    private_dir: &PrivateDir,
    bootstrap_path: &str,
) -> Result<String> {
    let content = private_dir.read_file(bootstrap_path).await?;
    let path = format!(
        "artifacts/bootstrap-archive-{}.json",
        chrono::Utc::now().timestamp_millis()
    );
    Ok(private_dir.write_file(&path, &content).await?)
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
    pub source_archive_path: String,
    pub source_archive_rel_path: String,
    pub target_chars: usize,
    pub hard_max_chars: usize,
    pub schema: BootstrapSchemaConfig,
    pub reboot_depth: usize,
    pub archive_dir: String,
}

pub async fn create_agent_builder_agent(
    factory: &AgentFactory,
    request: AgentBuilderRequest,
) -> Result<AutonomousAgent> {
    let AgentBuilderRequest {
        private_dir,
        bootstrap_path,
        source_archive_path,
        source_archive_rel_path,
        target_chars,
        hard_max_chars,
        schema,
        reboot_depth,
        archive_dir,
    } = request;

    let mut config: AgentRuntimeConfig = factory.config().clone();
    config.private_dir = Some(private_dir.clone());
    config.private_dir_id = factory.private_dir_id().to_string();
    config.tool_registry = Some(create_agent_builder_tools(
        private_dir,
        source_archive_path.clone(),
        source_archive_rel_path,
        bootstrap_path.clone(),
        target_chars,
        hard_max_chars,
        schema,
    )?);
    config.enable_virtual_tools = false;
    config.context_budget_fraction = config.context_budget_fraction.max(0.85);
    if let Some(app_config) = &config.app_config {
        config.max_facts = Some(app_config.agent.rebooter.profile.max_facts);
    }
    let builder_factory = AgentFactory::create(config).await?;
    let profile = factory
        .config()
        .app_config
        .as_ref()
        .map(|cfg| cfg.agent.rebooter.profile.clone())
        .unwrap_or_else(AgentProfileConfig::rebooter_default);
    let mut context = builder_factory.create_context(
        &profile.system_prompt,
        &profile.identity,
        profile.rules,
        &profile.goal,
        &profile.output_contract,
    );
    context.set_context_archive_dir(&profile.context_archive_dir);
    let agent = builder_factory.create_execution_agent(context);
    Ok(AutonomousAgent::with_reboot_state(
        builder_factory,
        agent,
        0,
        archive_dir,
        reboot_depth + 1,
    ))
}

pub fn rebuild_task_text(
    bootstrap_path: &str,
    target_chars: usize,
    hard_max_chars: usize,
    reason: &str,
    archived_md_path: &str,
) -> String {
    let reason_text = if reason.trim().is_empty() {
        String::new()
    } else {
        format!("\nReason for reboot: {}", reason.trim())
    };
    format!(
        "Rebuild a clean next-Agent bootstrap state from the context archive. Write the fixed JSON file at {bootstrap_path}, validate it, and revise until validation succeeds.\nTarget canonical JSON chars: {target_chars}.\nHard maximum canonical JSON chars: {hard_max_chars}.{reason_text}\n\nRequired JSON object fields:\n- system_prompt, identity, goal, output_contract: strings\n- rules, working_memory, next_actions: string arrays\n- facts: object mapping non-empty strings to non-empty strings\n- history: recent messages with role/content/tool_calls/tool_call_id/reasoning\n- confirmed, uncertain, discarded: arrays of {{key,value,evidence[]}}\n- conflicts: arrays of {{topic,options[],evidence[]}}\n\nUse read_context_snapshot/search_context_snapshot/search_private_dir to gather evidence from the archived Markdown context. Use write_bootstrap_state, validate_bootstrap_state, and edit_bootstrap_state until validation ok=true.\n\nThe previous generation's Markdown handoff archive has already been flushed to disk at:\n- {archived_md_path}"
    )
}

pub fn report_to_value(report: &BootstrapValidationReport) -> Value {
    json!(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_bootstrap() -> String {
        serde_json::to_string(&json!({
            "system_prompt": "sys",
            "identity": "id",
            "rules": ["rule"],
            "goal": "goal",
            "output_contract": "out",
            "facts": {"current_user_intent": "continue"},
            "working_memory": ["note"],
            "history": [{"role": "user", "content": "hello"}],
            "next_actions": ["continue"]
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
            &serde_json::to_string(&json!({"history": [{"role": "tool", "content": "x"}]}))
                .unwrap(),
            8000,
            12000,
            &BootstrapSchemaConfig::default(),
        )
        .unwrap_err();
        assert!(matches!(err, Error::BootstrapInvalid(_)));
    }
}
