use super::*;
use std::{path::PathBuf, time::Duration};
mod lua;

#[test]
fn worker_entry() {
    if std::env::var_os("DOLORES_SCRIPT_REQUEST").is_none() {
        return;
    }
    let code = match worker::run_from_env() {
        Ok(code) => code,
        Err(error) => {
            eprintln!("{error:#}");
            1
        }
    };
    std::process::exit(code);
}

async fn execute(source: &str) -> (tempfile::TempDir, ScriptResult) {
    let dir = tempfile::tempdir().unwrap();
    let artifacts = dir.path().join("artifacts");
    std::fs::create_dir(&artifacts).unwrap();
    let output = ScriptExecutor::for_tests()
        .execute(
            ScriptExecution {
                interpreter: Interpreter::Brush,
                source,
                executable: PathBuf::from("brush"),
                env: Default::default(),
                cwd: dir.path().to_owned(),
                artifacts,
                timeout: Duration::from_secs(10),
            },
            std::future::pending(),
        )
        .await
        .unwrap();
    (dir, output)
}

#[tokio::test]
async fn multiline_brush_has_native_exit_semantics_unicode_and_no_state_leak() {
    let (_, first) =
        execute("n=0\nfor x in 1 2 3; do n=$((n+x)); done\nfalse\nprintf '中文:%s\\n' \"$n\"")
            .await;
    assert!(first.output.ok, "{:?}", first.output);
    assert!(first.output.stdout.content.contains("中文:6"));
    let (_, second) =
        execute("printf 'state:%s' \"${n-unset}\"; printf 'error-output' >&2; exit 7").await;
    assert_eq!(second.output.exit_code, Some(7));
    assert!(!second.output.ok);
    assert!(second.output.stdout.content.contains("state:unset"));
    assert!(second.output.stderr.content.contains("error-output"));
}

#[tokio::test]
async fn large_outputs_are_bounded_and_full_artifacts_are_retained() {
    let (_directory, result) =
        execute("for ((i=0; i<10000; i++)); do printf '中文abcdefgh'; done").await;
    assert!(result.output.ok);
    let stdout = result.output.stdout;
    assert!(stdout.total_bytes >= 140000);
    assert!(stdout.truncated);
    assert!(stdout.content.len() < 9000);
    let bytes = tokio::fs::read(stdout.path.unwrap()).await.unwrap();
    assert_eq!(bytes.len() as u64, stdout.total_bytes);
}

#[tokio::test]
async fn cancelling_brush_stops_the_worker() {
    let directory = tempfile::tempdir().unwrap();
    let cancel = tokio_util::sync::CancellationToken::new();
    let trigger = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        trigger.cancel();
    });
    let started = std::time::Instant::now();
    let output = ScriptExecutor::for_tests()
        .execute(
            ScriptExecution {
                interpreter: Interpreter::Brush,
                source: "while :; do :; done",
                executable: "brush".into(),
                env: Default::default(),
                cwd: directory.path().to_owned(),
                artifacts: directory.path().to_owned(),
                timeout: Duration::from_secs(10),
            },
            cancel.cancelled(),
        )
        .await
        .unwrap();
    assert!(output.cancelled);
    assert!(!output.output.ok);
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[cfg(unix)]
#[tokio::test]
async fn timeout_kills_descendants_that_ignore_term_and_hold_output_pipes() {
    let directory = tempfile::tempdir().unwrap();
    let started = std::time::Instant::now();
    let output = ScriptExecutor::for_tests()
        .execute(
            ScriptExecution {
                interpreter: Interpreter::Brush,
                source: "sh -c 'trap \"\" TERM; echo descendant-ready; sleep 60' & wait",
                executable: "brush".into(),
                env: Default::default(),
                cwd: directory.path().to_owned(),
                artifacts: directory.path().to_owned(),
                timeout: Duration::from_millis(800),
            },
            std::future::pending(),
        )
        .await
        .unwrap();
    assert!(output.output.stdout.content.contains("descendant-ready"));
    assert!(output.output.timed_out);
    assert!(!output.output.ok);
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[cfg(unix)]
#[tokio::test]
async fn python_imports_from_cwd_with_a_private_script_and_unicode_paths() {
    let python = std::env::var_os("DOLORES_RUNTIME_TEST_DIR")
        .map(|root|crate::runtimes::RuntimeLibrary::at(root.into()).command("python").unwrap())
        .unwrap_or_else(||PathBuf::from("/usr/bin/python3"));
    assert!(
        python.is_file(),
        "Python integration tests require /usr/bin/python3"
    );
    let directory = tempfile::tempdir().unwrap();
    let cwd = directory.path().join("工作 目录");
    let artifacts = directory.path().join("private artifacts");
    std::fs::create_dir(&cwd).unwrap();
    std::fs::create_dir(&artifacts).unwrap();
    std::fs::write(cwd.join("local_module.py"), "value = '来自工作目录'\n").unwrap();
    let output = ScriptExecutor::for_tests()
        .execute(ScriptExecution { interpreter: Interpreter::Python, source: "import local_module,sys\nprint(local_module.value)\nprint(sys.stdin.read())", executable: python, env: std::collections::BTreeMap::from([("PYTHONDONTWRITEBYTECODE".into(), "1".into())]), cwd, artifacts, timeout: Duration::from_secs(10) }, std::future::pending())
        .await
        .unwrap();
    assert!(output.output.ok, "{:?}", output);
    assert!(output.output.stdout.content.contains("来自工作目录"));
}

#[cfg(unix)]
#[tokio::test]
async fn javascript_and_typescript_resolve_modules_from_cwd() {
    let node = std::env::var_os("DOLORES_RUNTIME_TEST_DIR")
        .map(|root|crate::runtimes::RuntimeLibrary::at(root.into()).command("node").unwrap())
        .unwrap_or_else(||PathBuf::from("/usr/bin/node"));
    assert!(
        node.is_file(),
        "JavaScript integration tests require /usr/bin/node"
    );
    let directory = tempfile::tempdir().unwrap();
    let cwd = directory.path().join("工作 modules");
    std::fs::create_dir(&cwd).unwrap();
    std::fs::write(
        cwd.join("module.mjs"),
        "export const message = '本地模块';\n",
    )
    .unwrap();
    for (interpreter, source) in [
        (
            Interpreter::JavaScript,
            "import {message} from './module.mjs'; console.log(message); console.log(await Promise.resolve(42));",
        ),
        (
            Interpreter::TypeScript,
            "import {message} from './module.mjs'; const n: number = 42; console.log(message); console.log(n);",
        ),
    ] {
        let artifacts = directory.path().join(interpreter.command()).join(
            if interpreter == Interpreter::JavaScript {
                "js"
            } else {
                "ts"
            },
        );
        std::fs::create_dir_all(&artifacts).unwrap();
        let output = ScriptExecutor::for_tests()
            .execute(
                ScriptExecution {
                    interpreter,
                    source,
                    executable: node.clone(),
                    env: Default::default(),
                    cwd: cwd.clone(),
                    artifacts,
                    timeout: Duration::from_secs(10),
                },
                std::future::pending(),
            )
            .await
            .unwrap();
        assert!(output.output.ok, "{:?}", output);
        assert!(output.output.stdout.content.contains("本地模块"));
        assert!(output.output.stdout.content.contains("42"));
    }
}
