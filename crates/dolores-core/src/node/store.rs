use std::io::Write;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, bail};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::utils::AsPosixPath;

// Serialize read-modify-write operations across API requests and clients.
static SETTINGS_LOCK: Mutex<()> = Mutex::new(());
const EXE_DIR: &str = "${exe_dir}";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeEnvironmentSource {
    Existing,
    Installed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeEnvironment {
    pub id: String,
    pub name: String,
    pub path: String,
    pub source: NodeEnvironmentSource,
    pub version: String,
    pub npx_version: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeEnvironments {
    pub default_id: Option<String>,
    pub items: Vec<NodeEnvironment>,
}

#[derive(Debug, Clone)]
pub struct NodeEnvironmentStore {
    data_home: PathBuf,
    exe_dir: PathBuf,
}

impl NodeEnvironmentStore {
    pub fn new(data_home: PathBuf, exe_dir: PathBuf) -> Self {
        Self { data_home, exe_dir }
    }

    pub fn load(&self) -> anyhow::Result<NodeEnvironments> {
        let path = self.data_home.join("node-environments.json");
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(NodeEnvironments::default());
            }
            Err(error) => return Err(error).context("failed to read Node.js environments"),
        };
        let settings: NodeEnvironments =
            serde_json::from_slice(&bytes).context("failed to parse Node.js environments")?;
        if let Some(id) = &settings.default_id
            && !settings.items.iter().any(|item| &item.id == id)
        {
            bail!("The default Node.js environment is not in the environment list");
        }
        Ok(settings)
    }

    pub fn save_existing(
        &self,
        id: Option<&str>,
        name: &str,
        path: &str,
    ) -> anyhow::Result<NodeEnvironment> {
        self.validate_name(id, name)?;
        if path.trim().is_empty() {
            bail!("Node.js environment path is required");
        }
        let runtime = fnm::inspect_node_runtime(self.resolve_path(path))?;
        self.register(id, name, runtime, NodeEnvironmentSource::Existing)
    }

    pub fn register(
        &self,
        id: Option<&str>,
        name: &str,
        runtime: fnm::NodeRuntime,
        source: NodeEnvironmentSource,
    ) -> anyhow::Result<NodeEnvironment> {
        let _guard = SETTINGS_LOCK.lock();
        let mut settings = self.load()?;
        validate_name(&settings, id, name)?;
        if let Some(id) = id
            && !settings.items.iter().any(|item| item.id == id)
        {
            bail!("Node.js environment was not found");
        }
        let directory = runtime
            .node_path
            .parent()
            .context("node has no parent directory")?;
        let path = self.config_path(directory);
        for item in &settings.items {
            if Some(item.id.as_str()) != id
                && same_directory(&self.resolve_path(&item.path), directory)
            {
                bail!(
                    "This Node.js environment is already registered as {:?}",
                    item.name
                );
            }
        }
        let previous = settings
            .items
            .iter_mut()
            .find(|item| Some(item.id.as_str()) == id);
        let environment = NodeEnvironment {
            id: id
                .map(str::to_owned)
                .unwrap_or_else(|| Uuid::new_v4().to_string()),
            name: name.trim().to_string(),
            source: previous
                .as_ref()
                .filter(|item| item.path == path)
                .map_or(source, |item| item.source),
            path,
            version: runtime.version,
            npx_version: runtime.npx_version,
        };
        if let Some(previous) = previous {
            *previous = environment.clone();
        } else {
            settings.items.push(environment.clone());
        }
        // Adding or installing an environment never chooses a default.
        self.write(&settings)?;
        Ok(environment)
    }

    pub fn validate_name(&self, id: Option<&str>, name: &str) -> anyhow::Result<()> {
        validate_name(&self.load()?, id, name)
    }

    pub fn set_default(&self, id: &str) -> anyhow::Result<()> {
        let _guard = SETTINGS_LOCK.lock();
        let mut settings = self.load()?;
        let item = settings
            .items
            .iter()
            .find(|item| item.id == id)
            .context("Node.js environment was not found")?;
        fnm::inspect_node_runtime(self.resolve_path(&item.path))
            .context("The selected Node.js environment is unavailable")?;
        settings.default_id = Some(id.to_string());
        self.write(&settings)
    }

    pub fn remove(&self, id: &str) -> anyhow::Result<()> {
        let _guard = SETTINGS_LOCK.lock();
        let mut settings = self.load()?;
        if !settings.items.iter().any(|item| item.id == id) {
            bail!("Node.js environment was not found");
        }
        settings.items.retain(|item| item.id != id);
        if settings.default_id.as_deref() == Some(id) {
            settings.default_id = None;
        }
        // This only removes the registration, never the installation files.
        self.write(&settings)
    }

    pub fn resolve_path(&self, value: &str) -> PathBuf {
        let value = value.trim();
        let path = if value == EXE_DIR {
            self.exe_dir.clone()
        } else if let Some(rest) = value
            .strip_prefix("${exe_dir}/")
            .or_else(|| value.strip_prefix("${exe_dir}\\"))
        {
            self.exe_dir.join(rest)
        } else {
            let path = PathBuf::from(value);
            if path.is_absolute() {
                path
            } else {
                self.exe_dir.join(path)
            }
        };
        normalize_path(&path)
    }

    pub fn config_path(&self, path: &Path) -> String {
        let path = self.resolve_path(&path.as_posix_path());
        let exe_dir = normalize_path(&self.exe_dir);
        match path.strip_prefix(exe_dir) {
            Ok(relative) if relative.as_os_str().is_empty() => EXE_DIR.to_string(),
            Ok(relative) => format!("{EXE_DIR}/{}", relative.as_posix_path()),
            Err(_) => path.as_posix_path(),
        }
    }

    pub fn default_install_directory(&self) -> String {
        self.config_path(&self.data_home.join("runtimes/node"))
    }

    fn write(&self, settings: &NodeEnvironments) -> anyhow::Result<()> {
        std::fs::create_dir_all(&self.data_home)?;
        let mut temporary = tempfile::NamedTempFile::new_in(&self.data_home)?;
        serde_json::to_writer_pretty(&mut temporary, settings)?;
        temporary.write_all(b"\n")?;
        temporary.as_file().sync_all()?;
        temporary
            .persist(self.data_home.join("node-environments.json"))
            .map_err(|error| error.error)
            .context("failed to save Node.js environments")?;
        Ok(())
    }
}

fn validate_name(settings: &NodeEnvironments, id: Option<&str>, name: &str) -> anyhow::Result<()> {
    let name = name.trim();
    if name.is_empty() {
        bail!("Node.js environment name is required");
    }
    if settings
        .items
        .iter()
        .any(|item| Some(item.id.as_str()) != id && item.name.to_lowercase() == name.to_lowercase())
    {
        bail!("A Node.js environment with this name already exists");
    }
    Ok(())
}

fn same_directory(left: &Path, right: &Path) -> bool {
    let left = std::fs::canonicalize(left).unwrap_or_else(|_| left.to_path_buf());
    let right = std::fs::canonicalize(right).unwrap_or_else(|_| right.to_path_buf());
    left == right
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            _ => normalized.push(component.as_os_str()),
        }
    }
    normalized
}
