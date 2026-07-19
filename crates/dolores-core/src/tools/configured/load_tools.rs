use super::{ADAPTER_STDOUT_LIMIT, CREATE_NO_WINDOW, RAW_STDERR_LIMIT, RAW_STDOUT_LIMIT};
use crate::config::ConfigTemplateContext;
use crate::database::model::{
    CommandToolCfg, InstalledTool, OutputAdapterCfg, ToolManifest, ToolRegistration,
};
use crate::tools::utils::registry::ToolSpec;
use crate::utils::AsPosixPath;
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use sqlx::SqlitePool;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::process::Command;
use tokio::time::{Duration, timeout};

pub async fn prepare_custom_tool_specs(
    pool: &SqlitePool,
    config_context: &ConfigTemplateContext,
) -> Result<Vec<InstalledTool>> {
    tokio::fs::create_dir_all(&config_context.tools_dir)
        .await
        .with_context(|| {
            format!(
                "failed to create tools directory {}",
                config_context.tools_dir.display()
            )
        })?;
    let registrations = ToolRegistration::all(pool).await?;
    let mut tools = Vec::with_capacity(registrations.len());
    for mut registration in registrations {
        let home_dir =
            registration.resolve_home_dir(&config_context.data_home, &config_context.tools_dir)?;
        let metadata = tokio::fs::symlink_metadata(&home_dir)
            .await
            .with_context(|| format!("failed to inspect tool directory {}", home_dir.display()))?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            bail!("tool home is not a real directory: {}", home_dir.display());
        }
        let manifest = ToolManifest::load(&home_dir).await?;
        if manifest.id != registration.id {
            bail!(
                "tool manifest id mismatch in {}: registration={:?}, manifest={:?}",
                home_dir.display(),
                registration.id,
                manifest.id
            );
        }
        registration.home_dir = home_dir.as_posix_path();
        tools.push(InstalledTool {
            manifest,
            registration,
        });
    }
    Ok(tools)
}

pub fn command_tool(
    cfg_ctx: ConfigTemplateContext,
    name: String,
    description: String,
    cfg: CommandToolCfg,
    home_dir: PathBuf,
) -> Result<ToolSpec> {
    if name.trim().is_empty() {
        bail!("command tool name must not be empty");
    }
    let input_schema = if cfg.input_schema.is_null() {
        json!({"type": "object", "properties": {}})
    } else {
        cfg.input_schema.clone()
    };
    let readonly = cfg.readonly;
    // Snapshot the rendering context the runner needs for each invocation.
    let mut tool = ToolSpec::new(name, description, input_schema, move |arguments: Value| {
        let cfg = cfg.clone();
        let cfg_ctx = cfg_ctx.clone();
        let home_dir = home_dir.clone();
        async move { run_configured_command_tool(cfg, &cfg_ctx, &home_dir, arguments).await }
    });
    tool.is_readonly = readonly;
    Ok(tool)
}

/// Run a single configured command tool invocation.
///
/// All `${...}` placeholders in `cfg.program`, `cfg.args`, and
/// `cfg.cwd` are resolved in two stages:
///
/// 1. Stable fields through the shared `ConfigTemplateContext`.
/// 2. The tool-specific `${home_dir}` placeholder through the explicit path.
/// 3. `${arg.foo}` placeholders through `resolve_arg_placeholders`.
async fn run_configured_command_tool(
    cfg: CommandToolCfg,
    cfg_ctx: &ConfigTemplateContext,
    home_dir: &Path,
    arguments: Value,
) -> Result<Value> {
    let program_text = render_command_template(&cfg.program, cfg_ctx, home_dir, &arguments)?;
    let args = cfg
        .args
        .iter()
        .map(|template| render_command_template(template, cfg_ctx, home_dir, &arguments))
        .collect::<Result<Vec<_>>>()?;
    let cwd = resolve_command_cwd(cfg.cwd.as_deref(), cfg_ctx, home_dir, &arguments).await?;
    let program = resolve_program_path(&program_text, home_dir);
    let raw = spawn_capture_command_output(program, &args, &cwd, cfg.timeout_ms).await?;
    adapt_output(&cfg.output, raw, &arguments)
}

/// Render a command template without adding tool-specific state to the shared
/// configuration context.
fn render_command_template(
    template: &str,
    config_context: &ConfigTemplateContext,
    home_dir: &Path,
    arguments: &Value,
) -> Result<String> {
    let rendered = config_context.render(template)?;
    let rendered = rendered.replace("${home_dir}", &home_dir.as_posix_path());
    resolve_arg_placeholders(&rendered, arguments)
}

/// Resolve `${arg.foo}` and `${arg.foo:-default}` placeholders in a
/// template whose stable and tool-specific path fields have already been
/// substituted.
///
/// Supports the `${arg.name}` and `${arg.name:-fallback}` syntax used
/// in configured tool records.
fn resolve_arg_placeholders(text: &str, arguments: &Value) -> Result<String> {
    let mut rendered = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("${arg.") {
        rendered.push_str(&rest[..start]);
        let after = &rest[start + "${".len()..];
        let name_end = after
            .find(|c| c == '}' || c == ':')
            .ok_or_else(|| anyhow!("unterminated ${{arg.*}} placeholder in {text:?}"))?;
        let name = &after[..name_end];
        let after_name = &after[name_end..];
        let (has_default, default) = if let Some(rest_after_colon) = after_name.strip_prefix(":-") {
            let end = rest_after_colon
                .find('}')
                .ok_or_else(|| anyhow!("unterminated ${{arg.*:-...}} placeholder in {text:?}"))?;
            (true, &rest_after_colon[..end])
        } else {
            after_name
                .strip_prefix('}')
                .ok_or_else(|| anyhow!("malformed ${{arg.{name}}} placeholder"))?;
            (false, "")
        };
        // Advance past the closing brace if we took the default branch.
        let consumed_prefix = "${".len() + name.len();
        let close_offset = if has_default {
            ":-".len() + default.len() + 1
        } else {
            1
        };
        let value = arguments.get(name);
        if is_empty_template_value(value) {
            if has_default {
                rendered.push_str(default);
            } else {
                bail!("missing required template argument: {name}");
            }
        } else {
            rendered.push_str(&template_value_to_string(value.unwrap()));
        }
        // Skip past the consumed slice so the outer loop continues after the
        // closing `}`. We use byte indices because `name` may include
        // underscores but no non-ASCII for the placeholders we care about.
        let after_close_start = start + consumed_prefix + close_offset;
        rest = &rest[after_close_start..];
    }
    rendered.push_str(rest);
    Ok(rendered)
}

/// Resolve the working directory a configured tool will run in. The
/// configured template defaults to `${workspace}`; relative paths are
/// joined onto the workspace. Absolute paths must remain inside either
/// the workspace or this tool's home directory.
async fn resolve_command_cwd(
    cwd_template: Option<&str>,
    config_context: &ConfigTemplateContext,
    home_dir: &Path,
    arguments: &Value,
) -> Result<PathBuf> {
    let cwd_text = cwd_template.unwrap_or("${workspace}");
    let cwd = render_command_template(cwd_text, config_context, home_dir, arguments)?;
    let cwd = PathBuf::from(cwd);
    let cwd = if cwd.is_absolute() {
        cwd
    } else {
        config_context.workspace.join(cwd)
    };
    let resolved = tokio::fs::canonicalize(&cwd)
        .await
        .with_context(|| format!("tool cwd does not exist: {}", cwd.display()))?;
    let workspace_canon = tokio::fs::canonicalize(&config_context.workspace).await?;
    if resolved.starts_with(&workspace_canon) {
        return Ok(resolved);
    }
    let tool_home_canon = tokio::fs::canonicalize(home_dir)
        .await
        .with_context(|| format!("tool home directory does not exist: {}", home_dir.display()))?;
    if !resolved.starts_with(&tool_home_canon) {
        bail!(
            "tool cwd must be inside the workspace or tool home: {}",
            resolved.display()
        );
    }
    Ok(resolved)
}

/// Run the configured program and capture the output as a raw JSON
/// `Value` for `adapt_output` to post-process.
///
/// Relative program paths are resolved against the explicit tool home
/// directory before this function is called.
async fn spawn_capture_command_output(
    program: PathBuf,
    args: &[String],
    cwd: &Path,
    timeout_ms: u64,
) -> Result<Value> {
    let mut command = Command::new(&program);
    command
        .args(args)
        .current_dir(cwd)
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
    let stdout_truncated_by_raw = stdout.len() > ADAPTER_STDOUT_LIMIT;
    Ok(json!({
        "program": program.to_string_lossy(),
        "args": args,
        "cwd": cwd.to_string_lossy(),
        "returncode": output.status.code().unwrap_or(-1),
        "stdout": truncate(&stdout, ADAPTER_STDOUT_LIMIT).0,
        "stderr": stderr,
        "stdout_truncated": stdout_truncated_by_raw,
    }))
}

/// Decide where the configured program lives. Absolute paths are kept
/// as-is; paths containing separators are joined onto the tool's home
/// directory. Plain filenames without separators fall through and
/// rely on `PATH` lookup.
fn resolve_program_path(program_text: &str, home_dir: &Path) -> PathBuf {
    let path = PathBuf::from(program_text);
    if path.is_absolute() || !has_path_separator(program_text) {
        path
    } else {
        home_dir.join(path)
    }
}

fn has_path_separator(value: &str) -> bool {
    value.contains('/') || value.contains('\\')
}

fn adapt_output(adapter: &OutputAdapterCfg, raw: Value, _arguments: &Value) -> Result<Value> {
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
        OutputAdapterCfg::JsonLines => {
            let stdout = raw.get("stdout").and_then(Value::as_str).unwrap_or("");
            let mut out = Vec::new();
            for (idx, line) in stdout.lines().enumerate() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let value = serde_json::from_str(trimmed).with_context(|| {
                    format!("command stdout line {} is not valid JSON", idx + 1)
                })?;
                out.push(value);
            }
            Ok(Value::Array(out))
        }
    }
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

fn truncate(text: &str, max_len: usize) -> (String, bool) {
    if text.len() <= max_len {
        (text.to_string(), false)
    } else {
        let mut out = text.chars().take(max_len).collect::<String>();
        out.push_str("\n... (truncated)");
        (out, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::model::{AgentKind, Table, ToolManifest, ToolRegistration, ToolSpecCfg};
    use serde_json::json;
    use std::collections::BTreeSet;

    fn raw_with_stdout(stdout: &str) -> Value {
        json!({
            "program": "fake",
            "args": [],
            "cwd": null,
            "returncode": 0,
            "stdout": stdout,
            "stderr": "",
        })
    }

    #[test]
    fn json_lines_parses_each_line_into_an_array() {
        let raw = raw_with_stdout(
            "{\"type\":\"begin\"}\n{\"type\":\"match\",\"line_number\":1}\n{\"type\":\"end\"}\n",
        );
        let out = adapt_output(&OutputAdapterCfg::JsonLines, raw, &json!({})).unwrap();
        let arr = out.as_array().expect("expected array");
        assert_eq!(arr.len(), 3);
        assert_eq!(arr[0]["type"], "begin");
        assert_eq!(arr[1]["type"], "match");
        assert_eq!(arr[1]["line_number"], 1);
        assert_eq!(arr[2]["type"], "end");
    }

    #[test]
    fn json_lines_skips_blank_and_whitespace_only_lines() {
        let raw = raw_with_stdout("1\n\n   \n2\n");
        let out = adapt_output(&OutputAdapterCfg::JsonLines, raw, &json!({})).unwrap();
        let arr = out.as_array().expect("expected array");
        assert_eq!(arr, &vec![json!(1), json!(2)]);
    }

    #[test]
    fn json_lines_returns_empty_array_for_empty_stdout() {
        let raw = raw_with_stdout("");
        let out = adapt_output(&OutputAdapterCfg::JsonLines, raw, &json!({})).unwrap();
        assert_eq!(out, json!([]));
    }

    #[test]
    fn json_lines_reports_offending_line_number_on_parse_error() {
        let raw = raw_with_stdout("{\"ok\":1}\nnot-json\n{\"ok\":2}\n");
        let err = adapt_output(&OutputAdapterCfg::JsonLines, raw, &json!({})).unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("line 2"),
            "expected line 2 in error, got: {msg}"
        );
        assert!(
            msg.contains("not valid JSON"),
            "expected 'not valid JSON' in error, got: {msg}"
        );
    }

    #[tokio::test]
    async fn database_tools_get_an_independent_home_directory() {
        let temp = tempfile::tempdir().unwrap();
        let data_home = temp.path().join("data");
        let workspace = temp.path().join("workspace");
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        ToolRegistration::create_schema(&pool).await.unwrap();
        let command = CommandToolCfg::new_unpersisted(
            true,
            1_000,
            "sample-program".into(),
            Vec::new(),
            Some("${home_dir}".into()),
            json!({"type": "object"}),
            OutputAdapterCfg::Raw,
        );
        let id = "sample";
        let registration = ToolRegistration {
            id: id.to_string(),
            home_dir: format!("${{tools_dir}}/{id}"),
            allowed_agent_kinds: BTreeSet::from([AgentKind::Main]),
        };
        registration.upsert(&pool).await.unwrap();
        let context = ConfigTemplateContext {
            exe_dir: temp.path().join("bin"),
            data_home: data_home.clone(),
            tools_dir: data_home.join("tools"),
            session_dir: temp.path().join("session"),
            workspace: workspace.clone(),
        };

        let tool_home = data_home.join("tools").join(id);
        tokio::fs::create_dir_all(&tool_home).await.unwrap();
        ToolManifest::new(
            id.to_string(),
            "sample".into(),
            "sample tool".into(),
            Vec::new(),
            ToolSpecCfg::Command(command),
        )
        .write(&tool_home)
        .await
        .unwrap();
        let loaded = prepare_custom_tool_specs(&pool, &context).await.unwrap();
        assert_eq!(loaded.len(), 1);
        let expected_home = data_home.join("tools").join(id);
        assert_eq!(
            PathBuf::from(&loaded[0].registration.home_dir),
            expected_home
        );
        assert!(Path::new(&loaded[0].registration.home_dir).is_dir());
    }

    #[tokio::test]
    async fn command_cwd_may_be_the_tool_home() {
        let temp = tempfile::tempdir().unwrap();
        let workspace = temp.path().join("workspace");
        let tools_dir = temp.path().join("data").join("tools");
        let tool_home = tools_dir.join("tool-id");
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        tokio::fs::create_dir_all(&tool_home).await.unwrap();
        let config_context = ConfigTemplateContext {
            exe_dir: temp.path().to_path_buf(),
            data_home: temp.path().join("data"),
            tools_dir,
            session_dir: temp.path().join("session"),
            workspace,
        };

        let cwd = resolve_command_cwd(Some("${home_dir}"), &config_context, &tool_home, &json!({}))
            .await
            .unwrap();
        assert_eq!(cwd, tokio::fs::canonicalize(tool_home).await.unwrap());
    }
}
