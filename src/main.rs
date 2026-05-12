use anyhow::{Context, Result};
use clap::Parser;
use dolores::agent::{
    AgentFactory, AgentRuntimeConfig, AutonomousAgent, EventHandler, RebuildBudget,
};
use dolores::config::RebootArtifactsConfig;
use dolores::config::{load_app_config_async, resolve_workspace_path};
use dolores::model::{ModelClient, ModelProfile, StreamCallback};
use dolores::storage::{EventRecord, PrivateDir, RunLog};
use dolores::tools::load_configured_tools;
use serde_json::{Value, json};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, BufReader};
use uuid::Uuid;

#[derive(Parser, Debug)]
#[command(name = "dolores", about = "Workspace agent CLI")]
struct Args {
    #[arg(short, long)]
    task: Option<String>,
    #[arg(long, default_value_t = 4096)]
    max_turns: usize,
    #[arg(short, long)]
    quiet: bool,
    #[arg(short, long)]
    workspace: Option<PathBuf>,
    #[arg(long)]
    config: Option<PathBuf>,
    #[arg(long)]
    session: Option<String>,
}

#[derive(Default)]
struct StreamState {
    assistant_line_open: bool,
    thinking_line_open: bool,
}

#[derive(Clone, Copy)]
struct CliRunState<'a> {
    run_log: &'a RunLog,
    current_session: &'a Arc<Mutex<Option<String>>>,
    session_id: &'a str,
    private_dir_id: &'a str,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_target(false)
        .compact()
        .init();

    let args = Args::parse();
    let launch_dir = std::env::current_dir()?;
    let workspace = resolve_cli_path(&launch_dir, args.workspace.as_deref());
    tokio::fs::create_dir_all(&workspace).await?;
    let workspace = tokio::fs::canonicalize(&workspace).await?;
    let config_path = resolve_config_path(&launch_dir, &workspace, args.config.as_deref()).await?;
    let config_dir = config_path.parent().unwrap_or(&launch_dir).to_path_buf();
    let exe_dir = current_exe_dir()?;
    let session_id = normalize_session_id(args.session.as_deref())?;
    let session_dir = workspace
        .join(".dolores")
        .join("sessions")
        .join(&session_id);
    tokio::fs::create_dir_all(&session_dir).await?;
    let session_dir = tokio::fs::canonicalize(&session_dir).await?;
    let mut app_config = load_app_config_async(&config_path).await?;
    let base_template = PathTemplateContext {
        workspace: workspace.clone(),
        config_dir: config_dir.clone(),
        exe_dir,
        session_id: session_id.clone(),
        session_dir,
        private_dir: None,
    };
    let key_path = resolve_workspace_path(&config_dir, &app_config.api.key_file);
    let api_key = tokio::fs::read_to_string(&key_path)
        .await
        .with_context(|| {
            format!(
                "API key file not found or unreadable at {}",
                key_path.display()
            )
        })?
        .trim()
        .to_string();
    let private_dir_path =
        resolve_templated_path(&workspace, &app_config.storage.private_dir, &base_template)?;
    tokio::fs::create_dir_all(&private_dir_path).await?;
    let private_dir_path = tokio::fs::canonicalize(&private_dir_path).await?;
    let template = base_template.with_private_dir(private_dir_path.clone());
    app_config.agent.profile.context_archive_dir = resolve_private_artifact_path(
        &app_config.agent.profile.context_archive_dir,
        &template,
        &private_dir_path,
    )?;
    app_config.agent.rebooter.profile.context_archive_dir = resolve_private_artifact_path(
        &app_config.agent.rebooter.profile.context_archive_dir,
        &template,
        &private_dir_path,
    )?;
    let sqlite_path =
        resolve_templated_path(&workspace, &app_config.observability.sqlite_path, &template)?;
    let run_log = RunLog::init(&sqlite_path).await?;

    let stream_state = Arc::new(Mutex::new(StreamState::default()));
    let stream_text = if args.quiet {
        None
    } else {
        let state = stream_state.clone();
        Some(Arc::new(move |chunk: &str| {
            if chunk.is_empty() {
                return;
            }
            let mut st = state.lock().expect("stream state poisoned");
            if st.thinking_line_open {
                println!();
                st.thinking_line_open = false;
            }
            if !st.assistant_line_open {
                print!("  Agent> ");
                let _ = io::stdout().flush();
                st.assistant_line_open = true;
            }
            print!("{chunk}");
            let _ = io::stdout().flush();
        }) as StreamCallback)
    };
    let stream_thinking = if args.quiet {
        None
    } else {
        let state = stream_state.clone();
        Some(Arc::new(move |chunk: &str| {
            if chunk.is_empty() {
                return;
            }
            let mut st = state.lock().expect("stream state poisoned");
            if st.assistant_line_open {
                println!();
                st.assistant_line_open = false;
            }
            if !st.thinking_line_open {
                print!("  Thinking: ");
                let _ = io::stdout().flush();
                st.thinking_line_open = true;
            }
            print!("{chunk}");
            let _ = io::stdout().flush();
        }) as StreamCallback)
    };

    let model = ModelClient::new(
        app_config.api.base_url.clone(),
        api_key,
        app_config.llm.model.clone(),
        app_config.llm.max_retries,
        true,
        stream_text,
        stream_thinking,
    );
    let model_profile = ModelProfile::new(
        app_config.llm.model.clone(),
        app_config.llm.max_context_tokens,
        app_config.llm.prompt_budget_reserve_tokens(),
    )?;

    let registry =
        load_configured_tools(workspace.clone(), config_dir.clone(), &app_config.tools).await?;
    let private_dir = PrivateDir::create(private_dir_path.clone()).await?;
    let reboot_artifacts = resolve_reboot_artifacts(
        &app_config.agent.rebooter.artifacts,
        &template,
        &private_dir_path,
    )?;

    let current_session: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let handler = build_event_handler(run_log.clone(), current_session.clone(), !args.quiet);

    let factory = AgentFactory::create(AgentRuntimeConfig {
        model,
        model_profile: Some(model_profile),
        tool_registry: Some(registry),
        private_dir: Some(private_dir),
        private_dir_base: None,
        private_dir_id: "main".into(),
        on_event: Some(handler),
        enable_virtual_tools: true,
        context_budget_fraction: app_config.agent.context_budget_fraction,
        context_slack_tokens: 256,
        override_max_prompt_tokens: None,
        rebuild_budget: RebuildBudget {
            max_reboot_depth_per_user_message: app_config
                .agent
                .rebooter
                .max_reboot_depth_per_user_message,
            target_chars: app_config.agent.rebooter.target_chars,
            hard_max_chars: app_config.agent.rebooter.hard_max_chars,
            max_builder_turns: app_config.agent.rebooter.max_builder_turns,
            artifacts: reboot_artifacts,
            schema: app_config.agent.rebooter.schema.clone(),
        },
        workspace_root: Some(workspace.clone()),
        app_config: Some(app_config.clone()),
        max_facts: Some(app_config.agent.max_facts),
    })
    .await?;

    let mut context = factory.create_context(
        &app_config.agent.system_prompt,
        &app_config.agent.identity,
        app_config.agent.rules.clone(),
        &app_config.agent.goal,
        &app_config.agent.output_contract,
    );
    context.set_context_archive_dir(&app_config.agent.context_archive_dir);
    let mut agent = AutonomousAgent::with_reboot_state(
        factory.clone(),
        factory.create_execution_agent(context),
        0,
        app_config.agent.context_archive_dir.clone(),
        0,
    );

    if let Some(task) = args.task.as_deref() {
        let task = task.trim();
        if task.is_empty() {
            anyhow::bail!("--task must not be empty");
        }
        run_one_task(
            &mut agent,
            CliRunState {
                run_log: &run_log,
                current_session: &current_session,
                session_id: &session_id,
                private_dir_id: factory.private_dir_id(),
            },
            task,
            args.max_turns,
            args.quiet,
        )
        .await?;
        return Ok(());
    }

    repl(
        &mut agent,
        CliRunState {
            run_log: &run_log,
            current_session: &current_session,
            session_id: &session_id,
            private_dir_id: factory.private_dir_id(),
        },
        args.max_turns,
        args.quiet,
    )
    .await
}

fn resolve_cli_path(launch_dir: &Path, value: Option<&Path>) -> PathBuf {
    let path = value.unwrap_or_else(|| Path::new("."));
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        launch_dir.join(path)
    }
}

#[derive(Clone)]
struct PathTemplateContext {
    workspace: PathBuf,
    config_dir: PathBuf,
    exe_dir: PathBuf,
    session_id: String,
    session_dir: PathBuf,
    private_dir: Option<PathBuf>,
}

impl PathTemplateContext {
    fn with_private_dir(&self, private_dir: PathBuf) -> Self {
        Self {
            workspace: self.workspace.clone(),
            config_dir: self.config_dir.clone(),
            exe_dir: self.exe_dir.clone(),
            session_id: self.session_id.clone(),
            session_dir: self.session_dir.clone(),
            private_dir: Some(private_dir),
        }
    }

    fn dolores_dir(&self) -> PathBuf {
        self.workspace.join(".dolores")
    }
}

fn normalize_session_id(value: Option<&str>) -> Result<String> {
    let id = value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| Uuid::new_v4().simple().to_string());
    if id.contains('/') || id.contains('\\') || id.contains("..") {
        anyhow::bail!("--session must be a simple id, not a path");
    }
    Ok(id)
}

fn current_exe_dir() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("failed to resolve current executable path")?;
    exe.parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| anyhow::anyhow!("failed to resolve executable directory"))
}

fn resolve_templated_path(base: &Path, value: &str, ctx: &PathTemplateContext) -> Result<PathBuf> {
    let rendered = render_path_template(value, ctx)?;
    let path = PathBuf::from(rendered);
    if path.is_absolute() {
        Ok(path)
    } else {
        Ok(base.join(path))
    }
}

fn render_path_template(value: &str, ctx: &PathTemplateContext) -> Result<String> {
    let mut rendered = String::new();
    let mut rest = value;
    while let Some(start) = rest.find("${") {
        rendered.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let end = after
            .find('}')
            .ok_or_else(|| anyhow::anyhow!("unterminated path template variable in {value:?}"))?;
        let name = &after[..end];
        rendered.push_str(&path_template_value(name, ctx)?);
        rest = &after[end + 1..];
    }
    rendered.push_str(rest);
    Ok(rendered)
}

fn path_template_value(name: &str, ctx: &PathTemplateContext) -> Result<String> {
    let path = match name {
        "workspace" | "cwd" => ctx.workspace.clone(),
        "dolores_dir" => ctx.dolores_dir(),
        "session_id" => return Ok(ctx.session_id.clone()),
        "session_dir" => ctx.session_dir.clone(),
        "config_dir" => ctx.config_dir.clone(),
        "exe_dir" => ctx.exe_dir.clone(),
        "private_dir" => ctx
            .private_dir
            .clone()
            .ok_or_else(|| anyhow::anyhow!("${{private_dir}} is not available yet"))?,
        _ => anyhow::bail!("unknown path template variable: {name}"),
    };
    Ok(path.to_string_lossy().to_string())
}

fn resolve_reboot_artifacts(
    artifacts: &RebootArtifactsConfig,
    ctx: &PathTemplateContext,
    private_dir: &Path,
) -> Result<RebootArtifactsConfig> {
    Ok(RebootArtifactsConfig {
        bootstrap_working_path: resolve_private_artifact_path(
            &artifacts.bootstrap_working_path,
            ctx,
            private_dir,
        )?,
    })
}

fn resolve_private_artifact_path(
    value: &str,
    ctx: &PathTemplateContext,
    private_dir: &Path,
) -> Result<String> {
    let rendered = render_path_template(value, ctx)?;
    let path = PathBuf::from(rendered);
    if path.is_absolute() {
        let normalized = lexical_normalize(&path);
        let private_dir = lexical_normalize(private_dir);
        if !normalized.starts_with(&private_dir) {
            anyhow::bail!(
                "private_dir artifact path must stay inside private_dir: {}",
                normalized.display()
            );
        }
        let rel = normalized.strip_prefix(&private_dir)?;
        let rel = rel.to_string_lossy().replace('\\', "/");
        if rel.is_empty() {
            anyhow::bail!("private_dir artifact path must point under private_dir");
        }
        Ok(rel)
    } else {
        Ok(path.to_string_lossy().replace('\\', "/"))
    }
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

async fn resolve_config_path(
    launch_dir: &Path,
    workspace: &Path,
    explicit_config: Option<&Path>,
) -> Result<PathBuf> {
    if let Some(config) = explicit_config {
        let path = if config.is_absolute() {
            config.to_path_buf()
        } else {
            launch_dir.join(config)
        };
        if !tokio::fs::try_exists(&path).await? {
            anyhow::bail!("config file not found at {}", path.display());
        }
        return Ok(path);
    }

    let workspace_config = workspace.join(".dolores").join("config.yaml");
    if tokio::fs::try_exists(&workspace_config).await? {
        return Ok(workspace_config);
    }

    let exe_dir = current_exe_dir()?;
    let exe_config = exe_dir.join("config.yaml");
    if tokio::fs::try_exists(&exe_config).await? {
        return Ok(exe_config);
    }

    anyhow::bail!(
        "config.yaml not found. Looked for {} and {}",
        workspace_config.display(),
        exe_config.display()
    );
}

async fn run_one_task(
    agent: &mut AutonomousAgent,
    state: CliRunState<'_>,
    task: &str,
    max_turns: usize,
    quiet: bool,
) -> Result<()> {
    if !quiet {
        println!("Agent running (non-interactive, max_turns={max_turns}).\n");
    }
    state.run_log.start_session(
        state.session_id,
        task,
        state.private_dir_id,
        agent.generation_id() as i64,
    );
    *state
        .current_session
        .lock()
        .expect("session state poisoned") = Some(state.session_id.to_string());
    state.run_log.event(EventRecord {
        session_id: state.session_id.to_string(),
        event_type: "user_message".into(),
        turn: None,
        generation_id: agent.generation_id() as i64,
        reboot_depth: 0,
        phase: "main".into(),
        payload: json!({"text": task}),
    });
    let result = agent.run(task, max_turns).await;
    match result {
        Ok(result) => {
            state.run_log.end_session(state.session_id, "completed");
            state.run_log.flush().await;
            *state
                .current_session
                .lock()
                .expect("session state poisoned") = None;
            if !result.final_answer.trim().is_empty() {
                println!("\nAgent> {}\n", result.final_answer);
            }
            Ok(())
        }
        Err(exc) => {
            state.run_log.end_session(state.session_id, "error");
            state.run_log.flush().await;
            *state
                .current_session
                .lock()
                .expect("session state poisoned") = None;
            Err(exc.into())
        }
    }
}

async fn repl(
    agent: &mut AutonomousAgent,
    state: CliRunState<'_>,
    max_turns: usize,
    quiet: bool,
) -> Result<()> {
    println!("Dolores CLI. Type Ctrl+C or an empty line to exit.");
    let mut stdin = BufReader::new(tokio::io::stdin()).lines();
    loop {
        print!("\nYou> ");
        io::stdout().flush()?;
        let Some(input) = stdin.next_line().await? else {
            break;
        };
        let input = input.trim();
        if input.is_empty() {
            break;
        }
        if let Err(exc) = run_one_task(agent, state, input, max_turns, quiet).await {
            eprintln!("Error: {exc:#}");
        }
    }
    Ok(())
}

fn build_event_handler(
    run_log: RunLog,
    current_session: Arc<Mutex<Option<String>>>,
    trace: bool,
) -> EventHandler {
    Arc::new(move |event: &str, data: Value| {
        if trace {
            trace_event(event, &data);
        }
        let session_id = current_session
            .lock()
            .expect("session state poisoned")
            .clone();
        if let Some(session_id) = session_id {
            let turn = data.get("turn").and_then(Value::as_i64);
            let generation_id = data
                .get("generation_id")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let reboot_depth = data
                .get("reboot_depth")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let phase = data
                .get("phase")
                .and_then(Value::as_str)
                .unwrap_or("main")
                .to_string();
            run_log.event(EventRecord {
                session_id,
                event_type: event.to_string(),
                turn,
                generation_id,
                reboot_depth,
                phase,
                payload: data,
            });
        }
    })
}

fn trace_event(event: &str, data: &Value) {
    match event {
        "turn_start" => println!("  [Turn {}] {}", data["turn"], "-".repeat(44)),
        "model_call" => println!(
            "  [Turn {}] Calling model ({} messages, {} tools)...",
            data["turn"], data["message_count"], data["tool_count"]
        ),
        "model_response" => {
            close_stream_line();
            println!(
                "  [Turn {}] finish_reason={} tool_calls={} usage: prompt={:?} completion={:?} total={:?}",
                data["turn"],
                data["finish_reason"].as_str().unwrap_or(""),
                data["tool_call_count"],
                data["usage_prompt_tokens"],
                data["usage_completion_tokens"],
                data["usage_total_tokens"]
            );
        }
        "tool_start" => println!(
            "  [Tool] {}({})",
            data["tool_name"].as_str().unwrap_or("?"),
            truncate(&data["arguments"].to_string(), 160)
        ),
        "tool_result" => println!(
            "  [Tool] {} -> [{}] {}",
            data["tool_name"].as_str().unwrap_or("?"),
            if data["ok"].as_bool().unwrap_or(false) {
                "OK"
            } else {
                "ERROR"
            },
            truncate(data["result"].as_str().unwrap_or(""), 200)
        ),
        "silent_tool" => println!(
            "  [Silent tool] {} -> [{}] {}",
            data["tool_name"].as_str().unwrap_or("?"),
            if data["ok"].as_bool().unwrap_or(false) {
                "OK"
            } else {
                "ERROR"
            },
            truncate(data["result"].as_str().unwrap_or(""), 120)
        ),
        "turn_end" => println!(
            "  [Turn {}] {}",
            data["turn"],
            data["stop_reason"].as_str().unwrap_or("end")
        ),
        _ => {}
    }
}

fn close_stream_line() {
    println!();
}

fn truncate(text: &str, max_len: usize) -> String {
    if text.chars().count() <= max_len {
        text.to_string()
    } else {
        let mut s = text.chars().take(max_len).collect::<String>();
        s.push_str("...");
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_defaults_to_launch_dir_and_relative_paths_resolve_from_launch_dir() {
        let launch_dir = Path::new("D:/launch");
        assert_eq!(resolve_cli_path(launch_dir, None), launch_dir.join("."));
        assert_eq!(
            resolve_cli_path(launch_dir, Some(Path::new("project"))),
            launch_dir.join("project")
        );
    }

    #[tokio::test]
    async fn config_lookup_prefers_workspace_override() {
        let tmp = tempfile::tempdir().unwrap();
        let launch = tmp.path().join("launch");
        let workspace = tmp.path().join("workspace");
        tokio::fs::create_dir_all(workspace.join(".dolores"))
            .await
            .unwrap();
        tokio::fs::write(workspace.join(".dolores/config.yaml"), "")
            .await
            .unwrap();
        let path = resolve_config_path(&launch, &workspace, None)
            .await
            .unwrap();
        assert_eq!(path, workspace.join(".dolores/config.yaml"));
    }

    #[tokio::test]
    async fn explicit_config_is_resolved_from_launch_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let launch = tmp.path().join("launch");
        tokio::fs::create_dir_all(&launch).await.unwrap();
        tokio::fs::write(launch.join("custom.yaml"), "")
            .await
            .unwrap();
        let path = resolve_config_path(&launch, tmp.path(), Some(Path::new("custom.yaml")))
            .await
            .unwrap();
        assert_eq!(path, launch.join("custom.yaml"));
    }

    #[test]
    fn path_templates_expand_runtime_directories() {
        let ctx = PathTemplateContext {
            workspace: PathBuf::from("D:/work"),
            config_dir: PathBuf::from("D:/app"),
            exe_dir: PathBuf::from("D:/bin"),
            session_id: "sid123".into(),
            session_dir: PathBuf::from("D:/work/.dolores/sessions/sid123"),
            private_dir: Some(PathBuf::from("D:/work/.dolores/private")),
        };
        assert_eq!(
            render_path_template(
                "${workspace}|${cwd}|${dolores_dir}|${session_id}|${session_dir}|${config_dir}|${exe_dir}|${private_dir}",
                &ctx
            )
            .unwrap(),
            "D:/work|D:/work|D:/work\\.dolores|sid123|D:/work/.dolores/sessions/sid123|D:/app|D:/bin|D:/work/.dolores/private"
        );
    }

    #[test]
    fn absolute_artifact_templates_are_converted_to_private_dir_relative_paths() {
        let ctx = PathTemplateContext {
            workspace: PathBuf::from("D:/work"),
            config_dir: PathBuf::from("D:/app"),
            exe_dir: PathBuf::from("D:/bin"),
            session_id: "sid123".into(),
            session_dir: PathBuf::from("D:/work/.dolores/sessions/sid123"),
            private_dir: Some(PathBuf::from("D:/work/.dolores/private")),
        };
        let rel = resolve_private_artifact_path(
            "${private_dir}/artifacts/next-agent-bootstrap.json",
            &ctx,
            Path::new("D:/work/.dolores/private"),
        )
        .unwrap();
        assert_eq!(rel, "artifacts/next-agent-bootstrap.json");
    }

    #[test]
    fn absolute_artifact_templates_must_stay_inside_private_dir() {
        let ctx = PathTemplateContext {
            workspace: PathBuf::from("D:/work"),
            config_dir: PathBuf::from("D:/app"),
            exe_dir: PathBuf::from("D:/bin"),
            session_id: "sid123".into(),
            session_dir: PathBuf::from("D:/work/.dolores/sessions/sid123"),
            private_dir: Some(PathBuf::from("D:/work/.dolores/private")),
        };
        let err = resolve_private_artifact_path(
            "${workspace}/outside.json",
            &ctx,
            Path::new("D:/work/.dolores/private"),
        )
        .unwrap_err();
        assert!(err.to_string().contains("inside private_dir"));
    }

    #[test]
    fn session_id_must_not_be_a_path() {
        assert!(normalize_session_id(Some("abc")).is_ok());
        assert!(normalize_session_id(Some("../abc")).is_err());
        assert!(normalize_session_id(Some("a/b")).is_err());
    }
}
