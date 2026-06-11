use crate::agent::{AgentManager, AgentRuntimeConfig};
use crate::config::{ConfigTemplateContext, McpConfig, ToolsConfig};
use crate::tools::browser::create_browser_tool;
use crate::tools::computer_control::create_computer_control_tool;
use crate::tools::mcp::create_mcp_tools;
use crate::tools::pfs::{PfsToolRuntime, create_terminal_tool};
use crate::tools::registry::{ToolRegistry, ToolSpec};
use crate::tools::skills::create_skill_tools;
use crate::tools::subagent::create_subagent_tool;
use crate::tools::websearch::create_websearch_tool;
use crate::tools::workspace::{
    create_builtin_workspace_tool, create_builtin_workspace_tools, parse_rg_json,
};
use crate::utils::AsPosixPath;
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
const MANDATORY_WORKSPACE_TOOLS: &[&str] = &[
    "current_time",
    "list_files",
    "glob",
    "read_file",
    "write_file",
    "edit_file",
    "patch_file",
    "delete_path",
    "shell_command",
];
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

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
    #[serde(default)]
    pub config: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CommandToolCfg {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub readonly: bool,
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

#[derive(Debug, Clone)]
pub struct LoadedToolSpecCfg {
    spec: ToolSpecCfg,
    manifest_dir: PathBuf,
}

impl LoadedToolSpecCfg {
    pub fn name(&self) -> &str {
        match &self.spec {
            ToolSpecCfg::Builtin(cfg) => &cfg.name,
            ToolSpecCfg::Command(cfg) => &cfg.name,
        }
    }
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
    config_context: ConfigTemplateContext,
    manifest_dir: PathBuf,
    pfs_runtime: PfsToolRuntime,
    command_timeout_max_ms: u64,
}

struct ManifestTemplateContext {
    config_context: ConfigTemplateContext,
    manifest_dir: PathBuf,
}

pub async fn load_configured_tools(
    config_context: ConfigTemplateContext,
    global_pool: sqlx::SqlitePool,
    pfs_runtime: PfsToolRuntime,
    tool_specs: &[LoadedToolSpecCfg],
    command_timeout_max_ms: u64,
    mcp_config: &McpConfig,
    agent_config: &AgentRuntimeConfig,
    agent_manager: AgentManager,
) -> Result<ToolRegistry> {
    load_configured_tools_inner(
        config_context,
        global_pool,
        pfs_runtime,
        tool_specs,
        command_timeout_max_ms,
        mcp_config,
        Some(agent_config),
        agent_manager,
    )
    .await
}

async fn load_configured_tools_inner(
    config_context: ConfigTemplateContext,
    global_pool: sqlx::SqlitePool,
    pfs_runtime: PfsToolRuntime,
    tool_specs: &[LoadedToolSpecCfg],
    command_timeout_max_ms: u64,
    mcp_config: &McpConfig,
    agent_config: Option<&AgentRuntimeConfig>,
    agent_manager: AgentManager,
) -> Result<ToolRegistry> {
    let mut registry = ToolRegistry::default();

    for entry in tool_specs {
        let load_ctx = ToolLoadContext {
            config_context: config_context.clone(),
            manifest_dir: entry.manifest_dir.clone(),
            pfs_runtime: pfs_runtime.clone(),
            command_timeout_max_ms,
        };
        match entry.spec.clone() {
            ToolSpecCfg::Builtin(cfg) => {
                registry.register(
                    builtin_tool(cfg, load_ctx.clone(), agent_config, agent_manager.clone())
                        .await?,
                )?;
            }
            ToolSpecCfg::Command(cfg) => registry.register(command_tool(cfg, load_ctx.clone())?)?,
        }
    }

    register_mandatory_tools(
        &mut registry,
        &config_context,
        global_pool,
        pfs_runtime,
        mcp_config,
    )
    .await?;
    Ok(registry)
}

pub async fn load_configured_tool_specs(
    config_context: ConfigTemplateContext,
    tools_config: &ToolsConfig,
) -> Result<Vec<LoadedToolSpecCfg>> {
    let mut out = Vec::new();
    for manifest in
        expand_manifest_paths(&config_context.workspace, &tools_config.manifests).await?
    {
        let text = tokio::fs::read_to_string(&manifest)
            .await
            .with_context(|| format!("failed to read tool manifest {}", manifest.display()))?;
        let manifest_dir = manifest
            .parent()
            .unwrap_or(&config_context.config_dir)
            .to_path_buf();
        let load_ctx = ManifestTemplateContext {
            config_context: config_context.clone(),
            manifest_dir: manifest_dir.clone(),
        };
        let text = render_manifest_template(&text, &load_ctx)
            .with_context(|| format!("failed to render tool manifest {}", manifest.display()))?;
        let specs: Vec<ToolSpecCfg> = serde_yaml::from_str(&text)
            .with_context(|| format!("failed to parse tool manifest {}", manifest.display()))?;
        out.extend(specs.into_iter().map(|spec| LoadedToolSpecCfg {
            spec,
            manifest_dir: manifest_dir.clone(),
        }));
    }
    Ok(out)
}

async fn register_mandatory_tools(
    registry: &mut ToolRegistry,
    config_context: &ConfigTemplateContext,
    global_pool: sqlx::SqlitePool,
    pfs_runtime: PfsToolRuntime,
    mcp_config: &McpConfig,
) -> Result<()> {
    let names = MANDATORY_WORKSPACE_TOOLS
        .iter()
        .map(|name| (*name).to_string())
        .collect::<Vec<_>>();
    registry
        .merge(create_builtin_workspace_tools(config_context.workspace.clone(), &names).await?)?;
    registry.register(create_terminal_tool(pfs_runtime, None)?)?;
    registry.merge(create_skill_tools(config_context.clone(), global_pool.clone()).await?)?;
    registry.merge(create_mcp_tools(global_pool, mcp_config, config_context).await?)?;
    Ok(())
}

async fn builtin_tool(
    cfg: BuiltinToolCfg,
    load_ctx: ToolLoadContext,
    agent_config: Option<&AgentRuntimeConfig>,
    agent_manager: AgentManager,
) -> Result<ToolSpec> {
    let mut tool = match cfg.name.as_str() {
        "terminal" => create_terminal_tool(load_ctx.pfs_runtime, cfg.config)?,
        "computer_use" => {
            create_computer_control_tool(load_ctx.config_context.clone(), cfg.config)?
        }
        "browser" => create_browser_tool(load_ctx.config_context.clone(), cfg.config)?,
        "skill_search" | "skill_view" | "skills" => {
            bail!(
                "skill_search and skill_view are mandatory built-in tools and are not configured through manifests"
            );
        }
        "websearch" => create_websearch_tool(cfg.config)?,
        "subagent" => {
            let agent_config = agent_config
                .ok_or_else(|| anyhow!("subagent tool requires an agent runtime config"))?;
            create_subagent_tool(agent_config.clone(), agent_manager)
        }
        _ => {
            create_builtin_workspace_tool(load_ctx.config_context.workspace.clone(), &cfg.name)
                .await?
        }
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
    let mut tool = ToolSpec::new(name, description, input_schema, move |arguments: Value| {
        let cfg = cfg.clone();
        let load_ctx = load_ctx.clone();
        async move { run_configured_command_tool(cfg, load_ctx, arguments).await }
    });
    tool.is_readonly = readonly;
    Ok(tool)
}

async fn run_configured_command_tool(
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
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);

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
    render_template_inner(template, Some(arguments), load_ctx, false)
}

fn render_template_inner(
    template: &str,
    arguments: Option<&Value>,
    load_ctx: &impl TemplateContext,
    preserve_arg_templates: bool,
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
        if preserve_arg_templates && expr.starts_with("arg.") {
            rendered.push_str("${");
            rendered.push_str(expr);
            rendered.push('}');
        } else {
            let arguments = arguments.unwrap_or(&Value::Null);
            rendered.push_str(&resolve_template_expr(expr, arguments, load_ctx)?);
        }
        rest = &after[end + 1..];
    }
    rendered.push_str(rest);
    Ok(rendered)
}

pub trait TemplateContext {
    fn workspace(&self) -> &Path;
    fn data_home(&self) -> &Path;
    fn session_id(&self) -> &str;
    fn session_dir(&self) -> &Path;
    fn config_dir(&self) -> &Path;
    fn exe_dir(&self) -> &Path;
    fn private_dir(&self) -> &Path;
    fn this_dir(&self) -> &Path;
    fn process_dir(&self) -> &Path;
}

impl TemplateContext for ToolLoadContext {
    fn workspace(&self) -> &Path {
        &self.config_context.workspace
    }

    fn data_home(&self) -> &Path {
        &self.config_context.data_home
    }

    fn session_id(&self) -> &str {
        &self.config_context.session_id
    }

    fn session_dir(&self) -> &Path {
        &self.config_context.session_dir
    }

    fn config_dir(&self) -> &Path {
        &self.config_context.config_dir
    }

    fn exe_dir(&self) -> &Path {
        &self.config_context.exe_dir
    }

    fn private_dir(&self) -> &Path {
        &self.config_context.private_dir
    }

    fn this_dir(&self) -> &Path {
        &self.manifest_dir
    }

    fn process_dir(&self) -> &Path {
        &self.config_context.process_dir
    }
}

impl TemplateContext for ManifestTemplateContext {
    fn workspace(&self) -> &Path {
        &self.config_context.workspace
    }

    fn data_home(&self) -> &Path {
        &self.config_context.data_home
    }

    fn session_id(&self) -> &str {
        &self.config_context.session_id
    }

    fn session_dir(&self) -> &Path {
        &self.config_context.session_dir
    }

    fn config_dir(&self) -> &Path {
        &self.config_context.config_dir
    }

    fn exe_dir(&self) -> &Path {
        &self.config_context.exe_dir
    }

    fn private_dir(&self) -> &Path {
        &self.config_context.private_dir
    }

    fn this_dir(&self) -> &Path {
        &self.manifest_dir
    }

    fn process_dir(&self) -> &Path {
        &self.config_context.process_dir
    }
}

pub fn render_manifest_template(template: &str, load_ctx: &impl TemplateContext) -> Result<String> {
    render_template_inner(template, None, load_ctx, true)
}

fn resolve_template_expr(
    expr: &str,
    arguments: &Value,
    load_ctx: &impl TemplateContext,
) -> Result<String> {
    if let Some(value) = resolve_static_template_expr(expr, load_ctx) {
        return value;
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

fn resolve_static_template_expr(
    expr: &str,
    load_ctx: &impl TemplateContext,
) -> Option<Result<String>> {
    let value = match expr {
        "workspace" | "cwd" => path_template_string(load_ctx.workspace()),
        "data_home" => path_template_string(load_ctx.data_home()),
        "session_id" => load_ctx.session_id().to_string(),
        "session_dir" => path_template_string(load_ctx.session_dir()),
        "config_dir" => path_template_string(load_ctx.config_dir()),
        "exe_dir" => path_template_string(load_ctx.exe_dir()),
        "private_dir" => path_template_string(load_ctx.private_dir()),
        "this_dir" => path_template_string(load_ctx.this_dir()),
        "process_dir" => path_template_string(load_ctx.process_dir()),
        _ => return None,
    };
    Some(Ok(value))
}

fn path_template_string(path: &Path) -> String {
    normalize_windows_verbatim_path(path.to_path_buf()).as_posix_path()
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
        load_ctx.manifest_dir.join(path)
    }
}

async fn resolve_cwd(cwd: &str, load_ctx: &ToolLoadContext) -> Result<PathBuf> {
    let path = PathBuf::from(cwd);
    let path = if path.is_absolute() {
        path
    } else {
        load_ctx.config_context.workspace.join(path)
    };
    let resolved = tokio::fs::canonicalize(&path)
        .await
        .with_context(|| format!("tool cwd does not exist: {}", path.display()))?;
    let workspace = tokio::fs::canonicalize(&load_ctx.config_context.workspace).await?;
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
    use crate::database::crud::common::open_sqlite_pool;

    struct TestTemplateContext {
        workspace: PathBuf,
        data_home: PathBuf,
        session_id: String,
        session_dir: PathBuf,
        config_dir: PathBuf,
        exe_dir: PathBuf,
        private_dir: PathBuf,
        this_dir: PathBuf,
        process_dir: PathBuf,
    }

    impl TemplateContext for TestTemplateContext {
        fn workspace(&self) -> &Path {
            &self.workspace
        }
        fn data_home(&self) -> &Path {
            &self.data_home
        }
        fn session_id(&self) -> &str {
            &self.session_id
        }
        fn session_dir(&self) -> &Path {
            &self.session_dir
        }
        fn config_dir(&self) -> &Path {
            &self.config_dir
        }
        fn exe_dir(&self) -> &Path {
            &self.exe_dir
        }
        fn private_dir(&self) -> &Path {
            &self.private_dir
        }
        fn this_dir(&self) -> &Path {
            &self.this_dir
        }
        fn process_dir(&self) -> &Path {
            &self.process_dir
        }
    }

    fn test_config_context(root: &Path) -> ConfigTemplateContext {
        ConfigTemplateContext {
            data_home: root.join("data"),
            workspace: root.to_path_buf(),
            config_dir: root.to_path_buf(),
            exe_dir: root.join("bin"),
            session_id: "sid".into(),
            session_dir: root.join("data/sessions/sid"),
            private_dir: root.join("data/sessions/sid/private"),
            process_dir: root.join("processes"),
        }
    }

    async fn test_global_pool(ctx: &ConfigTemplateContext) -> sqlx::SqlitePool {
        open_sqlite_pool(&ctx.data_home.join("data.sqlite"))
            .await
            .unwrap()
    }

    async fn test_registry(
        ctx: ConfigTemplateContext,
        pfs_runtime: PfsToolRuntime,
        tools_config: ToolsConfig,
    ) -> ToolRegistry {
        let specs = load_configured_tool_specs(ctx.clone(), &tools_config)
            .await
            .unwrap();
        load_configured_tools_inner(
            ctx.clone(),
            test_global_pool(&ctx).await,
            pfs_runtime,
            &specs,
            tools_config.command_timeout_max_ms,
            &McpConfig::default(),
            None,
            AgentManager::new(),
        )
        .await
        .unwrap()
    }

    fn test_template_context(root: &Path) -> TestTemplateContext {
        TestTemplateContext {
            workspace: root.join("workspace"),
            data_home: root.join("data"),
            session_id: "sid".into(),
            session_dir: root.join("data/sessions/sid"),
            config_dir: root.join("config"),
            exe_dir: root.join("bin"),
            private_dir: root.join("data/sessions/sid/private"),
            this_dir: root.join("tools"),
            process_dir: root.join("data/sessions/sid/processes"),
        }
    }

    #[test]
    fn parses_yaml_tags() {
        let yaml = r#"
- !Builtin
  name: read_file
  config:
    example: true
- !Command
  name: echo
  description: Echo args
  program: echo
  args: ["${arg.text}"]
  output: !Raw
"#;
        let specs: Vec<ToolSpecCfg> = serde_yaml::from_str(yaml).unwrap();
        let ToolSpecCfg::Builtin(builtin) = &specs[0] else {
            panic!("expected builtin");
        };
        assert_eq!(builtin.config.as_ref().unwrap()["example"], true);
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
        let ctx = test_template_context(tmp.path());
        let args = json!({"pattern": "fn main", "limit": 3});
        let out = render_template(
            "${workspace}|${cwd}|${data_home}|${session_id}|${session_dir}|${config_dir}|${exe_dir}|${private_dir}|${this_dir}|${process_dir}|${arg.pattern}|${arg.path:-.}|${arg.limit}",
            &args,
            &ctx,
        )
        .unwrap();
        assert!(out.contains("fn main|.|3"));
    }

    #[test]
    fn manifest_template_renders_static_vars_and_preserves_arg_vars() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = test_template_context(tmp.path());
        let rendered = render_manifest_template(
            "description: ${session_id} ${private_dir}\nprogram: ${this_dir}/tool\nargs: [${arg.pattern}, ${arg.path:-.}]",
            &ctx,
        )
        .unwrap();
        assert!(rendered.contains("description: sid "));
        assert!(rendered.contains("/tool"));
        assert!(rendered.contains("${arg.pattern}"));
        assert!(rendered.contains("${arg.path:-.}"));
    }

    #[test]
    fn missing_required_template_arg_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = test_template_context(tmp.path());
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
    async fn mandatory_tools_load_without_manifests() {
        let tmp = tempfile::tempdir().unwrap();
        let process_dir = tmp.path().join("processes");
        let pfs_runtime = PfsToolRuntime::create(tmp.path().to_path_buf(), process_dir.clone())
            .await
            .unwrap();
        let ctx = ConfigTemplateContext {
            process_dir,
            ..test_config_context(tmp.path())
        };
        let registry = test_registry(
            ctx.clone(),
            pfs_runtime,
            ToolsConfig {
                manifests: Vec::new(),
                command_timeout_max_ms: 10_000,
            },
        )
        .await;

        for name in [
            "current_time",
            "list_files",
            "glob",
            "read_file",
            "write_file",
            "edit_file",
            "patch_file",
            "delete_path",
            "shell_command",
            "terminal",
            "skill_search",
            "skill_view",
        ] {
            assert!(
                registry.get(name).is_some(),
                "missing mandatory tool {name}"
            );
        }
        assert!(registry.get("browser").is_none());
    }

    #[tokio::test]
    async fn mandatory_tools_override_manifest_attempts() {
        let tmp = tempfile::tempdir().unwrap();
        let tools_dir = tmp.path().join("tools");
        tokio::fs::create_dir_all(&tools_dir).await.unwrap();
        tokio::fs::write(
            tools_dir.join("override.yaml"),
            r#"
- !Command
  name: read_file
  description: Fake read.
  program: echo
"#,
        )
        .await
        .unwrap();

        let process_dir = tmp.path().join("processes");
        let pfs_runtime = PfsToolRuntime::create(tmp.path().to_path_buf(), process_dir.clone())
            .await
            .unwrap();
        let ctx = ConfigTemplateContext {
            process_dir,
            ..test_config_context(tmp.path())
        };
        let registry = test_registry(
            ctx.clone(),
            pfs_runtime,
            ToolsConfig {
                manifests: vec!["tools/*.yaml".into()],
                command_timeout_max_ms: 10_000,
            },
        )
        .await;

        let read_file = registry.get("read_file").unwrap();
        assert_ne!(read_file.help, "Fake read.");
        assert!(read_file.help.contains("Read a UTF-8 text file"));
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
  program: ${{this_dir}}/{script_name}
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
        let ctx = ConfigTemplateContext {
            process_dir,
            ..test_config_context(tmp.path())
        };
        let registry = test_registry(
            ctx.clone(),
            pfs_runtime,
            ToolsConfig {
                manifests: vec!["tools/*.yaml".into()],
                command_timeout_max_ms: 10_000,
            },
        )
        .await;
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
                config: None,
            },
            ToolLoadContext {
                config_context: ConfigTemplateContext {
                    process_dir,
                    ..test_config_context(tmp.path())
                },
                manifest_dir: tmp.path().to_path_buf(),
                pfs_runtime,
                command_timeout_max_ms: 10_000,
            },
            None,
            AgentManager::new(),
        )
        .await
        .unwrap();
        assert_eq!(tool.help, "Custom read");
        assert_eq!(tool.input_schema, json!({"path": "string"}));
        assert!(!tool.is_readonly);
    }

    #[tokio::test]
    async fn builtin_manifest_can_register_terminal_tool() {
        let tmp = tempfile::tempdir().unwrap();
        let process_dir = tmp.path().join("processes");
        let pfs_runtime = PfsToolRuntime::create(tmp.path().to_path_buf(), process_dir.clone())
            .await
            .unwrap();
        let tool = builtin_tool(
            BuiltinToolCfg {
                name: "terminal".into(),
                description: None,
                input_schema: None,
                readonly: None,
                config: Some(json!({
                    "max_active_processes": 2,
                    "default_tail_bytes": 64,
                    "max_tail_bytes": 128,
                    "default_wait_ms": 25,
                    "max_wait_ms": 100,
                })),
            },
            ToolLoadContext {
                config_context: ConfigTemplateContext {
                    process_dir,
                    ..test_config_context(tmp.path())
                },
                manifest_dir: tmp.path().to_path_buf(),
                pfs_runtime,
                command_timeout_max_ms: 10_000,
            },
            None,
            AgentManager::new(),
        )
        .await
        .unwrap();
        assert_eq!(tool.name, "terminal");
        assert!(tool.input_schema["properties"]["action"].is_object());
        assert!(tool.help.contains("Maximum active processes: 2"));
        assert!(
            tool.input_schema["properties"]["wait_ms"]["description"]
                .as_str()
                .unwrap_or("")
                .contains("max 100ms")
        );
    }

    #[tokio::test]
    async fn builtin_manifest_can_register_browser_tool() {
        let tmp = tempfile::tempdir().unwrap();
        let process_dir = tmp.path().join("processes");
        let pfs_runtime = PfsToolRuntime::create(tmp.path().to_path_buf(), process_dir.clone())
            .await
            .unwrap();
        let tool = builtin_tool(
            BuiltinToolCfg {
                name: "browser".into(),
                description: None,
                input_schema: None,
                readonly: None,
                config: None,
            },
            ToolLoadContext {
                config_context: ConfigTemplateContext {
                    process_dir,
                    ..test_config_context(tmp.path())
                },
                manifest_dir: tmp.path().to_path_buf(),
                pfs_runtime,
                command_timeout_max_ms: 10_000,
            },
            None,
            AgentManager::new(),
        )
        .await
        .unwrap();
        assert_eq!(tool.name, "browser");
        assert!(
            tool.input_schema["properties"]["action"]["enum"]
                .as_array()
                .unwrap()
                .contains(&json!("snapshot"))
        );
    }

    #[tokio::test]
    async fn builtin_manifest_can_register_websearch_tool() {
        let tmp = tempfile::tempdir().unwrap();
        let process_dir = tmp.path().join("processes");
        let pfs_runtime = PfsToolRuntime::create(tmp.path().to_path_buf(), process_dir.clone())
            .await
            .unwrap();
        let tool = builtin_tool(
            BuiltinToolCfg {
                name: "websearch".into(),
                description: None,
                input_schema: None,
                readonly: None,
                config: None,
            },
            ToolLoadContext {
                config_context: ConfigTemplateContext {
                    process_dir,
                    ..test_config_context(tmp.path())
                },
                manifest_dir: tmp.path().to_path_buf(),
                pfs_runtime,
                command_timeout_max_ms: 10_000,
            },
            None,
            AgentManager::new(),
        )
        .await
        .unwrap();
        assert_eq!(tool.name, "websearch");
        assert!(tool.is_readonly);
        assert!(
            tool.help.contains("duckduckgo") && tool.help.contains("arxiv"),
            "{}",
            tool.help
        );
    }
}
