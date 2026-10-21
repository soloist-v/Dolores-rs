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

#[cfg(windows)]
use std::collections::{HashMap, HashSet};
#[cfg(windows)]
use std::ffi::OsStr;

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
    // Return version-specific paths: updating the default alias must not change
    // an environment that the caller has already registered.
    let (node_path, npm_path, npx_path) = node_runtime_paths(&installation_path)?;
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

/// Locate node, npm and npx in one installation, without searching system PATH.
/// Accept an installation root, its executable directory, or the node executable.
pub fn node_runtime_paths(path: impl AsRef<Path>) -> anyhow::Result<(PathBuf, PathBuf, PathBuf)> {
    let path = path.as_ref();
    let directory = if path.is_file() {
        path.parent()
            .ok_or_else(|| anyhow!("Node.js executable has no parent directory"))?
    } else {
        path
    };
    for directory in [directory.to_path_buf(), directory.join("bin")] {
        #[cfg(windows)]
        let paths = (
            directory.join("node.exe"),
            directory.join("npm.cmd"),
            directory.join("npx.cmd"),
        );
        #[cfg(not(windows))]
        let paths = (
            directory.join("node"),
            directory.join("npm"),
            directory.join("npx"),
        );
        if paths.0.is_file() && paths.1.is_file() && paths.2.is_file() {
            return Ok(paths);
        }
    }
    Err(anyhow!(
        "Node.js environment at {} must contain node, npm and npx",
        path.display()
    ))
}

pub fn inspect_node_runtime(path: impl AsRef<Path>) -> anyhow::Result<NodeRuntime> {
    let (node, npm, npx) = node_runtime_paths(path)?;
    runtime_from_paths(NodeRuntimeSource::System, node, npm, npx)
}

fn runtime_from_paths(
    source: NodeRuntimeSource,
    node_path: PathBuf,
    npm_path: PathBuf,
    npx_path: PathBuf,
) -> anyhow::Result<NodeRuntime> {
    let version = command_version(&node_path).context("failed to execute node --version")?;
    command_version(&npm_path).context("failed to execute npm --version")?;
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
            .env("PATH", runtime_search_path(program)?)
            .creation_flags(CREATE_NO_WINDOW)
            .output();
    }
    Command::new(program)
        .arg(argument)
        .env("PATH", runtime_search_path(program)?)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
}

#[cfg(not(windows))]
fn command_output(program: &Path, argument: &str) -> std::io::Result<Output> {
    Command::new(program)
        .arg(argument)
        .env("PATH", runtime_search_path(program)?)
        .output()
}

fn runtime_search_path(program: &Path) -> std::io::Result<std::ffi::OsString> {
    let directory = program.parent().unwrap_or_else(|| Path::new("."));
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    std::env::join_paths(
        std::iter::once(directory.to_path_buf()).chain(std::env::split_paths(&inherited)),
    )
    .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidInput, error))
}

fn find_command_on_path(command: &str) -> Option<PathBuf> {
    let extensions = command_extensions(command);
    for directory in command_search_directories() {
        for extension in &extensions {
            let candidate = directory.join(format!("{command}{extension}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(not(windows))]
fn command_search_directories() -> Vec<PathBuf> {
    std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default()
}

#[cfg(windows)]
fn command_search_directories() -> Vec<PathBuf> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    let machine = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment")
        .ok()
        .map(|key| read_registry_environment(&key))
        .unwrap_or_default();
    let user = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey("Environment")
        .ok()
        .map(|key| read_registry_environment(&key))
        .unwrap_or_default();

    let mut variables = std::env::vars_os()
        .filter_map(|(name, value)| {
            Some((
                name.to_str()?.to_ascii_uppercase(),
                value.to_str()?.to_string(),
            ))
        })
        .collect::<HashMap<_, _>>();
    for environment in [&machine, &user] {
        for (name, value) in environment {
            if name != "PATH" {
                variables.insert(name.clone(), value.clone());
            }
        }
    }

    merge_windows_search_directories(
        std::env::var_os("PATH").as_deref(),
        user.get("PATH").map(String::as_str),
        machine.get("PATH").map(String::as_str),
        &variables,
    )
}

#[cfg(windows)]
fn read_registry_environment(key: &winreg::RegKey) -> HashMap<String, String> {
    use winreg::types::FromRegValue;

    key.enum_values()
        .filter_map(Result::ok)
        .filter_map(|(name, value)| {
            String::from_reg_value(&value)
                .ok()
                .map(|value| (name.to_ascii_uppercase(), value))
        })
        .collect()
}

#[cfg(windows)]
fn merge_windows_search_directories(
    process_path: Option<&OsStr>,
    user_path: Option<&str>,
    machine_path: Option<&str>,
    variables: &HashMap<String, String>,
) -> Vec<PathBuf> {
    let mut directories = Vec::new();
    let mut seen = HashSet::new();
    if let Some(process_path) = process_path {
        append_unique_directories(&mut directories, &mut seen, process_path);
    }
    for registry_path in [user_path, machine_path].into_iter().flatten() {
        let expanded = expand_windows_environment(registry_path, variables);
        append_unique_directories(&mut directories, &mut seen, OsStr::new(&expanded));
    }
    directories
}

#[cfg(windows)]
fn append_unique_directories(
    directories: &mut Vec<PathBuf>,
    seen: &mut HashSet<String>,
    path_value: &OsStr,
) {
    for directory in std::env::split_paths(path_value) {
        if directory.as_os_str().is_empty() {
            continue;
        }
        let key = directory
            .to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase();
        if seen.insert(key) {
            directories.push(directory);
        }
    }
}

#[cfg(windows)]
fn expand_windows_environment(value: &str, variables: &HashMap<String, String>) -> String {
    let mut expanded = value.to_string();
    for _ in 0..8 {
        let next = expand_windows_environment_once(&expanded, variables);
        if next == expanded {
            break;
        }
        expanded = next;
    }
    expanded
}

#[cfg(windows)]
fn expand_windows_environment_once(value: &str, variables: &HashMap<String, String>) -> String {
    let mut output = String::with_capacity(value.len());
    let mut cursor = 0;
    while let Some(relative_start) = value[cursor..].find('%') {
        let start = cursor + relative_start;
        output.push_str(&value[cursor..start]);
        let variable_start = start + 1;
        let Some(relative_end) = value[variable_start..].find('%') else {
            output.push_str(&value[start..]);
            return output;
        };
        let end = variable_start + relative_end;
        let name = &value[variable_start..end];
        if let Some(replacement) = variables.get(&name.to_ascii_uppercase()) {
            output.push_str(replacement);
        } else {
            output.push_str(&value[start..=end]);
        }
        cursor = end + 1;
    }
    output.push_str(&value[cursor..]);
    output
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

    #[cfg(windows)]
    #[test]
    fn registry_paths_are_expanded_and_merged_after_process_path() {
        let variables = HashMap::from([
            ("NVM_HOME".to_string(), r"C:\Users\Zen\nvm".to_string()),
            ("NODE_HOME".to_string(), r"C:\Tools\node".to_string()),
        ]);
        let directories = merge_windows_search_directories(
            Some(OsStr::new(r"C:\Process\bin;C:\Shared")),
            Some(r"%NVM_HOME%;C:\Shared"),
            Some(r"%NODE_HOME%;C:\Windows\System32"),
            &variables,
        );

        assert_eq!(
            directories,
            vec![
                PathBuf::from(r"C:\Process\bin"),
                PathBuf::from(r"C:\Shared"),
                PathBuf::from(r"C:\Users\Zen\nvm"),
                PathBuf::from(r"C:\Tools\node"),
                PathBuf::from(r"C:\Windows\System32"),
            ]
        );
    }

    #[cfg(windows)]
    #[test]
    fn nested_registry_environment_variables_are_expanded() {
        let variables = HashMap::from([
            (
                "LOCALAPPDATA".to_string(),
                r"C:\Users\Zen\AppData\Local".to_string(),
            ),
            ("FNM_DIR".to_string(), r"%LOCALAPPDATA%\fnm".to_string()),
        ]);

        assert_eq!(
            expand_windows_environment(r"%FNM_DIR%\aliases\default", &variables),
            r"C:\Users\Zen\AppData\Local\fnm\aliases\default"
        );
    }
}
