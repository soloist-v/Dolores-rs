use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Context, bail};

use super::NodeEnvironmentStore;

/// Resolve at process launch so changing the default affects new connections.
/// The child PATH also selects the same node for npm/npx shebangs and subprocesses.
pub async fn resolve_node_environment(
    store: NodeEnvironmentStore,
    program: PathBuf,
    env: BTreeMap<String, String>,
) -> anyhow::Result<(PathBuf, BTreeMap<String, String>)> {
    tokio::task::spawn_blocking(move || resolve_process(&store, program, env))
        .await
        .context("failed to resolve Node.js environment")?
}

fn resolve_process(
    store: &NodeEnvironmentStore,
    program: PathBuf,
    mut env: BTreeMap<String, String>,
) -> anyhow::Result<(PathBuf, BTreeMap<String, String>)> {
    // Explicit Node.js paths follow the same default as bare commands.
    let command = program
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let node_command = match command.as_str() {
        "node" | "node.exe" => Some(0),
        "npm" | "npm.cmd" | "npm.exe" | "npm.bat" => Some(1),
        "npx" | "npx.cmd" | "npx.exe" | "npx.bat" => Some(2),
        _ => None,
    };
    let settings = store.load()?;
    let Some(default) = settings.default_id.as_deref() else {
        if node_command.is_some() {
            bail!(
                "Select a default Node.js environment in Settings > MCP > Node.js environments before starting this MCP server"
            );
        }
        return Ok((program, env));
    };
    let item = settings
        .items
        .iter()
        .find(|item| item.id == default)
        .context("The default Node.js environment was not found")?;
    let paths = fnm::node_runtime_paths(store.resolve_path(&item.path)).context(
        "The default Node.js environment is unavailable; select another environment in Settings",
    )?;
    let directory = paths.0.parent().context("node has no parent directory")?;
    let path_key = env
        .keys()
        .find(|key| {
            if cfg!(windows) {
                key.eq_ignore_ascii_case("PATH")
            } else {
                key.as_str() == "PATH"
            }
        })
        .cloned()
        .unwrap_or_else(|| "PATH".to_string());
    let inherited = env
        .get(&path_key)
        .map(std::ffi::OsString::from)
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_default();
    let path = std::env::join_paths(
        std::iter::once(directory.to_path_buf()).chain(std::env::split_paths(&inherited)),
    )?;
    env.insert(
        path_key,
        path.into_string()
            .map_err(|_| anyhow::anyhow!("Node.js PATH contains invalid Unicode"))?,
    );
    let program = match node_command {
        Some(0) => paths.0,
        Some(1) => paths.1,
        Some(2) => paths.2,
        _ => program,
    };
    Ok((program, env))
}
