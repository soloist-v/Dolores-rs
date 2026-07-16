use super::{
    ADAPTER_STDOUT_LIMIT, BuiltinToolCfg, CREATE_NO_WINDOW, CommandToolCfg, LoadToolContext,
    LoadedToolSpecCfg, OutputAdapterCfg, RAW_STDERR_LIMIT, RAW_STDOUT_LIMIT, ToolSpecCfg,
};
use crate::config::ConfigTemplateContext;
use crate::tools::computer_control;
use crate::tools::conversation;
use crate::tools::pfs;
use crate::tools::subagent;
use crate::tools::utils::registry::{ToolRegistry, ToolSpec};
use crate::tools::websearch;
use anyhow::{Context, Result, anyhow, bail};
use glob::glob;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use template_render::TemplateRender;
use tokio::process::Command;
use tokio::time::{Duration, timeout};

/// Module-private template context used by `run_configured_command_tool`
/// to render `${...}` placeholders inside a configured command's
/// `program`, `args`, and `cwd`.
///
/// The fields mirror the static portion of `ConfigTemplateContext` —
/// whatever the macro needs to substitute at command-invocation time.
/// `TemplateRender::render` handles the substitution; `${arg.foo}`
/// placeholders are not known to this struct and so they fall through
/// unchanged, ready for `resolve_arg_placeholders` to expand with the
/// runtime `arguments` map.
#[derive(TemplateRender)]
struct CommandRenderCtx<'ctx> {
    workspace: &'ctx Path,
    data_home: &'ctx Path,
    #[template(as_display)]
    session_id: &'ctx str,
    session_dir: &'ctx Path,
    exe_dir: &'ctx Path,
    private_dir: &'ctx Path,
    this_dir: &'ctx Path,
}
//
// pub async fn load_configured_tools<'a>(
//     ctx: &LoadToolContext<'a>,
//     tool_specs: &[LoadedToolSpecCfg],
// ) -> Result<ToolRegistry> {
//     let mut registry = ToolRegistry::default();
//     for entry in tool_specs {
//         match entry.spec.clone() {
//             ToolSpecCfg::Builtin(cfg) => {
//                 registry.register(builtin_tool(ctx, cfg).await?)?;
//             }
//             ToolSpecCfg::Command(cfg) => registry.register(command_tool(ctx, cfg)?)?,
//         }
//     }
//     Ok(registry)
// }

pub async fn load_configured_tool_specs(
    mut config_context: ConfigTemplateContext,
    tools_dir: &[&str],
) -> Result<Vec<LoadedToolSpecCfg>> {
    // Phase 1: render each entry as a template and expand it to a set of
    // manifest paths. Plain paths become a directory listing of *.yaml/*
    // .yml; anything containing a glob metacharacter goes through the
    // `glob` crate. Empty / blank entries are skipped silently.
    let manifests = collect_tool_manifests(tools_dir, &config_context).await?;

    // Phase 2: load each manifest, render its body, and parse as YAML.
    let mut out = Vec::new();
    for manifest in manifests {
        if !manifest.exists() {
            tracing::warn!(
                "tool manifest {} does not exist, skipping",
                manifest.display()
            );
            continue;
        }
        let text = tokio::fs::read_to_string(&manifest)
            .await
            .with_context(|| format!("failed to read tool manifest {}", manifest.display()))?;
        let manifest_dir = match manifest.parent() {
            None => continue,
            Some(d) => d.to_path_buf(),
        };
        // Make `${this_dir}` resolve to the manifest's directory during
        // body rendering.
        config_context.this_dir = manifest_dir.clone();
        let text = config_context.render(&text)?;
        let specs: Vec<ToolSpecCfg> = serde_yaml::from_str(&text)
            .with_context(|| format!("failed to parse tool manifest {}", manifest.display()))?;
        out.extend(specs.into_iter().map(|spec| LoadedToolSpecCfg {
            spec,
            manifest_dir: manifest_dir.clone(),
        }));
    }
    Ok(out)
}

/// Render every entry in `tools_dir` through the template context and
/// expand it to a list of manifest file paths. Paths are sorted and
/// duplicates (after normalization) are removed with a warning.
async fn collect_tool_manifests(
    tools_dir: &[&str],
    config_context: &ConfigTemplateContext,
) -> Result<Vec<PathBuf>> {
    let mut all = Vec::new();
    for &raw in tools_dir {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let rendered = config_context
            .render(trimmed)
            .with_context(|| format!("failed to render tool manifest pattern {raw:?}"))?;
        let trimmed_rendered = rendered.trim();
        if trimmed_rendered.is_empty() {
            continue;
        }
        let expanded = expand_pattern(trimmed_rendered).await?;
        all.extend(expanded);
    }

    // Normalize, sort, and dedup. On duplicates we warn so the user can
    // see when two patterns accidentally overlap.
    let mut normalized: Vec<(PathBuf, PathBuf)> = all
        .into_iter()
        .map(|p| (p.clone(), normalize_for_dedup(&p)))
        .collect();
    normalized.sort_by(|a, b| a.1.cmp(&b.1));

    let mut deduped: Vec<PathBuf> = Vec::with_capacity(normalized.len());
    let mut last_key: Option<PathBuf> = None;
    for (path, key) in normalized {
        if last_key.as_ref() == Some(&key) {
            tracing::warn!(
                "duplicate tool manifest {} (later occurrence ignored)",
                path.display()
            );
            continue;
        }
        last_key = Some(key);
        deduped.push(path);
    }
    Ok(deduped)
}

/// Expand a single rendered pattern. If it contains a glob metacharacter
/// (`*`, `?`, `[`), use the `glob` crate; otherwise treat it as a
/// directory and list `*.yaml` / `*.yml` files inside.
async fn expand_pattern(pattern: &str) -> Result<Vec<PathBuf>> {
    if pattern.contains(['*', '?', '[']) {
        let entries =
            glob(pattern).with_context(|| format!("invalid tool manifest glob {pattern:?}"))?;
        let mut out = Vec::new();
        for entry in entries {
            out.push(entry?);
        }
        Ok(out)
    } else {
        let dir = Path::new(pattern);
        list_yaml_files(dir).await
    }
}

/// Recursively list `*.yaml` / `*.yml` files under `dir`. Returns an
/// empty Vec if the directory doesn't exist (callers log + skip).
async fn list_yaml_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let mut rd = match tokio::fs::read_dir(&current).await {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                return Err(e).with_context(|| {
                    format!("failed to read tools directory {}", current.display())
                });
            }
        };
        while let Some(entry) = rd.next_entry().await? {
            let path = entry.path();
            let ft = match entry.file_type().await {
                Ok(ft) => ft,
                Err(e) => {
                    return Err(e).with_context(|| format!("failed to stat {}", path.display()));
                }
            };
            if ft.is_dir() {
                stack.push(path);
            } else if ft.is_file() && is_yaml(&path) {
                out.push(path);
            }
        }
    }
    out.sort();
    Ok(out)
}

fn is_yaml(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|s| s.to_str()),
        Some("yaml") | Some("yml")
    )
}

/// Cheap canonicalization for dedup: lowercase on Windows is the only
/// platform-specific quirk worth caring about. We deliberately avoid
/// `tokio::fs::canonicalize` because it follows symlinks (which would
/// mask intentional duplicates) and errors out on missing files.
fn normalize_for_dedup(path: &Path) -> PathBuf {
    let mut s = path.to_string_lossy().into_owned();
    #[cfg(windows)]
    {
        s = s.replace('\\', "/");
    }
    let mut p = PathBuf::from(s);
    if p.starts_with("./") {
        p = p.strip_prefix("./").unwrap_or(&p).to_path_buf();
    }
    p
}

// async fn builtin_tool<'a>(ctx: &LoadToolContext<'a>, cfg: BuiltinToolCfg) -> Result<ToolSpec> {
//     let tool = match cfg.name.as_str() {
//         pfs::NAME => pfs::create_terminal_tool(ctx.pfs_runtime.clone(), cfg.config)?,
//         computer_control::NAME => computer_control::create_computer_control_tool()?,
//         websearch::NAME => websearch::create_websearch_tool(cfg.config)?,
//         subagent::NAME => subagent::create_subagent_tool(ctx),
//         conversation::search::NAME => {
//             conversation::search::make(ctx.parent_sess_store.conversation_pool().clone())
//         }
//         _ => bail!("unknown builtin tool: {}", cfg.name),
//     };
//     Ok(tool)
// }

pub fn command_tool(cfg_ctx: ConfigTemplateContext, cfg: CommandToolCfg) -> Result<ToolSpec> {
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
    // Snapshot the rendering context the runner needs. We borrow from
    // `cfg_ctx` rather than cloning the whole struct, so the closure
    // doesn't drag in `LoadToolContext` fields it doesn't read.
    let mut tool = ToolSpec::new(name, description, input_schema, move |arguments: Value| {
        let cfg = cfg.clone();
        let cfg_ctx = cfg_ctx.clone();
        async move { run_configured_command_tool(cfg, &cfg_ctx, arguments).await }
    });
    tool.is_readonly = readonly;
    Ok(tool)
}

/// Run a single configured command tool invocation.
///
/// All `${...}` placeholders in `cfg.program`, `cfg.args`, and
/// `cfg.cwd` are resolved in two stages:
///
/// 1. Static fields (`workspace`, `exe_dir`, `${arg.foo}` left alone)
///    through `CommandRenderCtx` (a `TemplateRender`-derived view).
/// 2. `${arg.foo}` placeholders through `resolve_arg_placeholders`.
///
/// The `&ConfigTemplateContext` borrow is preferred over cloning — it's
/// a wide struct with seven owned paths.
async fn run_configured_command_tool(
    cfg: CommandToolCfg,
    cfg_ctx: &ConfigTemplateContext,
    arguments: Value,
) -> Result<Value> {
    let render_ctx = CommandRenderCtx {
        workspace: &cfg_ctx.workspace,
        data_home: &cfg_ctx.data_home,
        session_id: &cfg_ctx.session_id,
        session_dir: &cfg_ctx.session_dir,
        exe_dir: &cfg_ctx.exe_dir,
        private_dir: &cfg_ctx.private_dir,
        this_dir: &cfg_ctx.this_dir,
    };
    let program_text = resolve_arg_placeholders(&render_ctx.render(&cfg.program)?, &arguments)?;
    let args = cfg
        .args
        .iter()
        .map(|t| resolve_arg_placeholders(&render_ctx.render(t)?, &arguments))
        .collect::<Result<Vec<_>>>()?;
    let cwd = resolve_command_cwd(cfg.cwd.as_deref(), &render_ctx, &arguments).await?;
    let raw = spawn_capture_command_output(
        &program_text,
        &args,
        &cwd,
        cfg.timeout_ms,
        &cfg_ctx.this_dir,
    )
    .await?;
    adapt_output(&cfg.output, raw, &arguments)
}

/// Resolve `${arg.foo}` and `${arg.foo:-default}` placeholders in a
/// template that has already been through `CommandRenderCtx::render`
/// (so all non-`arg` fields are already substituted, and any `${arg.*}`
/// token has been preserved verbatim).
///
/// Supports the `${arg.name}` and `${arg.name:-fallback}` syntax used
/// in configured tool manifests.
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
/// joined onto the workspace and then canonicalized with a workspace-
/// escape check.
async fn resolve_command_cwd(
    cwd_template: Option<&str>,
    render_ctx: &CommandRenderCtx<'_>,
    arguments: &Value,
) -> Result<PathBuf> {
    let cwd_text = cwd_template.unwrap_or("${workspace}");
    let cwd = resolve_arg_placeholders(&render_ctx.render(cwd_text)?, arguments)?;
    let cwd = PathBuf::from(cwd);
    let cwd = if cwd.is_absolute() {
        cwd
    } else {
        render_ctx.workspace.join(cwd)
    };
    let resolved = tokio::fs::canonicalize(&cwd)
        .await
        .with_context(|| format!("tool cwd does not exist: {}", cwd.display()))?;
    let workspace_canon = tokio::fs::canonicalize(render_ctx.workspace).await?;
    if !resolved.starts_with(&workspace_canon) {
        bail!("tool cwd escapes workspace: {}", resolved.display());
    }
    Ok(resolved)
}

/// Run the configured program and capture the output as a raw JSON
/// `Value` for `adapt_output` to post-process.
///
/// Relative `program_text` paths are joined onto `this_dir` (the
/// manifest's directory), so a manifest in `$exe_dir/tools/foo.yaml`
/// can reference `./hello` and find `$exe_dir/tools/hello`.
async fn spawn_capture_command_output(
    program_text: &str,
    args: &[String],
    cwd: &Path,
    timeout_ms: u64,
    this_dir: &Path,
) -> Result<Value> {
    let program = resolve_program_path(program_text, this_dir);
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
/// as-is; relative paths are joined onto `this_dir` (the manifest's
/// directory). Plain filenames without separators fall through and
/// rely on `PATH` lookup.
fn resolve_program_path(program_text: &str, this_dir: &Path) -> PathBuf {
    let path = PathBuf::from(program_text);
    if path.is_absolute() || !has_path_separator(program_text) {
        path
    } else {
        this_dir.join(path)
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
    use serde_json::json;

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
}
