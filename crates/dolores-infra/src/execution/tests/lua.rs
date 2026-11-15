use super::*;

async fn execute_lua(source: &str) -> (tempfile::TempDir, ScriptResult) {
    let directory = tempfile::tempdir().unwrap();
    let result = ScriptExecutor::for_tests()
        .execute(
            ScriptExecution {
                interpreter: Interpreter::Lua,
                source,
                executable: "no-external-lua-program".into(),
                env: Default::default(),
                cwd: directory.path().into(),
                artifacts: directory.path().into(),
                timeout: Duration::from_secs(10),
            },
            std::future::pending(),
        )
        .await
        .unwrap();
    (directory, result)
}

#[tokio::test]
async fn embedded_lua_loads_standard_libraries_json_and_modules_from_the_working_directory() {
    let directory = tempfile::tempdir().unwrap();
    let cwd = directory.path().join("工作 Lua modules");
    std::fs::create_dir_all(cwd.join("nested")).unwrap();
    std::fs::write(
        cwd.join("local_module.lua"),
        "return {message = '来自工作目录'}",
    )
    .unwrap();
    std::fs::write(cwd.join("nested/init.lua"), "return 42").unwrap();
    let artifacts = directory.path().join("private artifacts");
    std::fs::create_dir(&artifacts).unwrap();
    let script = "\u{feff}#!/usr/bin/env lua\n".to_owned()
        + r#"
        assert(_VERSION == 'Lua 5.4')
        assert(math.sqrt(81) == 9 and string.upper('hello') == 'HELLO')
        assert(utf8.len('中文') == 2)
        local values = {3, 1, 2}; table.sort(values)
        assert(table.concat(values, ',') == '1,2,3')
        assert(coroutine.wrap(function() return 'coroutine-ok' end)() == 'coroutine-ok')
        assert(type(os.date('*t').year) == 'number')
        assert(require('nested') == 42)
        assert(io.read('*a') == '')
        local file = assert(io.open('written.txt', 'w'))
        file:write('Lua 文件'); file:close()
        assert(arg[0]:match('script%.lua$') and arg[1] == nil)
        local json = require('json')
        local decoded = json.decode('{"items":[],"value":null,"message":"中文"}')
        assert(decoded.value == json.null and decoded.message == '中文')
        assert(json.encode(decoded.items) == '[]')
        assert(json.encode(json.array()) == '[]' and json.encode({}) == '{}')
        local roundtrip = json.decode(json.encode(json.decode('{"items":[],"object":{}}')))
        assert(json.encode(roundtrip.items) == '[]' and json.encode(roundtrip.object) == '{}')
        assert(json.encode(json.array({1, 2})) == '[1,2]')
        assert(not pcall(json.decode, '{invalid'))
        local cycle = {}; cycle.self = cycle
        assert(not pcall(json.encode, cycle))
        assert(not pcall(json.encode, {function() end}))
        assert(not pcall(json.encode, {1, flag = true}))
        assert(not pcall(json.encode, {[2] = 42}))
        assert(not pcall(json.encode, math.huge))
        print(json.encode({message = require('local_module').message, sum = 6}))
    "#;
    let result = ScriptExecutor::for_tests()
        .execute(
            ScriptExecution {
                interpreter: Interpreter::Lua,
                source: &script,
                executable: "no-external-lua-program".into(),
                env: Default::default(),
                cwd: cwd.clone(),
                artifacts,
                timeout: Duration::from_secs(10),
            },
            std::future::pending(),
        )
        .await
        .unwrap();
    assert!(result.output.ok, "{:?}", result.output);
    assert!(result.output.stdout.content.contains("来自工作目录"));
    assert_eq!(
        std::fs::read_to_string(cwd.join("written.txt")).unwrap(),
        "Lua 文件"
    );
}

#[tokio::test]
async fn lua_errors_and_exit_codes_are_reported_without_leaking_state_to_the_next_call() {
    let (_, result) = execute_lua(
        "print('before-error')\nio.stderr:write('diagnostic\\n')\nerror('intentional failure')",
    )
    .await;
    assert!(!result.output.ok);
    assert_eq!(result.output.exit_code, Some(1));
    assert!(result.output.stdout.content.contains("before-error"));
    assert!(result.output.stderr.content.contains("diagnostic"));
    assert!(
        result.output.stderr.content.contains("script.lua:3"),
        "{:?}",
        result.output
    );
    let (_, syntax) = execute_lua("local value = ").await;
    assert!(!syntax.output.ok);
    assert!(syntax.output.stderr.content.contains("script.lua"));
    let (_, exited) = execute_lua("leaked = 'old state'; print('before-exit'); os.exit(7)").await;
    assert_eq!(exited.output.exit_code, Some(7));
    assert!(exited.output.stdout.content.contains("before-exit"));
    let (_, next) = execute_lua("assert(leaked == nil); print('fresh Lua state')").await;
    assert!(next.output.ok, "{:?}", next.output);
    assert!(next.output.stdout.content.contains("fresh Lua state"));
}

#[tokio::test]
async fn lua_infinite_loops_can_be_timed_out_or_cancelled_with_output_preserved() {
    let directory = tempfile::tempdir().unwrap();
    let timed = directory.path().join("timed");
    let cancelled = directory.path().join("cancelled");
    std::fs::create_dir(&timed).unwrap();
    std::fs::create_dir(&cancelled).unwrap();
    let started = std::time::Instant::now();
    let result = ScriptExecutor::for_tests()
        .execute(
            ScriptExecution {
                interpreter: Interpreter::Lua,
                source: "print('lua-ready'); while true do end",
                executable: "no-external-lua-program".into(),
                env: Default::default(),
                cwd: timed.clone(),
                artifacts: timed,
                timeout: Duration::from_millis(800),
            },
            std::future::pending(),
        )
        .await
        .unwrap();
    assert!(result.output.timed_out && !result.output.ok);
    assert!(
        result.output.stdout.content.contains("lua-ready"),
        "Lua C stdout must be unbuffered before a forced stop"
    );
    let ready = cancelled.join("ready");
    let stop = async {
        while !ready.is_file() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let result = ScriptExecutor::for_tests().execute(ScriptExecution {
        interpreter: Interpreter::Lua, source: "print('lua-ready'); assert(io.open('ready', 'w')):close(); while true do end", executable: "no-external-lua-program".into(),
        env: Default::default(), cwd: cancelled.clone(), artifacts: cancelled, timeout: Duration::from_secs(10),
    }, stop).await.unwrap();
    assert!(result.cancelled && !result.output.ok && !result.output.timed_out);
    assert!(result.output.stdout.content.contains("lua-ready"));
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[cfg(unix)]
#[tokio::test]
async fn lua_timeout_also_stops_native_os_execute_descendants() {
    let directory = tempfile::tempdir().unwrap();
    let started = std::time::Instant::now();
    let result = ScriptExecutor::for_tests().execute(ScriptExecution {
        interpreter: Interpreter::Lua,
        source: r#"os.execute([[sh -c 'trap "" TERM; echo lua-descendant-ready; sleep 60']])"#,
        executable: "no-external-lua-program".into(), env: Default::default(),
        cwd: directory.path().into(), artifacts: directory.path().into(), timeout: Duration::from_millis(800),
    }, std::future::pending()).await.unwrap();
    assert!(
        result
            .output
            .stdout
            .content
            .contains("lua-descendant-ready")
    );
    assert!(result.output.timed_out && !result.output.ok);
    assert!(started.elapsed() < Duration::from_secs(5));
}
