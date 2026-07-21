#![warn(rust_2018_idioms, clippy::all, clippy::pedantic)]
#![allow(
    clippy::enum_variant_names,
    clippy::large_enum_variant,
    clippy::module_name_repetitions,
    clippy::similar_names
)]

mod alias;
mod arch;
mod archive;
mod choose_version_for_user_input;
mod cli;
mod commands;
mod config;
mod current_version;
mod directory_portal;
mod downloader;
mod fs;
mod http;
mod installed_versions;
mod lts;
mod package_json;
mod path_ext;
mod progress;
mod remote_node_index;
mod shell;
mod system_info;
mod system_version;
mod user_version;
mod user_version_reader;
mod version;
mod version_file_strategy;
mod version_files;

#[macro_use]
mod log_level;
mod default_version;
mod directories;
mod pretty_serde;

use crate::alias::create_alias;
use crate::arch::{get_safe_arch, Arch};
use crate::config::FnmConfig;
use crate::downloader::install_node_dist_with_progress;
use anyhow::{anyhow, Context};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Instant;
use url::Url;

#[derive(Debug, Clone)]
pub struct InstallNodeOptions {
    pub base_dir: PathBuf,
    pub node_dist_mirror: Url,
}

impl InstallNodeOptions {
    pub fn new(base_dir: impl Into<PathBuf>) -> Self {
        Self {
            base_dir: base_dir.into(),
            node_dist_mirror: Url::parse("https://nodejs.org/dist/")
                .expect("the default Node.js distribution URL is valid"),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeInstallStage {
    ResolvingVersion,
    Downloading,
    CheckingRuntime,
    Completed,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeInstallEvent {
    pub stage: NodeInstallStage,
    pub message: String,
    pub downloaded_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeRuntimeSource {
    System,
    Managed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeRuntime {
    pub source: NodeRuntimeSource,
    pub version: String,
    pub npx_version: String,
    pub node_path: PathBuf,
    pub npm_path: PathBuf,
    pub npx_path: PathBuf,
}

pub fn run_cli() {
    env_logger::init();
    let value = crate::cli::parse();
    value.subcmd.call(value.config);
}

pub fn detect_node_runtime(base_dir: impl AsRef<Path>) -> anyhow::Result<Option<NodeRuntime>> {
    if let Some(node_path) = find_command_on_path("node") {
        if let Some(npx_path) = find_command_on_path("npx") {
            let npm_path = find_command_on_path("npm").unwrap_or_else(|| PathBuf::from("npm"));
            return runtime_from_paths(NodeRuntimeSource::System, node_path, npm_path, npx_path)
                .map(Some);
        }
    }

    let Some((node_path, npm_path, npx_path)) = managed_runtime_paths(base_dir.as_ref()) else {
        return Ok(None);
    };
    runtime_from_paths(NodeRuntimeSource::Managed, node_path, npm_path, npx_path).map(Some)
}

pub fn resolve_node_command(base_dir: impl AsRef<Path>, command: &str) -> Option<PathBuf> {
    let command = command.trim();
    if !matches!(
        command.to_ascii_lowercase().as_str(),
        "node" | "npm" | "npx"
    ) {
        return None;
    }
    if let Some(system) = find_command_on_path(command) {
        return Some(system);
    }
    let (node, npm, npx) = managed_runtime_paths(base_dir.as_ref())?;
    match command.to_ascii_lowercase().as_str() {
        "node" => Some(node),
        "npm" => Some(npm),
        "npx" => Some(npx),
        _ => None,
    }
}

pub fn install_latest_node<F>(
    options: InstallNodeOptions,
    on_event: F,
) -> anyhow::Result<NodeRuntime>
where
    F: Fn(NodeInstallEvent),
{
    let started = Instant::now();
    emit(
        &on_event,
        NodeInstallStage::ResolvingVersion,
        "Resolving the latest Node.js version",
        None,
        None,
    );
    let available = remote_node_index::list(&options.node_dist_mirror)
        .context("failed to list remote Node.js versions")?;
    let version = available
        .last()
        .ok_or_else(|| anyhow!("the Node.js version index is empty"))?
        .version
        .clone();
    let arch = get_safe_arch(Arch::default(), &version);
    let config = FnmConfig::default()
        .with_base_dir(Some(options.base_dir.clone()))
        .with_node_dist_mirror(options.node_dist_mirror.clone())
        .with_arch(arch);
    let installation_path = version.installation_path(&config);
    log::info!(
        "installing Node.js {version} ({arch}) into {}",
        installation_path.display()
    );

    if !installation_path.exists() {
        emit(
            &on_event,
            NodeInstallStage::Downloading,
            format!("Downloading and extracting Node.js {version} ({arch})"),
            Some(0),
            None,
        );
        let mut last_percent = None;
        install_node_dist_with_progress(
            &version,
            &options.node_dist_mirror,
            config.installations_dir(),
            arch,
            false,
            |downloaded, total| {
                let percent = total
                    .filter(|total| *total > 0)
                    .map(|total| downloaded.saturating_mul(100) / total);
                if percent != last_percent {
                    last_percent = percent;
                    emit(
                        &on_event,
                        NodeInstallStage::Downloading,
                        percent.map_or_else(
                            || format!("Downloaded {downloaded} bytes"),
                            |value| format!("Downloading Node.js: {value}%"),
                        ),
                        Some(downloaded),
                        total,
                    );
                }
            },
        )
        .context("failed to download and install Node.js")?;
    }
    create_alias(&config, "default", &version).context("failed to activate installed Node.js")?;

    emit(
        &on_event,
        NodeInstallStage::CheckingRuntime,
        "Checking node and npx",
        None,
        None,
    );
    let (node_path, npm_path, npx_path) = managed_runtime_paths(&options.base_dir)
        .ok_or_else(|| anyhow!("installed Node.js runtime files are missing"))?;
    let runtime = runtime_from_paths(NodeRuntimeSource::Managed, node_path, npm_path, npx_path)?;
    emit(
        &on_event,
        NodeInstallStage::Completed,
        format!(
            "Installed Node.js {} with npx {} in {:.1}s",
            runtime.version,
            runtime.npx_version,
            started.elapsed().as_secs_f64()
        ),
        None,
        None,
    );
    Ok(runtime)
}

fn emit(
    callback: &impl Fn(NodeInstallEvent),
    stage: NodeInstallStage,
    message: impl Into<String>,
    downloaded_bytes: Option<u64>,
    total_bytes: Option<u64>,
) {
    let event = NodeInstallEvent {
        stage,
        message: message.into(),
        downloaded_bytes,
        total_bytes,
    };
    log::info!("{}", event.message);
    callback(event);
}

fn managed_runtime_paths(base_dir: &Path) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let installation = base_dir.join("aliases").join("default");
    #[cfg(windows)]
    let paths = (
        installation.join("node.exe"),
        installation.join("npm.cmd"),
        installation.join("npx.cmd"),
    );
    #[cfg(not(windows))]
    let paths = (
        installation.join("bin").join("node"),
        installation.join("bin").join("npm"),
        installation.join("bin").join("npx"),
    );
    (paths.0.is_file() && paths.2.is_file()).then_some(paths)
}

fn runtime_from_paths(
    source: NodeRuntimeSource,
    node_path: PathBuf,
    npm_path: PathBuf,
    npx_path: PathBuf,
) -> anyhow::Result<NodeRuntime> {
    let version = command_version(&node_path).context("failed to execute node --version")?;
    let npx_version = command_version(&npx_path).context("failed to execute npx --version")?;
    Ok(NodeRuntime {
        source,
        version,
        npx_version,
        node_path,
        npm_path,
        npx_path,
    })
}

fn command_version(program: &Path) -> anyhow::Result<String> {
    let output = command_output(program, "--version")?;
    if !output.status.success() {
        return Err(anyhow!(
            "{} exited with status {}: {}",
            program.display(),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

#[cfg(windows)]
fn command_output(program: &Path, argument: &str) -> std::io::Result<Output> {
    use std::os::windows::process::CommandExt;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let extension = program
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    if extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat") {
        return Command::new("cmd")
            .arg("/D")
            .arg("/C")
            .arg(program)
            .arg(argument)
            .creation_flags(CREATE_NO_WINDOW)
            .output();
    }
    Command::new(program)
        .arg(argument)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
}

#[cfg(not(windows))]
fn command_output(program: &Path, argument: &str) -> std::io::Result<Output> {
    Command::new(program).arg(argument).output()
}

fn find_command_on_path(command: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for directory in std::env::split_paths(&path) {
        for extension in command_extensions(command) {
            let candidate = directory.join(format!("{command}{extension}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(windows)]
fn command_extensions(command: &str) -> Vec<String> {
    if Path::new(command).extension().is_some() {
        return vec![String::new()];
    }
    std::env::var_os("PATHEXT")
        .map(|value| {
            std::env::split_paths(&value)
                .map(|entry| entry.to_string_lossy().to_string())
                .collect::<Vec<_>>()
        })
        .filter(|values| !values.is_empty())
        .unwrap_or_else(|| {
            [".COM", ".EXE", ".BAT", ".CMD"]
                .into_iter()
                .map(str::to_string)
                .collect()
        })
}

#[cfg(not(windows))]
fn command_extensions(_command: &str) -> Vec<String> {
    vec![String::new()]
}

#[cfg(test)]
mod library_tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn unresolved_non_node_commands_are_ignored() {
        let directory = tempdir().unwrap();
        assert_eq!(resolve_node_command(directory.path(), "python"), None);
    }
}
