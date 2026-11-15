use super::script_cwd::resolve_script_cwd;
use crate::{
    execution::{Interpreter, ScriptExecution, ScriptExecutor},
    installers::InstallationStore,
    storage::DataHome,
    tools::{Invocation, Tool, ToolError, ToolExecutor, ToolMetadata, ToolOutput, ToolSchema},
};
use anyhow::{Result, ensure};
use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

pub const NAME: &str = "execute_script";

pub fn make(root: &Path, data_home: &DataHome) -> Result<Tool> {
    make_with_runtimes(root, data_home, crate::runtimes::RuntimeLibrary::discover(&crate::utils::paths::current_exe_dir()?))
}
pub fn make_with_runtimes(root: &Path, data_home: &DataHome, runtimes: crate::runtimes::RuntimeLibrary) -> Result<Tool> {
    let executor = ExecuteScript {
        root: root.to_owned(),
        runtimes,
        environments: InstallationStore::new(
            data_home.db_pool().clone(),
            data_home.root().to_owned(),
            crate::utils::paths::current_exe_dir()?,
        ),
        runner: ScriptExecutor::new()?,
    };
    let schema = ToolSchema {
        name: NAME.into(),
        description: "Execute a one-shot script (one or multiple lines). Default interpreter is embedded Brush with Bash-compatible syntax on every OS; Python, Node.js and uv are bundled; Unix utilities depend on the host. Lua is embedded Lua 5.4 and needs no installed/default Lua environment: standard base/math/string/table/utf8/coroutine/io/os/package libraries are available, pure Lua modules load from cwd, and require('json') provides encode/decode/null/array. Lua os.execute uses the platform shell. Python uses bundled Python 3.13 and automatically creates/reuses workspace/.venv; dependencies belong to that workspace and can be installed with bundled uv pip install --python <workspace venv python>. JavaScript/TypeScript use bundled Node.js. Brush/Lua child commands inherit the same workspace Python and bundled Node/uv PATH when available. PowerShell requires a selected external environment. No interpreter downloads occur at runtime. TypeScript uses Node's native erasable type stripping; it does not type-check, transpile or read tsconfig. JavaScript/TypeScript run as ES modules with imports resolved from cwd. Each call has isolated state, EOF stdin, bounded output, full output artifacts, and process-tree cleanup. Use terminal for interactive or persistent programs.".into(),
        parameters: json!({
            "type": "object",
            "properties": {
                "script": {"type":"string", "description":"Script source, never shell-escaped. Native exit semantics; no implicit set -e."},
                "interpreter": {"type":"string", "enum":["brush","python","powershell","lua","javascript","typescript"], "default":"brush"},
                "cwd": {"type":"string", "description":"Working directory. Relative to workspace; explicit absolute paths allowed."},
                "timeout_ms": {"type":"integer", "minimum":1, "maximum":120000, "default":30000}
            },
            "required":["script"],
            "additionalProperties":false
        }),
        strict: None,
    };
    let mut metadata = ToolMetadata::new(schema, "base");
    metadata.emoji = "💻";
    Ok(Tool::client(metadata, executor))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    script: String,
    #[serde(default)]
    interpreter: Interpreter,
    cwd: Option<String>,
    timeout_ms: Option<u64>,
}

struct ExecuteScript {
    runtimes: crate::runtimes::RuntimeLibrary,
    root: PathBuf,
    environments: InstallationStore,
    runner: ScriptExecutor,
}

#[async_trait]
impl ToolExecutor for ExecuteScript {
    async fn execute(&self, args: Value, call: &Invocation) -> Result<ToolOutput, ToolError> {
        Ok(ToolOutput::Json(self.run(args, call).await?))
    }
}

impl ExecuteScript {
    async fn run(&self, args: Value, call: &Invocation) -> Result<Value> {
        let args: Arguments = serde_json::from_value(args)?;
        ensure!(args.script.len() <= 2 * 1024 * 1024, "Script exceeds 2 MiB");
        let timeout = args.timeout_ms.unwrap_or(30_000);
        ensure!(
            (1..=120_000).contains(&timeout),
            "timeout_ms must be between 1 and 120000"
        );
        let cwd = resolve_script_cwd(
            &self.root,
            args.cwd.as_ref().map(|value| json!(value)).as_ref(),
        )
        .await?;
        let cancel = call.stop_requested.clone().unwrap_or_default();
        let prepare = async { Ok::<_, anyhow::Error>(if args.interpreter == Interpreter::PowerShell {
            let (program, env) = self.environments.resolve_interpreter(args.interpreter, Default::default()).await?;
            let env = if self.runtimes.available() { self.runtimes.python(&self.root, env).await?.1 } else { env };
            (program, env)
        } else {
            self.runtimes.interpreter(args.interpreter, &self.root, Default::default()).await?
        }) };
        let (program, env) = tokio::select! {
            result = prepare => result?,
            _ = cancel.cancelled() => anyhow::bail!("Script cancelled during runtime preparation"),
            _ = call.scope.cancelled() => anyhow::bail!("Script scope closed during runtime preparation"),
        };
        let artifacts = call
            .private_dir
            .creat_attachments_dir(&format!("script-{}", call.invocation_id))
            .await?;
        let cancelled = async {
            tokio::select! { _ = cancel.cancelled() => {}, _ = call.scope.cancelled() => {} }
        };
        let output = self
            .runner
            .execute(
                ScriptExecution {
                    interpreter: args.interpreter,
                    source: &args.script,
                    executable: program,
                    env,
                    cwd,
                    artifacts,
                    timeout: Duration::from_millis(timeout),
                },
                cancelled,
            )
            .await?;
        Ok(serde_json::to_value(output)?)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::installers::{RuntimeKind, adopt_environment};
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    #[ignore = "requires DOLORES_RUNTIME_TEST_DIR from cargo xtask runtimes"]
    async fn bundled_runtime_executes_python_from_workspace_even_with_another_cwd() {
        let directory=tempfile::tempdir().unwrap();
        let home=DataHome::open(directory.path().join("data")).await.unwrap();
        let workspace=directory.path().join("workspace");
        std::fs::create_dir_all(workspace.join("nested")).unwrap();
        let executor=ExecuteScript {
            root:workspace.clone(),
            runtimes:crate::runtimes::RuntimeLibrary::at(std::env::var_os("DOLORES_RUNTIME_TEST_DIR").expect("Prepare runtimes first").into()),
            environments:InstallationStore::new(home.db_pool().clone(),home.root().into(),directory.path().into()),
            runner:ScriptExecutor::for_tests(),
        };
        for (language,source) in [
            ("python","import sys,os; assert sys.version_info[:2] == (3,13); print(sys.prefix); print(os.getcwd())"),
            ("brush","python -c 'import sys; print(sys.prefix)'"),
        ] {
            let call=Invocation {private_dir:crate::storage::PrivateDir::new(directory.path().join("private")),..Invocation::for_tool(NAME)};
            let output=executor.run(json!({"interpreter":language,"script":source,"cwd":"nested"}),&call).await.unwrap();
            assert_eq!(output["exit_code"],0,"{output}");
            assert!(output["stdout"]["content"].as_str().unwrap().contains(&workspace.join(".venv").to_string_lossy().to_string()),"{output}");
        }
        assert!(!workspace.join("nested/.venv").exists());
        assert!(executor.environments.defaults().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn lua_is_embedded_while_mcp_lua_commands_still_use_the_managed_default() {
        let directory = tempfile::tempdir().unwrap();
        let home = DataHome::open(directory.path().join("data")).await.unwrap();
        let store = InstallationStore::new(
            home.db_pool().clone(),
            home.root().into(),
            directory.path().into(),
        );
        let executor = ExecuteScript {
            runtimes: crate::runtimes::RuntimeLibrary::at(directory.path().join("runtimes")),
            root: directory.path().into(),
            environments: store.clone(),
            runner: ScriptExecutor::for_tests(),
        };
        let run = || {
            let call = Invocation {
                private_dir: crate::storage::PrivateDir::new(directory.path().join("private")),
                ..Invocation::for_tool(NAME)
            };
            let executor = &executor;
            async move {
                executor.run(json!({"interpreter":"lua", "script":"print(_VERSION, require('json').encode({answer=42}))"}), &call).await.unwrap()
            }
        };
        let initial = run().await;
        assert_eq!(initial["ok"], true);
        assert!(
            initial["stdout"]["content"]
                .as_str()
                .unwrap()
                .contains("Lua 5.4")
        );
        assert!(store.defaults().await.unwrap().is_empty());
        assert!(
            store
                .resolve_command("lua".into(), Default::default())
                .await
                .is_err()
        );
        let root = directory.path().join("external-lua");
        std::fs::create_dir(&root).unwrap();
        let program = root.join("lua");
        std::fs::write(&program, "#!/bin/sh\necho EXTERNAL-LUA-99\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let resource = adopt_environment(
            &store,
            RuntimeKind::Lua,
            "External Lua",
            root.to_str().unwrap(),
        )
        .await
        .unwrap();
        store
            .set_default(RuntimeKind::Lua, &resource.id)
            .await
            .unwrap();
        assert_eq!(
            store
                .resolve_command("lua".into(), Default::default())
                .await
                .unwrap()
                .0,
            program
        );
        std::fs::remove_file(program).unwrap();
        let embedded = run().await;
        assert_eq!(
            embedded["ok"], true,
            "a stale external Lua default must not prevent the embedded interpreter from running"
        );
        assert!(
            embedded["stdout"]["content"]
                .as_str()
                .unwrap()
                .contains("Lua 5.4")
        );
        assert!(
            store
                .resolve_command("lua".into(), Default::default())
                .await
                .unwrap_err()
                .to_string()
                .contains("unavailable")
        );
    }

    #[tokio::test]
    async fn default_switch_is_persisted_and_used_by_the_same_executor_and_mcp_resolver() {
        let directory = tempfile::tempdir().unwrap();
        let home = DataHome::open(directory.path().join("data")).await.unwrap();
        let store = InstallationStore::new(
            home.db_pool().clone(),
            home.root().into(),
            directory.path().to_owned(),
        );
        let executor = ExecuteScript {
            runtimes: crate::runtimes::RuntimeLibrary::at(directory.path().join("runtimes")),
            root: directory.path().to_owned(),
            environments: store.clone(),
            runner: ScriptExecutor::for_tests(),
        };
        let call = Invocation {
            private_dir: crate::storage::PrivateDir::new(directory.path().join("private")),
            ..Invocation::for_tool(NAME)
        };
        let error = executor
            .run(
                json!({"interpreter":"powershell", "script":"print('hello')"}),
                &call,
            )
            .await
            .unwrap_err();
        assert!(error.to_string().contains("default powershell"));
        for name in ["first", "second"] {
            let root = directory.path().join(name);
            std::fs::create_dir(&root).unwrap();
            let program = root.join("pwsh");
            std::fs::write(&program, format!("#!/bin/sh\nif [ \"$1\" = --version ]; then echo Python-99; else echo selected-{name}; fi\n")).unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
            let environment =
                adopt_environment(&store, RuntimeKind::PowerShell, name, &root.to_string_lossy())
                    .await
                    .unwrap();
            assert_ne!(
                store.defaults().await.unwrap().get("powershell"),
                Some(&environment.id)
            );
            store
                .set_default(RuntimeKind::PowerShell, &environment.id)
                .await
                .unwrap();
            // Fresh invocation identity/artifacts, same tool and runtime objects.
            let mut call = call.clone();
            call.invocation_id = uuid::Uuid::now_v7().to_string();
            let output = executor
                .run(
                    json!({"interpreter":"powershell", "script":"print('hello')"}),
                    &call,
                )
                .await
                .unwrap();
            assert!(
                output["stdout"]["content"]
                    .as_str()
                    .unwrap()
                    .contains(&format!("selected-{name}"))
            );
            let (mcp_program, _) = crate::installers::resolve_environment(
                home.db_pool(),
                home.root().into(),
                directory.path().to_owned(),
                "pwsh".into(),
                Default::default(),
            )
            .await
            .unwrap();
            assert_eq!(mcp_program, program);
        }
        let reopened = DataHome::open(home.root()).await.unwrap();
        let persisted = InstallationStore::new(
            reopened.db_pool().clone(),
            reopened.root().into(),
            directory.path().to_owned(),
        );
        let (program, _) = persisted
            .resolve_command("pwsh".into(), Default::default())
            .await
            .unwrap();
        assert_eq!(program, directory.path().join("second/pwsh"));
        std::fs::remove_file(program).unwrap();
        assert!(
            persisted
                .resolve_command("pwsh".into(), Default::default())
                .await
                .unwrap_err()
                .to_string()
                .contains("unavailable")
        );
    }

    #[tokio::test]
    async fn arguments_are_typed_and_reject_unknown_interpreters_and_timeout_values() {
        let directory = tempfile::tempdir().unwrap();
        let home = DataHome::open(directory.path().join("data")).await.unwrap();
        let executor = ExecuteScript {
            runtimes: crate::runtimes::RuntimeLibrary::at(directory.path().join("runtimes")),
            root: directory.path().to_owned(),
            environments: InstallationStore::new(
                home.db_pool().clone(),
                home.root().into(),
                directory.path().to_owned(),
            ),
            runner: ScriptExecutor::for_tests(),
        };
        for args in [
            json!({"script":"echo hi", "interpreter":"bash"}),
            json!({"script":"echo hi", "timeout_ms":0}),
            json!({"command":"echo hi"}),
            json!({"script":"echo hi", "timeout_ms":"10"}),
        ] {
            assert!(
                executor
                    .run(args, &Invocation::for_tool(NAME))
                    .await
                    .is_err()
            );
        }
    }
}
