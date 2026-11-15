//! Statically linked Lua runs only inside the disposable script worker. Native
//! I/O and child processes therefore share the runner's stop/timeout lifetime.
use anyhow::{Context, Result};
use mlua::{Lua, chunk::ChunkMode};
use std::path::Path;
mod json;

pub(super) fn run(source: &Path) -> Result<()> {
    // Includes base, coroutine, table, string, math, utf8, io, os and package.
    // mlua's safe state excludes debug and loading arbitrary native C modules.
    let lua = Lua::new();
    lua.load(
        r#"
        package.path = './?.lua;./?/init.lua'
        package.cpath = ''
        io.stdout:setvbuf('no')
        io.stderr:setvbuf('no')
    "#,
    )
    .set_name("=Dolores Lua runtime")
    .exec()?;
    lua.globals().set(
        "arg",
        lua.create_table_from([(0, source.to_string_lossy().as_ref())])?,
    )?;
    json::register(&lua)?;
    let script = std::fs::read_to_string(source)
        .with_context(|| format!("Read Lua script {}", source.display()))?;
    let script = script.strip_prefix('\u{feff}').unwrap_or(&script);
    // Match standalone script loading while preserving traceback line numbers.
    let script = if script.starts_with("#!") {
        script.find('\n').map_or("", |newline| &script[newline..])
    } else {
        script
    };
    lua.load(script)
        .set_mode(ChunkMode::Text)
        .set_name(format!("@{}", source.display()))
        .exec()
        .context("Lua script failed")
}
