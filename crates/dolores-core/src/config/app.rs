use super::{AgentConfig, ModelRefConfig, ToolsConfig};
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
            sqlite_path: "${data_home}/data.sqlite".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConfigTemplateContext {
    pub data_home: PathBuf,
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
            data_home: self.data_home.clone(),
            workspace: self.workspace.clone(),
            config_dir: self.config_dir.clone(),
            exe_dir: self.exe_dir.clone(),
            session_id: self.session_id.clone(),
            session_dir: self.session_dir.clone(),
            private_dir,
            process_dir: self.process_dir.clone(),
        }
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
    let mut rendered_value: YamlValue =
        serde_yaml::from_str(&rendered_yaml).context("rendered config.yaml must be valid YAML")?;
    normalize_model_tags(&mut rendered_value);
    let mut config: AppConfig =
        serde_yaml::from_value(rendered_value).context("rendered config.yaml must be a mapping")?;
    finalize_config_paths(&mut config, &context.workspace, &context.data_home);
    validate_app_config(&config)?;
    Ok(config)
}

fn normalize_model_tags(value: &mut YamlValue) {
    match value {
        YamlValue::Tagged(tagged)
            if tagged.tag == "None" || tagged.tag == "Id" || tagged.tag == "Inline" =>
        {
            let tag = tagged.tag.to_string().trim_start_matches('!').to_string();
            let inner = std::mem::replace(&mut tagged.value, YamlValue::Null);
            let mut map = Mapping::new();
            map.insert(YamlValue::String(tag), inner);
            *value = YamlValue::Mapping(map);
        }
        YamlValue::Tagged(tagged) => normalize_model_tags(&mut tagged.value),
        YamlValue::Mapping(map) => {
            for item in map.values_mut() {
                normalize_model_tags(item);
            }
        }
        YamlValue::Sequence(items) => {
            for item in items {
                normalize_model_tags(item);
            }
        }
        _ => {}
    }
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
    config.agent.validate()?;
    Ok(())
}

fn finalize_config_paths(config: &mut AppConfig, workspace: &Path, data_home: &Path) {
    finalize_model_paths(&mut config.agent.profile.model, workspace);
    finalize_model_paths(&mut config.agent.rebuilder.profile.model, workspace);
    config.observability.sqlite_path =
        home_path_string(data_home, &config.observability.sqlite_path);
    for manifest in &mut config.tools.manifests {
        *manifest = workspace_path_string(workspace, manifest);
    }
}

fn finalize_model_paths(model: &mut ModelRefConfig, workspace: &Path) {
    let _ = (model, workspace);
}

fn home_path_string(data_home: &Path, value: &str) -> String {
    let path = PathBuf::from(value);
    let path = if path.is_absolute() {
        path
    } else {
        data_home.join(path)
    };
    path_template_string(&path)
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
        "data_home" => ctx.data_home.clone(),
        "workspace" | "cwd" => ctx.workspace.clone(),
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
        assert_eq!(cfg.tools.manifests, vec!["tools/**/*.yaml"]);
        assert_eq!(cfg.observability.sqlite_path, "${data_home}/data.sqlite");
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
"#,
        )
        .unwrap();
        assert_eq!(cfg.agent.system_prompt, "custom system");
        assert_eq!(cfg.agent.identity, "CustomAgent");
        assert_eq!(cfg.agent.rules, vec!["custom rule"]);
    }

    #[test]
    fn rebuilder_fields_can_be_overridden() {
        let cfg: AppConfig = serde_yaml::from_str(
            r#"
agent:
  rebuilder:
    system_prompt: rebuild system
    identity: Rebuilder
    rules:
      - rebuild rule
    context_budget_fraction: 0.25
    max_facts: 12
    target_chars: 3000
    hard_max_chars: 5000
    max_builder_turns: 4
    artifacts:
      bootstrap_working_path: artifacts/custom-bootstrap.json
    schema:
      max_goal_chars: 111
      max_progress_chars: 222
"#,
        )
        .unwrap();
        let rebuilder = &cfg.agent.rebuilder;
        assert_eq!(rebuilder.profile.system_prompt, "rebuild system");
        assert_eq!(rebuilder.profile.identity, "Rebuilder");
        assert_eq!(rebuilder.profile.rules, vec!["rebuild rule"]);
        assert_eq!(rebuilder.profile.context_budget_fraction, 0.25);
        assert_eq!(rebuilder.profile.max_facts, 12);
        assert_eq!(rebuilder.target_chars, 3000);
        assert_eq!(rebuilder.hard_max_chars, 5000);
        assert_eq!(rebuilder.max_builder_turns, 4);
        assert_eq!(
            rebuilder.artifacts.bootstrap_working_path,
            "artifacts/custom-bootstrap.json"
        );
        assert_eq!(rebuilder.schema.max_goal_chars, 111);
        assert_eq!(rebuilder.schema.max_progress_chars, 222);
    }

    #[test]
    fn bootstrap_schema_limits_must_be_positive() {
        let cfg: AppConfig = serde_yaml::from_str(
            r#"
agent:
  rebuilder:
    schema:
      max_goal_chars: 0
"#,
        )
        .unwrap();
        let err = validate_app_config(&cfg).unwrap_err().to_string();
        assert!(err.contains("agent.rebuilder.schema.max_goal_chars"));
    }

    #[test]
    fn model_config_supports_yaml_tags() {
        let cfg = load_app_config_from_text_with_context(
            r#"
agent:
  model: !Id 018f0c4e-9c2a-7b3a-8d10-1f0f1a2b3c4d
  rebuilder:
    model: !Inline
      base_url: https://example.test/v1
      key: test-key
      model_id: model-fast
      max_context_tokens: 100000
      max_completion_tokens: 2048
"#,
            test_context(),
        )
        .unwrap();
        let ModelRefConfig::Id(id) = &cfg.agent.model else {
            panic!("expected model id");
        };
        assert_eq!(id, "018f0c4e-9c2a-7b3a-8d10-1f0f1a2b3c4d");
        let ModelRefConfig::Inline(model) = &cfg.agent.rebuilder.profile.model else {
            panic!("expected inline model");
        };
        assert_eq!(model.base_url, "https://example.test/v1");
        assert_eq!(model.key, "test-key");
        assert_eq!(model.model_id, "model-fast");
    }

    #[test]
    fn model_config_supports_none_tag() {
        let cfg = load_app_config_from_text_with_context(
            r#"
agent:
  model: !None
  rebuilder:
    model: !None
"#,
            test_context(),
        )
        .unwrap();
        assert!(matches!(cfg.agent.model, ModelRefConfig::None));
        assert!(matches!(
            cfg.agent.rebuilder.profile.model,
            ModelRefConfig::None
        ));
    }

    fn test_context() -> ConfigTemplateContext {
        ConfigTemplateContext {
            data_home: PathBuf::from("D:/data"),
            workspace: PathBuf::from("D:/work"),
            config_dir: PathBuf::from("D:/work/.dolores"),
            exe_dir: PathBuf::from("D:/bin"),
            session_id: "sid123".into(),
            session_dir: PathBuf::from("D:/data/sessions/sid123"),
            private_dir: PathBuf::from("D:/data/sessions/sid123/private"),
            process_dir: PathBuf::from("D:/data/sessions/sid123/processes"),
        }
    }

    #[test]
    fn config_template_expands_runtime_variables() {
        let ctx = test_context();
        let rendered = render_config_template(
            "${data_home}|${workspace}|${cwd}|${session_id}|${session_dir}|${config_dir}|${exe_dir}|${private_dir}|${process_dir}",
            &ctx,
        )
        .unwrap();
        assert_eq!(
            rendered,
            "D:/data|D:/work|D:/work|sid123|D:/data/sessions/sid123|D:/work/.dolores|D:/bin|D:/data/sessions/sid123/private|D:/data/sessions/sid123/processes"
        );
    }

    #[cfg(windows)]
    #[test]
    fn config_templates_strip_windows_verbatim_prefix() {
        let mut ctx = test_context();
        ctx.session_dir = PathBuf::from(r"\\?\D:\data\sessions\sid123");
        let rendered = render_config_template("${session_dir}/private", &ctx).unwrap();
        assert_eq!(rendered, "D:/data/sessions/sid123/private");
    }

    #[test]
    fn contextual_load_renders_defaults_and_private_artifacts() {
        let base = ConfigTemplateContext {
            private_dir: PathBuf::from("D:/data/sessions/sid123/private"),
            ..test_context()
        };
        let config = load_app_config_from_text_with_context(
            r#"
agent:
  model: !Inline
    key: test-key
  system_prompt: "workspace is ${workspace}"
"#,
            base,
        )
        .unwrap();
        let ModelRefConfig::Inline(model) = &config.agent.model else {
            panic!("expected inline model");
        };
        assert_eq!(model.key, "test-key");
        assert_eq!(config.tools.manifests, vec!["D:/work/tools/**/*.yaml"]);
        assert_eq!(config.observability.sqlite_path, "D:/data/data.sqlite");
        assert_eq!(
            config.agent.rebuilder.artifacts.bootstrap_working_path,
            "D:/data/sessions/sid123/private/artifacts/next-agent-bootstrap.json"
        );
        assert_eq!(config.agent.system_prompt, "workspace is D:/work");
    }

    #[test]
    fn contextual_load_can_use_private_dir_in_user_yaml_single_pass() {
        let base = ConfigTemplateContext {
            private_dir: PathBuf::from("D:/data/sessions/sid123/private"),
            ..test_context()
        };
        let config = load_app_config_from_text_with_context(
            r#"
agent:
  system_prompt: "private is ${private_dir}"
  rebuilder:
    artifacts:
      bootstrap_working_path: ${private_dir}/artifacts/custom-bootstrap.json
"#,
            base,
        )
        .unwrap();
        let expected_private =
            path_template_string(&PathBuf::from("D:/data/sessions/sid123/private"));
        assert_eq!(
            config.agent.system_prompt,
            format!("private is {expected_private}")
        );
        assert_eq!(
            config.agent.rebuilder.artifacts.bootstrap_working_path,
            "D:/data/sessions/sid123/private/artifacts/custom-bootstrap.json"
        );
    }

    #[test]
    fn contextual_load_keeps_absolute_paths_absolute() {
        let base = ConfigTemplateContext {
            private_dir: PathBuf::from("D:/data/sessions/sid123/private"),
            ..test_context()
        };
        let config = load_app_config_from_text_with_context(
            r#"
agent:
  model: !Inline
    key: test-key
observability:
  sqlite_path: D:/logs/events.sqlite
tools:
  manifests:
    - D:/tools/**/*.yaml
"#,
            base,
        )
        .unwrap();
        let ModelRefConfig::Inline(model) = &config.agent.model else {
            panic!("expected inline model");
        };
        assert_eq!(model.key, "test-key");
        assert_eq!(config.observability.sqlite_path, "D:/logs/events.sqlite");
        assert_eq!(config.tools.manifests, vec!["D:/tools/**/*.yaml"]);
    }
}
