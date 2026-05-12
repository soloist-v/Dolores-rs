use crate::context::{AgentContext, ContextMessage};
use crate::storage::PrivateDir;
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const BOOTSTRAP_WORKING_PATH: &str = "artifacts/next-agent-bootstrap.json";
pub const DEFAULT_TARGET_CHARS: usize = 8000;
pub const DEFAULT_HARD_MAX_CHARS: usize = 12000;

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
    pub facts: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub working_memory: Vec<String>,
    #[serde(default)]
    pub history: Vec<ContextMessage>,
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
pub struct BootstrapValidationReport {
    pub ok: bool,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub chars: usize,
    pub target_chars: usize,
    pub hard_max_chars: usize,
}

pub fn validate_bootstrap_json(
    text: &str,
    target_chars: usize,
    hard_max_chars: usize,
) -> Result<(AgentBootstrapState, BootstrapValidationReport)> {
    let chars = text.chars().count();
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    if chars > hard_max_chars {
        errors.push(format!(
            "Bootstrap JSON exceeds hard_max_chars: {chars} > {hard_max_chars}"
        ));
    } else if chars > target_chars {
        warnings.push(format!(
            "Bootstrap JSON exceeds target_chars: {chars} > {target_chars}"
        ));
    }
    let state: AgentBootstrapState = serde_json::from_str(text)?;
    let report = BootstrapValidationReport {
        ok: errors.is_empty(),
        errors,
        warnings,
        chars,
        target_chars,
        hard_max_chars,
    };
    if !report.ok {
        bail!("bootstrap validation failed: {:?}", report.errors);
    }
    Ok((state, report))
}

pub fn build_bootstrap_from_snapshot(snapshot: &Value, target_chars: usize) -> AgentBootstrapState {
    let mut state = AgentBootstrapState {
        system_prompt: snapshot["system_prompt"].as_str().unwrap_or("").to_string(),
        identity: snapshot["identity"].as_str().unwrap_or("").to_string(),
        rules: serde_json::from_value(snapshot["rules"].clone()).unwrap_or_default(),
        goal: snapshot["goal"].as_str().unwrap_or("").to_string(),
        output_contract: snapshot["output_contract"]
            .as_str()
            .unwrap_or("")
            .to_string(),
        facts: serde_json::from_value(snapshot["facts"].clone()).unwrap_or_default(),
        working_memory: serde_json::from_value(snapshot["working_memory"].clone())
            .unwrap_or_default(),
        history: serde_json::from_value(snapshot["history"].clone()).unwrap_or_default(),
        next_actions: vec![
            "Continue the user's interrupted task after automatic context rebuild.".into(),
        ],
    };
    state.history = state
        .history
        .into_iter()
        .rev()
        .take(8)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    while serde_json::to_string(&state)
        .unwrap_or_default()
        .chars()
        .count()
        > target_chars
        && !state.history.is_empty()
    {
        state.history.remove(0);
    }
    while serde_json::to_string(&state)
        .unwrap_or_default()
        .chars()
        .count()
        > target_chars
        && !state.working_memory.is_empty()
    {
        state.working_memory.remove(0);
    }
    state
}

pub fn serialize_reboot_snapshot(snapshot: &Value) -> String {
    format!(
        "```json\n{}\n```",
        serde_json::to_string_pretty(snapshot).unwrap_or_else(|_| "{}".into())
    )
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
    private_dir.write_file(&path, &content).await
}

pub async fn write_valid_bootstrap(
    private_dir: &PrivateDir,
    path: &str,
    snapshot: &Value,
    target_chars: usize,
    hard_max_chars: usize,
) -> Result<(AgentBootstrapState, BootstrapValidationReport)> {
    let state = build_bootstrap_from_snapshot(snapshot, target_chars);
    let text = serde_json::to_string_pretty(&state)?;
    private_dir.write_file(path, &text).await?;
    validate_bootstrap_json(&text, target_chars, hard_max_chars)
}

pub fn report_to_value(report: &BootstrapValidationReport) -> Value {
    json!(report)
}
