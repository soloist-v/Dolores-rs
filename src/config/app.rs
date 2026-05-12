use super::{AgentConfig, ApiConfig, LlmConfig, ObservabilityConfig, StorageConfig, ToolsConfig};
use anyhow::{Context, Result};
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub tools: ToolsConfig,
    pub api: ApiConfig,
    pub llm: LlmConfig,
    pub agent: AgentConfig,
    pub storage: StorageConfig,
    pub observability: ObservabilityConfig,
}

pub async fn load_app_config_async(path: &Path) -> Result<AppConfig> {
    if !tokio::fs::try_exists(path).await? {
        anyhow::bail!("config file not found at {}", path.display());
    }
    let text = tokio::fs::read_to_string(path)
        .await
        .with_context(|| format!("failed to read {}", path.display()))?;
    if text.trim().is_empty() {
        return Ok(AppConfig::default());
    }
    let config: AppConfig = serde_yaml::from_str(&text).context("config.yaml must be a mapping")?;
    validate_app_config(&config)?;
    Ok(config)
}

fn validate_app_config(config: &AppConfig) -> Result<()> {
    config.llm.validate()?;
    config.agent.validate()?;
    Ok(())
}

pub fn resolve_workspace_path(base: &Path, value: &str) -> PathBuf {
    let p = PathBuf::from(value);
    if p.is_absolute() { p } else { base.join(p) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_use_local_test_assets() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.api.key_file, "mimo_key");
        assert_eq!(cfg.tools.manifests, vec!["tools/**/*.yaml"]);
        assert_eq!(cfg.storage.private_dir, "${session_dir}/private");
        assert_eq!(
            cfg.observability.sqlite_path,
            "${session_dir}/logs/events.sqlite"
        );
        assert_eq!(cfg.agent.identity, "CodingAgent");
        assert!(cfg.agent.system_prompt.contains("capable agent"));
    }

    #[test]
    fn agent_prompt_fields_can_be_overridden() {
        let cfg: AppConfig = serde_yaml::from_str(
            r#"
agent:
  system_prompt: custom system
  identity: CustomAgent
  rules:
    - custom rule
  goal: custom goal
  output_contract: custom output
"#,
        )
        .unwrap();
        assert_eq!(cfg.agent.system_prompt, "custom system");
        assert_eq!(cfg.agent.identity, "CustomAgent");
        assert_eq!(cfg.agent.rules, vec!["custom rule"]);
        assert_eq!(cfg.agent.goal, "custom goal");
        assert_eq!(cfg.agent.output_contract, "custom output");
    }

    #[test]
    fn rebooter_fields_can_be_overridden() {
        let cfg: AppConfig = serde_yaml::from_str(
            r#"
agent:
  rebooter:
    system_prompt: rebuild system
    identity: Rebuilder
    rules:
      - rebuild rule
    goal: rebuild goal
    output_contract: rebuild output
    context_budget_fraction: 0.25
    max_facts: 12
    max_reboot_depth_per_user_message: 2
    target_chars: 3000
    hard_max_chars: 5000
    max_builder_turns: 4
    context_archive_dir: artifacts/custom-rebooter-archives
    artifacts:
      bootstrap_working_path: artifacts/custom-bootstrap.json
    schema:
      max_short_text_chars: 111
      max_text_chars: 222
      max_prompt_chars: 333
      max_history_content_chars: 444
      max_rules: 5
      max_facts: 6
      max_working_memory: 7
      max_history_messages: 8
      max_claims: 9
      max_conflicts: 10
      max_next_actions: 11
      max_evidence_items: 12
      max_conflict_options: 3
"#,
        )
        .unwrap();
        let rebooter = &cfg.agent.rebooter;
        assert_eq!(rebooter.profile.system_prompt, "rebuild system");
        assert_eq!(rebooter.profile.identity, "Rebuilder");
        assert_eq!(rebooter.profile.rules, vec!["rebuild rule"]);
        assert_eq!(rebooter.profile.goal, "rebuild goal");
        assert_eq!(rebooter.profile.output_contract, "rebuild output");
        assert_eq!(rebooter.profile.context_budget_fraction, 0.25);
        assert_eq!(rebooter.profile.max_facts, 12);
        assert_eq!(rebooter.max_reboot_depth_per_user_message, 2);
        assert_eq!(rebooter.target_chars, 3000);
        assert_eq!(rebooter.hard_max_chars, 5000);
        assert_eq!(rebooter.max_builder_turns, 4);
        assert_eq!(
            rebooter.profile.context_archive_dir,
            "artifacts/custom-rebooter-archives"
        );
        assert_eq!(
            rebooter.artifacts.bootstrap_working_path,
            "artifacts/custom-bootstrap.json"
        );
        assert_eq!(rebooter.schema.max_short_text_chars, 111);
        assert_eq!(rebooter.schema.max_text_chars, 222);
        assert_eq!(rebooter.schema.max_conflict_options, 3);
    }
}
