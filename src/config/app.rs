use super::{AgentConfig, ApiConfig, LlmConfig, ToolsConfig};
use anyhow::{Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_yaml::{Mapping, Value as YamlValue};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct AppConfig {
    pub tools: ToolsConfig,
    pub api: ApiConfig,
    pub llm: LlmConfig,
    pub agent: AgentConfig,
    pub observability: ObservabilityConfig,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct ObservabilityConfig {
    pub sqlite_path: String,
}

impl Default for ObservabilityConfig {
    fn default() -> Self {
        Self {
            sqlite_path: "${session_dir}/logs/events.sqlite".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConfigTemplateContext {
    pub workspace: PathBuf,
    pub config_dir: PathBuf,
    pub exe_dir: PathBuf,
    pub session_id: String,
    pub session_dir: PathBuf,
    pub private_dir: PathBuf,
    pub process_dir: PathBuf,
}

impl ConfigTemplateContext {
    pub fn with_private_dir(&self, private_dir: PathBuf) -> Self {
        Self {
            workspace: self.workspace.clone(),
            config_dir: self.config_dir.clone(),
            exe_dir: self.exe_dir.clone(),
            session_id: self.session_id.clone(),
            session_dir: self.session_dir.clone(),
            private_dir,
            process_dir: self.process_dir.clone(),
        }
    }

    pub fn dolores_dir(&self) -> PathBuf {
        self.workspace.join(".dolores")
    }
}

pub async fn load_app_config_with_context(
    path: &Path,
    base_context: ConfigTemplateContext,
) -> Result<AppConfig> {
    let text = read_config_text(path).await?;
    load_app_config_from_text_with_context(&text, base_context)
}

async fn read_config_text(path: &Path) -> Result<String> {
    if !tokio::fs::try_exists(path).await? {
        anyhow::bail!("config file not found at {}", path.display());
    }
    tokio::fs::read_to_string(path)
        .await
        .with_context(|| format!("failed to read {}", path.display()))
}

fn load_app_config_from_text_with_context(
    text: &str,
    context: ConfigTemplateContext,
) -> Result<AppConfig> {
    let merged_yaml = merged_config_yaml(text)?;
    let rendered_yaml = render_config_template(&merged_yaml, &context)?;
    let mut config: AppConfig =
        serde_yaml::from_str(&rendered_yaml).context("rendered config.yaml must be a mapping")?;
    finalize_workspace_paths(&mut config, &context.workspace);
    validate_app_config(&config)?;
    Ok(config)
}

fn merged_config_yaml(text: &str) -> Result<String> {
    let mut merged = serde_yaml::to_value(AppConfig::default())?;
    let user_value = if text.trim().is_empty() {
        YamlValue::Mapping(Mapping::new())
    } else {
        serde_yaml::from_str(text).context("config.yaml must be a mapping")?
    };
    if !matches!(user_value, YamlValue::Mapping(_)) {
        anyhow::bail!("config.yaml must be a mapping");
    }
    merge_yaml(&mut merged, user_value);
    Ok(serde_yaml::to_string(&merged)?)
}

fn merge_yaml(base: &mut YamlValue, override_value: YamlValue) {
    match (base, override_value) {
        (YamlValue::Mapping(base_map), YamlValue::Mapping(override_map)) => {
            for (key, value) in override_map {
                if let Some(base_value) = base_map.get_mut(&key) {
                    merge_yaml(base_value, value);
                } else {
                    base_map.insert(key, value);
                }
            }
        }
        (base, override_value) => {
            *base = override_value;
        }
    }
}

fn validate_app_config(config: &AppConfig) -> Result<()> {
    config.llm.validate()?;
    config.agent.validate()?;
    Ok(())
}

fn finalize_workspace_paths(config: &mut AppConfig, workspace: &Path) {
    config.api.key_file = workspace_path_string(workspace, &config.api.key_file);
    config.observability.sqlite_path =
        workspace_path_string(workspace, &config.observability.sqlite_path);
    for manifest in &mut config.tools.manifests {
        *manifest = workspace_path_string(workspace, manifest);
    }
}

fn workspace_path_string(workspace: &Path, value: &str) -> String {
    let path = PathBuf::from(value);
    let path = if path.is_absolute() {
        path
    } else {
        workspace.join(path)
    };
    path_template_string(&path)
}

pub fn render_config_template(text: &str, ctx: &ConfigTemplateContext) -> Result<String> {
    static TEMPLATE_RE: OnceLock<Regex> = OnceLock::new();
    let re = TEMPLATE_RE.get_or_init(|| Regex::new(r"\$\{([A-Za-z_][A-Za-z0-9_]*)\}").unwrap());
    let mut rendered = String::with_capacity(text.len());
    let mut last = 0;
    for caps in re.captures_iter(text) {
        let whole = caps.get(0).unwrap();
        rendered.push_str(&text[last..whole.start()]);
        rendered.push_str(&config_template_value(&caps[1], ctx)?);
        last = whole.end();
    }
    rendered.push_str(&text[last..]);
    if rendered.contains("${") {
        anyhow::bail!("unterminated or invalid config template variable in rendered config");
    }
    Ok(rendered)
}

fn config_template_value(name: &str, ctx: &ConfigTemplateContext) -> Result<String> {
    let path = match name {
        "workspace" | "cwd" => ctx.workspace.clone(),
        "dolores_dir" => ctx.dolores_dir(),
        "session_id" => return Ok(ctx.session_id.clone()),
        "session_dir" => ctx.session_dir.clone(),
        "config_dir" => ctx.config_dir.clone(),
        "exe_dir" => ctx.exe_dir.clone(),
        "private_dir" => ctx.private_dir.clone(),
        "process_dir" => ctx.process_dir.clone(),
        _ => anyhow::bail!("unknown config template variable: {name}"),
    };
    Ok(path_template_string(&path))
}

fn path_template_string(path: &Path) -> String {
    normalize_windows_verbatim_path(path.to_path_buf())
        .to_string_lossy()
        .replace('\\', "/")
        .to_string()
}

pub fn normalize_windows_verbatim_path(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_use_local_test_assets() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.api.key_file, "mimo_key");
        assert_eq!(cfg.tools.manifests, vec!["tools/**/*.yaml"]);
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

    fn test_context() -> ConfigTemplateContext {
        ConfigTemplateContext {
            workspace: PathBuf::from("D:/work"),
            config_dir: PathBuf::from("D:/work/.dolores"),
            exe_dir: PathBuf::from("D:/bin"),
            session_id: "sid123".into(),
            session_dir: PathBuf::from("D:/work/.dolores/sessions/sid123"),
            private_dir: PathBuf::from("D:/work/.dolores/sessions/sid123/private"),
            process_dir: PathBuf::from("D:/work/.dolores/sessions/sid123/processes"),
        }
    }

    #[test]
    fn config_template_expands_runtime_variables() {
        let ctx = test_context();
        let rendered = render_config_template(
            "${workspace}|${cwd}|${dolores_dir}|${session_id}|${session_dir}|${config_dir}|${exe_dir}|${private_dir}|${process_dir}",
            &ctx,
        )
        .unwrap();
        assert_eq!(
            rendered,
            "D:/work|D:/work|D:/work/.dolores|sid123|D:/work/.dolores/sessions/sid123|D:/work/.dolores|D:/bin|D:/work/.dolores/sessions/sid123/private|D:/work/.dolores/sessions/sid123/processes"
        );
    }

    #[cfg(windows)]
    #[test]
    fn config_templates_strip_windows_verbatim_prefix() {
        let mut ctx = test_context();
        ctx.session_dir = PathBuf::from(r"\\?\D:\work\.dolores\sessions\sid123");
        let rendered = render_config_template("${session_dir}/private", &ctx).unwrap();
        assert_eq!(rendered, "D:/work/.dolores/sessions/sid123/private");
    }

    #[test]
    fn contextual_load_renders_defaults_and_private_artifacts() {
        let base = ConfigTemplateContext {
            private_dir: PathBuf::from("D:/work/.dolores/sessions/sid123/private"),
            ..test_context()
        };
        let config = load_app_config_from_text_with_context(
            r#"
api:
  key_file: mimo_key
agent:
  system_prompt: "workspace is ${workspace}"
"#,
            base,
        )
        .unwrap();
        assert_eq!(config.api.key_file, "D:/work/mimo_key");
        assert_eq!(config.tools.manifests, vec!["D:/work/tools/**/*.yaml"]);
        assert_eq!(
            config.observability.sqlite_path,
            "D:/work/.dolores/sessions/sid123/logs/events.sqlite"
        );
        assert_eq!(
            config.agent.context_archive_dir,
            "D:/work/.dolores/sessions/sid123/private/artifacts/main-context-archives"
        );
        assert_eq!(
            config.agent.rebooter.artifacts.bootstrap_working_path,
            "D:/work/.dolores/sessions/sid123/private/artifacts/next-agent-bootstrap.json"
        );
        assert_eq!(config.agent.system_prompt, "workspace is D:/work");
    }

    #[test]
    fn contextual_load_can_use_private_dir_in_user_yaml_single_pass() {
        let base = ConfigTemplateContext {
            private_dir: PathBuf::from("D:/work/.dolores/sessions/sid123/private"),
            ..test_context()
        };
        let config = load_app_config_from_text_with_context(
            r#"
agent:
  goal: "private is ${private_dir}"
  rebooter:
    artifacts:
      bootstrap_working_path: ${private_dir}/artifacts/custom-bootstrap.json
"#,
            base,
        )
        .unwrap();
        let expected_private = path_template_string(
            &PathBuf::from("D:/work/.dolores/sessions/sid123").join("private"),
        );
        assert_eq!(config.agent.goal, format!("private is {expected_private}"));
        assert_eq!(
            config.agent.rebooter.artifacts.bootstrap_working_path,
            "D:/work/.dolores/sessions/sid123/private/artifacts/custom-bootstrap.json"
        );
    }

    #[test]
    fn contextual_load_keeps_absolute_paths_absolute() {
        let base = ConfigTemplateContext {
            private_dir: PathBuf::from("D:/work/.dolores/sessions/sid123/private"),
            ..test_context()
        };
        let config = load_app_config_from_text_with_context(
            r#"
api:
  key_file: D:/keys/mimo_key
observability:
  sqlite_path: D:/logs/events.sqlite
tools:
  manifests:
    - D:/tools/**/*.yaml
"#,
            base,
        )
        .unwrap();
        assert_eq!(config.api.key_file, "D:/keys/mimo_key");
        assert_eq!(config.observability.sqlite_path, "D:/logs/events.sqlite");
        assert_eq!(config.tools.manifests, vec!["D:/tools/**/*.yaml"]);
    }
}
