//! Immutable release runtimes and lazily prepared workspace-local Python environments.
//! No database, installer jobs, system PATH discovery or runtime downloads.
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    path::{Component, Path, PathBuf},
    time::Duration,
};
use tokio::process::Command;

#[derive(Clone, Debug)]
pub struct RuntimeLibrary {
    pub root: PathBuf,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    schema: u32,
    target: String,
    python_version: String,
    commands: BTreeMap<String, String>,
}

impl RuntimeLibrary {
    pub fn at(root: PathBuf) -> Self {
        Self { root }
    }
    pub fn discover(exe_dir: &Path) -> Self {
        Self::at(exe_dir.join("runtimes"))
    }
    pub fn available(&self) -> bool {
        self.root.join("manifest.json").is_file()
    }
    pub fn info(&self) -> Result<Option<serde_json::Value>> {
        if !self.available() {
            return Ok(None);
        }
        let value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(self.root.join("manifest.json"))?)?;
        for name in ["python", "node", "uv"] {
            self.command(name)?;
        }
        Ok(Some(
            serde_json::json!({"pythonVersion":value["pythonVersion"],"nodeVersion":value["nodeVersion"],"uvVersion":value["uvVersion"]}),
        ))
    }

    pub fn command(&self, name: &str) -> Result<PathBuf> {
        let manifest:Manifest=serde_json::from_slice(&std::fs::read(self.root.join("manifest.json"))
            .with_context(||format!("Bundled runtimes are missing at {}. Build with cargo xtask build or cargo xtask runtimes",self.root.display()))?)?;
        ensure!(
            manifest.schema == 1 && manifest.python_version.starts_with("3.13."),
            "Unsupported runtime manifest"
        );
        ensure!(
            manifest.target.starts_with(std::env::consts::ARCH)
                && match std::env::consts::OS {
                    "windows" => manifest.target.ends_with("windows-msvc"),
                    "linux" => manifest.target.ends_with("linux-gnu"),
                    "macos" => manifest.target.ends_with("apple-darwin"),
                    _ => false,
                },
            "Bundled runtime target does not match this machine"
        );
        let name = match name {
            "python3" => "python",
            other => other,
        };
        let path = Path::new(
            manifest
                .commands
                .get(name)
                .with_context(|| format!("No bundled {name} command"))?,
        );
        ensure!(
            !path.as_os_str().is_empty()
                && path
                    .components()
                    .all(|part| matches!(part, Component::Normal(_))),
            "Invalid bundled runtime path"
        );
        let full = self.root.join(path);
        ensure!(
            full.is_file(),
            "Bundled {name} executable is missing: {}",
            full.display()
        );
        Ok(full)
    }

    /// Add immutable binaries to a child process's PATH. No global environment mutation.
    pub fn environment(
        &self,
        mut env: BTreeMap<String, String>,
    ) -> Result<BTreeMap<String, String>> {
        if !self.available() {
            return Ok(env);
        }
        let mut directories = Vec::new();
        for name in ["node", "uv"] {
            let command = self.command(name)?;
            let dir = command
                .parent()
                .context("Runtime has no directory")?
                .to_owned();
            if !directories.contains(&dir) {
                directories.push(dir);
            }
        }
        prepend_path(&mut env, directories)?;
        // uv/uvx must also work on machines with no system Python. Workspace
        // preparation replaces this base interpreter with its own venv below.
        let python = self.command("python")?;
        env.entry("UV_PYTHON".into())
            .or_insert_with(|| python.to_string_lossy().into_owned());
        env.insert("UV_PYTHON_DOWNLOADS".into(), "never".into());
        env.insert("PYTHONDONTWRITEBYTECODE".into(), "1".into());
        Ok(env)
    }

    pub async fn python(
        &self,
        workspace: &Path,
        env: BTreeMap<String, String>,
    ) -> Result<(PathBuf, BTreeMap<String, String>)> {
        let workspace = tokio::fs::canonicalize(workspace)
            .await
            .context("Python workspace is unavailable")?;
        let venv = workspace.join(".venv");
        let directory = workspace.join(".dolores");
        tokio::fs::create_dir_all(&directory).await?;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(directory.join("python.lock"))?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        loop {
            match fs2::FileExt::try_lock_exclusive(&lock) {
                Ok(()) => break,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock
                    || error.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {
                    ensure!(
                        tokio::time::Instant::now() < deadline,
                        "Timed out waiting for workspace Python initialization"
                    );
                    tokio::time::sleep(Duration::from_millis(40)).await;
                }
                Err(error) => return Err(error.into()),
            }
        }
        let python = venv.join(if cfg!(windows) {
            "Scripts/python.exe"
        } else {
            "bin/python"
        });
        if tokio::fs::symlink_metadata(&venv).await.is_ok() {
            ensure!(
                venv.join("pyvenv.cfg").is_file(),
                "Existing .venv is not a virtual environment; it was kept unchanged"
            );
        } else {
            let uv = self.command("uv")?;
            let base = self.command("python")?;
            // uv creates the final directory. Renaming a temporary venv can break
            // entrypoint shebangs. The workspace lock serializes all our callers.
            let output = tokio::time::timeout(
                Duration::from_secs(45),
                Command::new(uv)
                    .args(["--no-config", "venv", "--no-python-downloads", "--python"])
                    .arg(base)
                    .arg(&venv)
                    .current_dir(&workspace)
                    .kill_on_drop(true)
                    .output(),
            )
            .await??;
            ensure!(
                output.status.success(),
                "Cannot initialize workspace .venv: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let mut command = Command::new(&python);
        command.args(["-I","-B","-c","import sys,json;print(json.dumps([sys.version_info.major,sys.version_info.minor,sys.prefix]))"])
            .env_remove("PYTHONHOME").env_remove("PYTHONPATH").kill_on_drop(true);
        let output = tokio::time::timeout(Duration::from_secs(5), command.output())
            .await?
            .context("Workspace .venv cannot run; the existing environment was preserved")?;
        ensure!(
            output.status.success(),
            "Workspace .venv is unusable; existing files were preserved: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let info: serde_json::Value = serde_json::from_slice(&output.stdout)?;
        ensure!(
            info[0] == 3 && info[1] == 13,
            "Workspace .venv must use Python 3.13; existing environment was preserved"
        );
        let prefix = Path::new(info[2].as_str().context("Missing Python prefix")?);
        ensure!(
            tokio::fs::canonicalize(prefix).await? == tokio::fs::canonicalize(&venv).await?,
            "Python did not activate the workspace .venv"
        );
        let mut env = self.environment(env)?;
        prepend_path(&mut env, vec![python.parent().unwrap().to_owned()])?;
        env.insert("VIRTUAL_ENV".into(), venv.to_string_lossy().into_owned());
        env.insert("UV_PYTHON".into(), python.to_string_lossy().into_owned());
        env.insert("PYTHONNOUSERSITE".into(), "1".into());
        env.insert("PYTHONHOME".into(), String::new());
        env.insert("PYTHONPATH".into(), String::new());
        Ok((python, env))
    }

    /// Interpreter selection is independent of the script's temporary file and cwd.
    pub async fn interpreter(
        &self,
        interpreter: dolores_core::script::Interpreter,
        workspace: &Path,
        env: BTreeMap<String, String>,
    ) -> Result<(PathBuf, BTreeMap<String, String>)> {
        use dolores_core::script::Interpreter;
        match interpreter {
            Interpreter::Python => self.python(workspace, env).await,
            Interpreter::JavaScript | Interpreter::TypeScript => {
                Ok((self.command("node")?, self.environment(env)?))
            }
            Interpreter::Brush | Interpreter::Lua => {
                let env = if self.available() {
                    self.python(workspace, env).await?.1
                } else {
                    env
                };
                Ok((interpreter.command().into(), env))
            }
            Interpreter::PowerShell => {
                bail!("PowerShell resolution belongs to configured external environments")
            }
        }
    }
}

pub fn prepend_path(
    env: &mut BTreeMap<String, String>,
    mut directories: Vec<PathBuf>,
) -> Result<()> {
    let key = env
        .keys()
        .find(|key| {
            if cfg!(windows) {
                key.eq_ignore_ascii_case("PATH")
            } else {
                key.as_str() == "PATH"
            }
        })
        .cloned()
        .unwrap_or_else(|| "PATH".into());
    let old = env
        .get(&key)
        .map(std::ffi::OsString::from)
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_default();
    directories.extend(std::env::split_paths(&old));
    env.insert(
        key,
        std::env::join_paths(directories)?
            .to_string_lossy()
            .into_owned(),
    );
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::Write;

    #[tokio::test]
    async fn existing_non_environment_is_never_overwritten() {
        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path().join(".venv");
        std::fs::create_dir(&directory).unwrap();
        std::fs::write(directory.join("user-file"), "keep").unwrap();
        let library = RuntimeLibrary::at(temp.path().join("missing-bundle"));
        let error = library
            .python(temp.path(), Default::default())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("kept unchanged"));
        assert_eq!(
            std::fs::read_to_string(directory.join("user-file")).unwrap(),
            "keep"
        );
    }

    fn copy(source: &Path, destination: &Path) {
        std::fs::create_dir_all(destination).unwrap();
        for entry in std::fs::read_dir(source).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let to = destination.join(entry.file_name());
            if entry.file_type().unwrap().is_symlink() {
                std::os::unix::fs::symlink(std::fs::read_link(path).unwrap(), to).unwrap();
            } else if path.is_dir() {
                copy(&path, &to)
            } else {
                std::fs::copy(path, to).unwrap();
            }
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[ignore = "requires DOLORES_RUNTIME_TEST_DIR from cargo xtask runtimes"]
    async fn moved_bundle_concurrent_workspace_initialization_and_dependencies_are_isolated() {
        let source = PathBuf::from(
            std::env::var_os("DOLORES_RUNTIME_TEST_DIR").expect("Prepare runtimes first"),
        );
        let temp = tempfile::tempdir().unwrap();
        let library = RuntimeLibrary::at(temp.path().join("Moved application 中文/runtimes"));
        copy(&source, &library.root);
        let first = temp.path().join("First project 中文");
        let second = temp.path().join("Second project");
        tokio::fs::create_dir_all(&first).await.unwrap();
        tokio::fs::create_dir_all(&second).await.unwrap();
        let mut tasks = Vec::new();
        for _ in 0..8 {
            let library = library.clone();
            let workspace = first.clone();
            tasks.push(tokio::spawn(async move {
                library
                    .python(&workspace, Default::default())
                    .await
                    .unwrap()
            }));
        }
        let mut prepared = Vec::new();
        for task in tasks {
            prepared.push(task.await.unwrap());
        }
        assert!(
            prepared
                .iter()
                .all(|value| value.0 == first.join(".venv/bin/python"))
        );
        let (python, env) = prepared.pop().unwrap();
        let (other, other_env) = library.python(&second, Default::default()).await.unwrap();
        assert_ne!(env["VIRTUAL_ENV"], other_env["VIRTUAL_ENV"]);
        let wheel = temp.path().join("dolores_fixture-1.0-py3-none-any.whl");
        let mut archive = zip::ZipWriter::new(std::fs::File::create(&wheel).unwrap());
        for (path, text) in [
            (
                "dolores_fixture.py",
                "value = 42\ndef main():\n import sys\n print(sys.base_prefix)\n",
            ),
            (
                "dolores_fixture-1.0.dist-info/METADATA",
                "Metadata-Version: 2.1\nName: dolores-fixture\nVersion: 1.0\n",
            ),
            (
                "dolores_fixture-1.0.dist-info/WHEEL",
                "Wheel-Version: 1.0\nRoot-Is-Purelib: true\nTag: py3-none-any\n",
            ),
            ("dolores_fixture-1.0.dist-info/RECORD", ""),
            (
                "dolores_fixture-1.0.dist-info/entry_points.txt",
                "[console_scripts]\ndolores-fixture = dolores_fixture:main\n",
            ),
        ] {
            archive
                .start_file(path, zip::write::SimpleFileOptions::default())
                .unwrap();
            archive.write_all(text.as_bytes()).unwrap();
        }
        archive.finish().unwrap();
        let output = Command::new(library.command("uv").unwrap())
            .args(["pip", "install", "--no-index", "--python"])
            .arg(&python)
            .arg(&wheel)
            .envs(&env)
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let output = Command::new(&python)
            .args(["-c", "import dolores_fixture; print(dolores_fixture.value)"])
            .envs(&env)
            .output()
            .await
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
        for name in ["npm", "npx"] {
            let executable=library.command(name).unwrap();
            assert!(!std::fs::symlink_metadata(&executable).unwrap().file_type().is_symlink());
            let output=Command::new(executable).arg("--version").env("NPM_CONFIG_CACHE",temp.path().join("npm-cache"))
                .env("NPM_CONFIG_UPDATE_NOTIFIER","false").output().await.unwrap();
            assert!(output.status.success(),"{name}: {}",String::from_utf8_lossy(&output.stderr));
        }
        for executable in [&other, &library.command("python").unwrap()] {
            let output=Command::new(executable).args(["-I","-c","import importlib.util; print(importlib.util.find_spec('dolores_fixture') is None)"]).output().await.unwrap();
            assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "True");
        }
        let output = Command::new(library.command("node").unwrap())
            .args([
                "--input-type=module-typescript",
                "-e",
                "const value: number = 42; console.log(value)",
            ])
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
        let home = crate::storage::DataHome::open(temp.path().join("data"))
            .await
            .unwrap();
        let store = crate::installers::InstallationStore::new(
            home.db_pool().clone(),
            home.root().into(),
            temp.path().into(),
        );
        let (mcp, _) = store
            .resolve_workspace_command("python".into(), Default::default(), &first, &library)
            .await
            .unwrap();
        assert_eq!(mcp, python);
        assert!(store.resources().await.unwrap().is_empty());
        assert!(store.defaults().await.unwrap().is_empty());
        let (uvx, mut tool_env) = store
            .resolve_workspace_command("uvx".into(), Default::default(), &first, &library)
            .await
            .unwrap();
        tool_env.insert(
            "UV_CACHE_DIR".into(),
            temp.path().join("uv-cache").to_string_lossy().into_owned(),
        );
        tool_env.insert(
            "UV_TOOL_DIR".into(),
            temp.path().join("uv-tools").to_string_lossy().into_owned(),
        );
        let output = Command::new(uvx)
            .args(["--no-config", "--offline", "--from"])
            .arg(&wheel)
            .arg("dolores-fixture")
            .envs(tool_env)
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stdout)
                .contains(&library.root.join("python").to_string_lossy().to_string())
        );
    }
}
