use crate::config::ToolsConfig;
use crate::tools::pfs::{PfsToolRuntime, create_pfs_tool};
use crate::tools::registry::{ToolRegistry, ToolSpec};
use crate::tools::workspace::{create_builtin_workspace_tool, parse_rg_json};
use anyhow::{Context, Result, anyhow, bail};
use glob::glob;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::process::Command;
use tokio::time::{Duration, timeout};

const RAW_STDOUT_LIMIT: usize = 8_000;
const RAW_STDERR_LIMIT: usize = 4_000;
const ADAPTER_STDOUT_LIMIT: usize = 2_000_000;

#[derive(Debug, Clone, Deserialize)]
pub enum ToolSpecCfg {
    Builtin(BuiltinToolCfg),
    Command(CommandToolCfg),
}

#[derive(Debug, Clone, Deserialize)]
pub struct BuiltinToolCfg {
    pub name: String,
    pub description: Option<String>,
    pub input_schema: Option<Value>,
    pub readonly: Option<bool>,
    pub silent: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CommandToolCfg {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub readonly: bool,
    #[serde(default)]
    pub silent: bool,
    #[serde(default = "default_command_timeout_ms")]
    pub timeout_ms: u64,
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    pub cwd: Option<String>,
    #[serde(default)]
    pub input_schema: Value,
    #[serde(default)]
    pub output: OutputAdapterCfg,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub enum OutputAdapterCfg {
    #[default]
    Raw,
    Json,
    RipgrepJson {
        limit_arg: Option<String>,
    },
}

#[derive(Clone)]
struct ToolLoadContext {
    workspace: PathBuf,
    config_dir: PathBuf,
    tool_dir: PathBuf,
    process_dir: PathBuf,
    pfs_runtime: PfsToolRuntime,
    command_timeout_max_ms: u64,
}

pub async fn load_configured_tools(
    workspace: PathBuf,
    config_dir: PathBuf,
    process_dir: PathBuf,
    pfs_runtime: PfsToolRuntime,
    tools_config: &ToolsConfig,
) -> Result<ToolRegistry> {
    let mut registry = ToolRegistry::default();

    for manifest in expand_manifest_paths(&workspace, &tools_config.manifests).await? {
        let text = tokio::fs::read_to_string(&manifest)
            .await
            .with_context(|| format!("failed to read tool manifest {}", manifest.display()))?;
        let specs: Vec<ToolSpecCfg> = serde_yaml::from_str(&text)
            .with_context(|| format!("failed to parse tool manifest {}", manifest.display()))?;
        let tool_dir = manifest.parent().unwrap_or(&config_dir).to_path_buf();
        let load_ctx = ToolLoadContext {
            workspace: workspace.clone(),
            config_dir: config_dir.clone(),
            tool_dir,
            process_dir: process_dir.clone(),
            pfs_runtime: pfs_runtime.clone(),
            command_timeout_max_ms: tools_config.command_timeout_max_ms,
        };
        for spec in specs {
            match spec {
                ToolSpecCfg::Builtin(cfg) => {
                    registry.register(builtin_tool(cfg, load_ctx.clone()).await?)?;
                }
                ToolSpecCfg::Command(cfg) => {
                    registry.register(command_tool(cfg, load_ctx.clone())?)?
                }
            }
        }
    }

    Ok(registry)
}

async fn builtin_tool(cfg: BuiltinToolCfg, load_ctx: ToolLoadContext) -> Result<ToolSpec> {
    let mut tool = if cfg.name == "pfs" {
        create_pfs_tool(load_ctx.pfs_runtime)
    } else {
        create_builtin_workspace_tool(load_ctx.workspace.clone(), &cfg.name).await?
    };
    if let Some(description) = cfg.description {
        tool.help = description;
    }
    if let Some(input_schema) = cfg.input_schema {
        tool.input_schema = input_schema;
    }
    if let Some(readonly) = cfg.readonly {
        tool.is_readonly = readonly;
    }
    if let Some(silent) = cfg.silent {
        tool.silent = silent;
    }
    Ok(tool)
}

fn command_tool(cfg: CommandToolCfg, load_ctx: ToolLoadContext) -> Result<ToolSpec> {
    if cfg.name.trim().is_empty() {
        bail!("command tool name must not be empty");
    }
    let name = cfg.name.clone();
    let description = cfg.description.clone();
    let input_schema = if cfg.input_schema.is_null() {
        json!({"type": "object", "properties": {}})
    } else {
        cfg.input_schema.clone()
    };
    let readonly = cfg.readonly;
    let silent = cfg.silent;
    let mut tool = ToolSpec::new(name, description, input_schema, move |arguments: Value| {
        let cfg = cfg.clone();
        let load_ctx = load_ctx.clone();
        async move { run_command_tool(cfg, load_ctx, arguments).await }
    });
    tool.is_readonly = readonly;
    tool.silent = silent;
    Ok(tool)
}

async fn run_command_tool(
    cfg: CommandToolCfg,
    load_ctx: ToolLoadContext,
    arguments: Value,
) -> Result<Value> {
    let timeout_ms = cfg.timeout_ms.min(load_ctx.command_timeout_max_ms);
    let program_text = render_template(&cfg.program, &arguments, &load_ctx)?;
    let program = resolve_program(&program_text, &load_ctx);
    let args = cfg
        .args
        .iter()
        .map(|arg| render_template(arg, &arguments, &load_ctx))
        .collect::<Result<Vec<_>>>()?;
    let cwd_text = cfg.cwd.as_deref().unwrap_or("${workspace}");
    let cwd = resolve_cwd(
        &render_template(cwd_text, &arguments, &load_ctx)?,
        &load_ctx,
    )
    .await?;

    let mut command = Command::new(&program);
    command
        .args(&args)
        .current_dir(&cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let output = match timeout(Duration::from_millis(timeout_ms), command.output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(exc)) => {
            return Ok(json!({
                "error": exc.to_string(),
                "program": program.to_string_lossy(),
                "args": args,
                "cwd": cwd.to_string_lossy(),
            }));
        }
        Err(_) => {
            return Ok(json!({
                "error": format!("Command timed out after {}s", timeout_ms / 1000),
                "program": program.to_string_lossy(),
                "args": args,
                "cwd": cwd.to_string_lossy(),
            }));
        }
    };

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    let raw = json!({
        "program": program.to_string_lossy(),
        "args": args,
        "cwd": cwd.to_string_lossy(),
        "returncode": output.status.code().unwrap_or(-1),
        "stdout": truncate(&stdout, ADAPTER_STDOUT_LIMIT).0,
        "stderr": stderr,
        "stdout_truncated": stdout.len() > ADAPTER_STDOUT_LIMIT,
    });

    adapt_output(&cfg.output, raw, &arguments)
}

fn adapt_output(adapter: &OutputAdapterCfg, raw: Value, arguments: &Value) -> Result<Value> {
    match adapter {
        OutputAdapterCfg::Raw => {
            let (stdout, stdout_truncated) = truncate(
                raw.get("stdout").and_then(Value::as_str).unwrap_or(""),
                RAW_STDOUT_LIMIT,
            );
            let (stderr, stderr_truncated) = truncate(
                raw.get("stderr").and_then(Value::as_str).unwrap_or(""),
                RAW_STDERR_LIMIT,
            );
            Ok(json!({
                "program": raw["program"],
                "args": raw["args"],
                "cwd": raw["cwd"],
                "returncode": raw["returncode"],
                "stdout": stdout,
                "stderr": stderr,
                "stdout_truncated": raw.get("stdout_truncated").and_then(Value::as_bool).unwrap_or(false) || stdout_truncated,
                "stderr_truncated": stderr_truncated,
            }))
        }
        OutputAdapterCfg::Json => {
            let stdout = raw.get("stdout").and_then(Value::as_str).unwrap_or("");
            serde_json::from_str(stdout)
                .with_context(|| "command stdout did not contain valid JSON")
        }
        OutputAdapterCfg::RipgrepJson { limit_arg } => {
            let limit = limit_arg
                .as_deref()
                .and_then(|name| arguments.get(name))
                .and_then(Value::as_u64)
                .unwrap_or(20) as usize;
            Ok(parse_rg_json(raw, limit))
        }
    }
}

pub fn render_template(
    template: &str,
    arguments: &Value,
    load_ctx: &impl TemplateContext,
) -> Result<String> {
    let mut rendered = String::new();
    let mut rest = template;
    while let Some(start) = rest.find("${") {
        rendered.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let end = after
            .find('}')
            .ok_or_else(|| anyhow!("unterminated template variable in {template:?}"))?;
        let expr = &after[..end];
        rendered.push_str(&resolve_template_expr(expr, arguments, load_ctx)?);
        rest = &after[end + 1..];
    }
    rendered.push_str(rest);
    Ok(rendered)
}

pub trait TemplateContext {
    fn workspace(&self) -> &Path;
    fn config_dir(&self) -> &Path;
    fn tool_dir(&self) -> &Path;
    fn process_dir(&self) -> &Path;
}

impl TemplateContext for ToolLoadContext {
    fn workspace(&self) -> &Path {
        &self.workspace
    }

    fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    fn tool_dir(&self) -> &Path {
        &self.tool_dir
    }

    fn process_dir(&self) -> &Path {
        &self.process_dir
    }
}

fn resolve_template_expr(
    expr: &str,
    arguments: &Value,
    load_ctx: &impl TemplateContext,
) -> Result<String> {
    match expr {
        "workspace" => return Ok(path_template_string(load_ctx.workspace())),
        "config_dir" => return Ok(path_template_string(load_ctx.config_dir())),
        "tool_dir" => return Ok(path_template_string(load_ctx.tool_dir())),
        "process_dir" => return Ok(path_template_string(load_ctx.process_dir())),
        _ => {}
    }

    let Some(arg_expr) = expr.strip_prefix("arg.") else {
        bail!("unknown template variable: {expr}");
    };
    let (name, default) = match arg_expr.split_once(":-") {
        Some((name, default)) => (name, Some(default)),
        None => (arg_expr, None),
    };
    let value = arguments.get(name);
    if is_empty_template_value(value) {
        if let Some(default) = default {
            return Ok(default.to_string());
        }
        bail!("missing required template argument: {name}");
    }
    Ok(template_value_to_string(value.unwrap()))
}

fn path_template_string(path: &Path) -> String {
    normalize_windows_verbatim_path(path.to_path_buf())
        .to_string_lossy()
        .replace('\\', "/")
        .to_string()
}

fn normalize_windows_verbatim_path(path: PathBuf) -> PathBuf {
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

fn is_empty_template_value(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.is_empty(),
        _ => false,
    }
}

fn template_value_to_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(v) => v.to_string(),
        other => serde_json::to_string(other).unwrap_or_else(|_| other.to_string()),
    }
}

async fn expand_manifest_paths(manifest_base: &Path, manifests: &[String]) -> Result<Vec<PathBuf>> {
    let manifest_base = manifest_base.to_path_buf();
    let manifests = manifests.to_vec();
    tokio::task::spawn_blocking(move || expand_manifest_paths_blocking(&manifest_base, &manifests))
        .await?
}

fn expand_manifest_paths_blocking(
    manifest_base: &Path,
    manifests: &[String],
) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for manifest in manifests {
        let pattern = manifest_base.join(manifest).to_string_lossy().to_string();
        for entry in
            glob(&pattern).with_context(|| format!("invalid tool manifest glob {manifest:?}"))?
        {
            paths.push(entry?);
        }
    }
    paths.sort();
    Ok(paths)
}

fn resolve_program(program: &str, load_ctx: &ToolLoadContext) -> PathBuf {
    let path = PathBuf::from(program);
    if path.is_absolute() || !has_path_separator(program) {
        path
    } else {
        load_ctx.tool_dir.join(path)
    }
}

async fn resolve_cwd(cwd: &str, load_ctx: &ToolLoadContext) -> Result<PathBuf> {
    let path = PathBuf::from(cwd);
    let path = if path.is_absolute() {
        path
    } else {
        load_ctx.workspace.join(path)
    };
    let resolved = tokio::fs::canonicalize(&path)
        .await
        .with_context(|| format!("tool cwd does not exist: {}", path.display()))?;
    let workspace = tokio::fs::canonicalize(&load_ctx.workspace).await?;
    if !resolved.starts_with(&workspace) {
        bail!("tool cwd escapes workspace: {}", resolved.display());
    }
    Ok(resolved)
}

fn has_path_separator(value: &str) -> bool {
    value.contains('/') || value.contains('\\')
}

fn truncate(text: &str, max_len: usize) -> (String, bool) {
    if text.len() <= max_len {
        (text.to_string(), false)
    } else {
        let mut out = text.chars().take(max_len).collect::<String>();
        out.push_str("\n... (truncated)");
        (out, true)
    }
}

fn default_command_timeout_ms() -> u64 {
    30_000
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestTemplateContext {
        workspace: PathBuf,
        config_dir: PathBuf,
        tool_dir: PathBuf,
        process_dir: PathBuf,
    }

    impl TemplateContext for TestTemplateContext {
        fn workspace(&self) -> &Path {
            &self.workspace
        }
        fn config_dir(&self) -> &Path {
            &self.config_dir
        }
        fn tool_dir(&self) -> &Path {
            &self.tool_dir
        }
        fn process_dir(&self) -> &Path {
            &self.process_dir
        }
    }

    #[test]
    fn parses_yaml_tags() {
        let yaml = r#"
- !Builtin
  name: read_file
- !Command
  name: echo
  description: Echo args
  program: echo
  args: ["${arg.text}"]
  output: !Raw
"#;
        let specs: Vec<ToolSpecCfg> = serde_yaml::from_str(yaml).unwrap();
        assert!(matches!(specs[0], ToolSpecCfg::Builtin(_)));
        assert!(matches!(specs[1], ToolSpecCfg::Command(_)));
    }

    #[test]
    fn parses_output_yaml_tags() {
        let raw: OutputAdapterCfg = serde_yaml::from_str("!Raw").unwrap();
        let json: OutputAdapterCfg = serde_yaml::from_str("!Json").unwrap();
        let rg: OutputAdapterCfg = serde_yaml::from_str("!RipgrepJson\nlimit_arg: limit").unwrap();
        assert!(matches!(raw, OutputAdapterCfg::Raw));
        assert!(matches!(json, OutputAdapterCfg::Json));
        assert!(matches!(rg, OutputAdapterCfg::RipgrepJson { .. }));
    }

    #[test]
    fn renders_template_variables() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = TestTemplateContext {
            workspace: tmp.path().join("workspace"),
            config_dir: tmp.path().join("config"),
            tool_dir: tmp.path().join("tools"),
            process_dir: tmp.path().join("processes"),
        };
        let args = json!({"pattern": "fn main", "limit": 3});
        let out = render_template(
            "${workspace}|${config_dir}|${tool_dir}|${process_dir}|${arg.pattern}|${arg.path:-.}|${arg.limit}",
            &args,
            &ctx,
        )
        .unwrap();
        assert!(out.contains("fn main|.|3"));
    }

    #[test]
    fn missing_required_template_arg_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = TestTemplateContext {
            workspace: tmp.path().into(),
            config_dir: tmp.path().into(),
            tool_dir: tmp.path().into(),
            process_dir: tmp.path().join("processes"),
        };
        let err = render_template("${arg.missing}", &json!({}), &ctx).unwrap_err();
        assert!(err.to_string().contains("missing"));
    }

    #[test]
    fn ripgrep_adapter_matches_existing_shape() {
        let raw = json!({
            "stdout": "{\"type\":\"match\",\"data\":{\"path\":{\"text\":\"src/main.rs\"},\"line_number\":7,\"lines\":{\"text\":\"fn main() {}\\n\"}}}\n",
            "stdout_truncated": false
        });
        let out = adapt_output(
            &OutputAdapterCfg::RipgrepJson {
                limit_arg: Some("limit".into()),
            },
            raw,
            &json!({"limit": 10}),
        )
        .unwrap();
        assert_eq!(out["matches"][0]["path"], "src/main.rs");
        assert_eq!(out["total"], 1);
    }

    #[tokio::test]
    async fn loads_manifest_command_tool_and_runs_it() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("workspace");
        let tools_dir = tmp.path().join("tools");
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        tokio::fs::create_dir_all(&tools_dir).await.unwrap();

        #[cfg(windows)]
        let script_name = "emit_json.cmd";
        #[cfg(not(windows))]
        let script_name = "emit_json.sh";
        let script_path = tools_dir.join(script_name);

        #[cfg(windows)]
        tokio::fs::write(
            &script_path,
            "@echo off\necho {\"ok\":true,\"text\":\"%1\"}\n",
        )
        .await
        .unwrap();
        #[cfg(not(windows))]
        {
            tokio::fs::write(
                &script_path,
                "#!/bin/sh\necho \"{\\\"ok\\\":true,\\\"text\\\":\\\"$1\\\"}\"\n",
            )
            .await
            .unwrap();
            use std::os::unix::fs::PermissionsExt;
            let mut perms = tokio::fs::metadata(&script_path)
                .await
                .unwrap()
                .permissions();
            perms.set_mode(0o755);
            tokio::fs::set_permissions(&script_path, perms)
                .await
                .unwrap();
        }

        tokio::fs::write(
            tools_dir.join("core.yaml"),
            format!(
                r#"
- !Command
  name: emit_json
  description: Emit JSON.
  program: ${{tool_dir}}/{script_name}
  cwd: ${{workspace}}
  args:
    - ${{arg.text}}
  input_schema:
    type: object
    properties:
      text:
        type: string
    required:
      - text
  output: !Json
"#
            ),
        )
        .await
        .unwrap();

        let process_dir = tmp.path().join("processes");
        let pfs_runtime = PfsToolRuntime::create(tmp.path().to_path_buf(), process_dir.clone())
            .await
            .unwrap();
        let registry = load_configured_tools(
            tmp.path().to_path_buf(),
            tmp.path().to_path_buf(),
            process_dir,
            pfs_runtime,
            &ToolsConfig {
                manifests: vec!["tools/*.yaml".into()],
                command_timeout_max_ms: 10_000,
            },
        )
        .await
        .unwrap();
        let output = registry
            .get("emit_json")
            .unwrap()
            .run(json!({"text": "hello"}))
            .await
            .unwrap();
        assert_eq!(output["ok"], true);
        assert_eq!(output["text"], "hello");
    }

    #[tokio::test]
    async fn builtin_manifest_can_override_metadata() {
        let tmp = tempfile::tempdir().unwrap();
        let process_dir = tmp.path().join("processes");
        let pfs_runtime = PfsToolRuntime::create(tmp.path().to_path_buf(), process_dir.clone())
            .await
            .unwrap();
        let tool = builtin_tool(
            BuiltinToolCfg {
                name: "read_file".into(),
                description: Some("Custom read".into()),
                input_schema: Some(json!({"path": "string"})),
                readonly: Some(false),
                silent: Some(true),
            },
            ToolLoadContext {
                workspace: tmp.path().to_path_buf(),
                config_dir: tmp.path().to_path_buf(),
                tool_dir: tmp.path().to_path_buf(),
                process_dir,
                pfs_runtime,
                command_timeout_max_ms: 10_000,
            },
        )
        .await
        .unwrap();
        assert_eq!(tool.help, "Custom read");
        assert_eq!(tool.input_schema, json!({"path": "string"}));
        assert!(!tool.is_readonly);
        assert!(tool.silent);
    }

    #[tokio::test]
    async fn builtin_manifest_can_register_pfs_tool() {
        let tmp = tempfile::tempdir().unwrap();
        let process_dir = tmp.path().join("processes");
        let pfs_runtime = PfsToolRuntime::create(tmp.path().to_path_buf(), process_dir.clone())
            .await
            .unwrap();
        let tool = builtin_tool(
            BuiltinToolCfg {
                name: "pfs".into(),
                description: None,
                input_schema: None,
                readonly: None,
                silent: None,
            },
            ToolLoadContext {
                workspace: tmp.path().to_path_buf(),
                config_dir: tmp.path().to_path_buf(),
                tool_dir: tmp.path().to_path_buf(),
                process_dir,
                pfs_runtime,
                command_timeout_max_ms: 10_000,
            },
        )
        .await
        .unwrap();
        assert_eq!(tool.name, "pfs");
        assert!(tool.input_schema["properties"]["action"].is_object());
    }
}
