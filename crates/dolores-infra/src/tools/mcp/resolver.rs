use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use crate::config::ConfigTemplateContext;
use crate::database::model::{
    CommandSubcommandCfg, InstalledMcpServer, McpServerCredential, McpServerSpec,
};
use crate::installers::InstallationStore;
use crate::utils::AsPosixPath;
use anyhow::{Context, anyhow, bail};
use http::{HeaderName, HeaderValue};
use sqlx::SqlitePool;

#[derive(Clone, Debug)]
pub struct ResolvedMcpServer {
    pub name: String,
    pub runtime: ResolvedMcpRuntime,
    pub tools_include: Vec<String>,
    pub tools_exclude: Vec<String>,
    pub request_timeout_ms: u64,
    pub connect_timeout_ms: u64,
}

#[derive(Clone, Debug)]
pub enum ResolvedMcpRuntime {
    Stdio {
        program: PathBuf,
        args: Vec<String>,
        cwd: PathBuf,
        env: BTreeMap<String, String>,
    },
    StreamableHttp {
        url: url::Url,
        headers: HashMap<HeaderName, HeaderValue>,
        bearer_token: Option<String>,
    },
    Sse {
        url: url::Url,
        headers: HashMap<HeaderName, HeaderValue>,
        bearer_token: Option<String>,
    },
    Command(ResolvedCommandServerCfg),
}

#[derive(Clone, Debug)]
pub struct ResolvedCommandServerCfg {
    pub program: PathBuf,
    pub base_args: Vec<String>,
    pub cwd: PathBuf,
    pub env: BTreeMap<String, String>,
    pub default_timeout_ms: u64,
    pub tools: Vec<CommandSubcommandCfg>,
}

pub(crate) async fn resolve_server_with_credential(
    pool: &SqlitePool,
    context: &ConfigTemplateContext,
    installed: &InstalledMcpServer,
    credential: Option<&McpServerCredential>,
) -> anyhow::Result<ResolvedMcpServer> {
    installed.manifest.validate()?;
    if installed.manifest.id != installed.registration.id {
        bail!(
            "MCP manifest id mismatch: registration={:?}, manifest={:?}",
            installed.registration.id,
            installed.manifest.id
        );
    }
    let home_dir = installed
        .registration
        .resolve_home_dir(&context.data_home, &context.mcp_servers_dir)?;
    validate_server_home(&context.mcp_servers_dir, &home_dir).await?;

    let runtime = match &installed.manifest.server {
        McpServerSpec::Stdio(cfg) => {
            let program = render_template(&cfg.program, context, &home_dir, false)?;
            let args = cfg
                .args
                .iter()
                .map(|value| render_template(value, context, &home_dir, false))
                .collect::<anyhow::Result<Vec<_>>>()?;
            let cwd = resolve_cwd(cfg.cwd.as_deref(), context, &home_dir).await?;
            let env = render_map(&cfg.env, context, &home_dir)?;
            let (program, env) = InstallationStore::new(pool.clone(),context.data_home.clone(),context.exe_dir.clone()).resolve_workspace_command(
                resolve_program_path(&program, &home_dir),
                env,
                &context.workspace,
                &crate::runtimes::RuntimeLibrary::at(context.runtime_dir.clone()),
            )
            .await?;
            ResolvedMcpRuntime::Stdio {
                program,
                args,
                cwd,
                env,
            }
        }
        McpServerSpec::StreamableHttp(cfg) | McpServerSpec::Sse(cfg) => {
            let url_text = render_template(&cfg.url, context, &home_dir, false)?;
            let url = url::Url::parse(&url_text).context("invalid HTTP MCP URL")?;
            if !matches!(url.scheme(), "http" | "https") {
                bail!("HTTP MCP URL requires an http or https scheme");
            }
            let mut headers = HashMap::new();
            for (name, value) in &cfg.headers {
                let name = name
                    .parse::<HeaderName>()
                    .with_context(|| format!("invalid MCP header name {name}"))?;
                let value = render_template(value, context, &home_dir, false)?
                    .parse::<HeaderValue>()
                    .with_context(|| format!("invalid MCP header value for {name}"))?;
                headers.insert(name, value);
            }
            let bearer_token = if let Some(id) = cfg
                .credential
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                Some(if let Some(name) = id.strip_prefix("env:") {
                    std::env::var(name).with_context(|| format!("MCP credential environment variable {name:?} is unavailable"))?
                } else if let Some(credential) = credential.filter(|c| c.id == id) {
                    credential.bearer_token.clone()
                } else {
                    McpServerCredential::find(pool, id)
                        .await?
                        .ok_or_else(|| anyhow!("MCP credential {id:?} was not found"))?
                        .bearer_token
                })
            } else {
                None
            };
            if matches!(&installed.manifest.server, McpServerSpec::Sse(_)) {
                ResolvedMcpRuntime::Sse {
                    url,
                    headers,
                    bearer_token,
                }
            } else {
                ResolvedMcpRuntime::StreamableHttp {
                    url,
                    headers,
                    bearer_token,
                }
            }
        }
        McpServerSpec::Command(cfg) => {
            let program = render_template(&cfg.program, context, &home_dir, false)?;
            let base_args = cfg
                .base_args
                .iter()
                .map(|value| render_template(value, context, &home_dir, false))
                .collect::<anyhow::Result<Vec<_>>>()?;
            let cwd = resolve_cwd(cfg.cwd.as_deref(), context, &home_dir).await?;
            let env = render_map(&cfg.env, context, &home_dir)?;
            let (program, env) = InstallationStore::new(pool.clone(),context.data_home.clone(),context.exe_dir.clone()).resolve_workspace_command(
                resolve_program_path(&program, &home_dir),
                env,
                &context.workspace,
                &crate::runtimes::RuntimeLibrary::at(context.runtime_dir.clone()),
            )
            .await?;
            let mut tools = cfg.tools.clone();
            for tool in &mut tools {
                tool.args = tool
                    .args
                    .iter()
                    .map(|value| render_template(value, context, &home_dir, true))
                    .collect::<anyhow::Result<Vec<_>>>()?;
            }
            ResolvedMcpRuntime::Command(ResolvedCommandServerCfg {
                program,
                base_args,
                cwd,
                env,
                default_timeout_ms: cfg.default_timeout_ms,
                tools,
            })
        }
    };

    Ok(ResolvedMcpServer {
        name: installed.manifest.name.clone(),
        runtime,
        tools_include: installed.registration.tools_include.clone(),
        tools_exclude: installed.registration.tools_exclude.clone(),
        request_timeout_ms: installed
            .registration
            .client
            .request_timeout_ms
            .unwrap_or(120_000),
        connect_timeout_ms: installed
            .registration
            .client
            .connect_timeout_ms
            .unwrap_or(10_000),
    })
}

fn render_map(
    values: &BTreeMap<String, String>,
    context: &ConfigTemplateContext,
    home_dir: &Path,
) -> anyhow::Result<BTreeMap<String, String>> {
    values
        .iter()
        .map(|(key, value)| {
            Ok((
                key.clone(),
                render_template(value, context, home_dir, false)?,
            ))
        })
        .collect()
}

fn render_template(
    value: &str,
    context: &ConfigTemplateContext,
    home_dir: &Path,
    allow_arguments: bool,
) -> anyhow::Result<String> {
    let rendered = context
        .render(value)?
        .replace("${home_dir}", &home_dir.as_posix_path());
    let mut rest = rendered.as_str();
    while let Some(start) = rest.find("${") {
        let placeholder = &rest[start..];
        if !allow_arguments || !placeholder.starts_with("${arg.") {
            bail!("unsupported MCP manifest placeholder in {value:?}");
        }
        let end = placeholder
            .find('}')
            .ok_or_else(|| anyhow!("unterminated argument placeholder in {value:?}"))?;
        rest = &placeholder[end + 1..];
    }
    Ok(rendered)
}

async fn resolve_cwd(
    value: Option<&str>,
    context: &ConfigTemplateContext,
    home_dir: &Path,
) -> anyhow::Result<PathBuf> {
    let rendered = render_template(value.unwrap_or("${workspace}"), context, home_dir, false)?;
    let path = PathBuf::from(rendered);
    let path = if path.is_absolute() {
        path
    } else {
        context.workspace.join(path)
    };
    let cwd = tokio::fs::canonicalize(&path)
        .await
        .with_context(|| format!("MCP server cwd does not exist: {}", path.display()))?;
    let workspace = tokio::fs::canonicalize(&context.workspace).await?;
    let home = tokio::fs::canonicalize(home_dir).await?;
    if !cwd.starts_with(&workspace) && !cwd.starts_with(&home) {
        bail!(
            "MCP server cwd must be inside the workspace or server home: {}",
            cwd.display()
        );
    }
    Ok(cwd)
}

fn resolve_program_path(value: &str, home_dir: &Path) -> PathBuf {
    let path = PathBuf::from(value);
    if path.is_absolute() || (!value.contains('/') && !value.contains('\\')) {
        path
    } else {
        home_dir.join(path)
    }
}

async fn validate_server_home(root: &Path, home: &Path) -> anyhow::Result<()> {
    let root_meta = tokio::fs::symlink_metadata(root).await?;
    let home_meta = tokio::fs::symlink_metadata(home)
        .await
        .with_context(|| format!("failed to inspect MCP server home {}", home.display()))?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        bail!(
            "MCP servers root must be a real directory: {}",
            root.display()
        );
    }
    if home_meta.file_type().is_symlink() || !home_meta.is_dir() {
        bail!(
            "MCP server home must be a real directory: {}",
            home.display()
        );
    }
    let canonical_root = tokio::fs::canonicalize(root).await?;
    let canonical_home = tokio::fs::canonicalize(home).await?;
    if canonical_home == canonical_root || !canonical_home.starts_with(canonical_root) {
        bail!(
            "MCP server home is outside the managed root: {}",
            canonical_home.display()
        );
    }
    Ok(())
}
