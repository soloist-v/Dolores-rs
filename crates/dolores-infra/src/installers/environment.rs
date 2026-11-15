use super::*;
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Duration,
};

fn locate(root: &Path, names: &[&str]) -> Result<PathBuf> {
    for directory in [root.to_owned(), root.join("bin"), root.join("Scripts")] {
        for name in names {
            let path = directory.join(name);
            if path.is_file() {
                return Ok(path);
            }
        }
    }
    bail!(
        "Environment {} does not contain {}",
        root.display(),
        names.join(" or ")
    )
}

pub(super) async fn describe_environment(
    runtime: RuntimeKind,
    name: &str,
    root: &Path,
    paths: &PortablePaths,
) -> Result<ResourceSpec> {
    if name.trim().is_empty() {
        bail!("Environment name is required")
    }
    let mut root = root.to_owned();
    if root.is_file() {
        root = root
            .parent()
            .context("Environment executable has no directory")?
            .to_owned();
    }
    if root
        .file_name()
        .is_some_and(|value| value == "bin" || value == "Scripts")
    {
        root = root
            .parent()
            .context("Environment has no root directory")?
            .to_owned();
    }
    let programs: Vec<(&str, PathBuf)> = match runtime {
        RuntimeKind::Node => {
            let node=locate(&root,if cfg!(windows){&["node.exe"]}else{&["node"]})?;
            let npm=locate(&root,if cfg!(windows){&["npm.cmd"]}else{&["npm"]})?;
            let npx=locate(&root,if cfg!(windows){&["npx.cmd"]}else{&["npx"]})?;
            vec![("node", node), ("npm", npm), ("npx", npx)]
        }
        RuntimeKind::Python => {
            let python = locate(
                &root,
                if cfg!(windows) {
                    &["python.exe"]
                } else {
                    &["python3", "python"]
                },
            )?;
            let mut commands = vec![("python", python.clone()), ("python3", python)];
            if let Ok(pip) = locate(
                &root,
                if cfg!(windows) {
                    &["pip.exe", "pip3.exe"]
                } else {
                    &["pip", "pip3"]
                },
            ) {
                commands.push(("pip", pip.clone()));
                commands.push(("pip3", pip));
            }
            commands
        }
        RuntimeKind::Uv => vec![
            (
                "uv",
                locate(&root, if cfg!(windows) { &["uv.exe"] } else { &["uv"] })?,
            ),
            (
                "uvx",
                locate(
                    &root,
                    if cfg!(windows) {
                        &["uvx.exe"]
                    } else {
                        &["uvx"]
                    },
                )?,
            ),
        ],
        RuntimeKind::PowerShell => {
            let program = locate(
                &root,
                if cfg!(windows) {
                    &["pwsh.exe", "powershell.exe"]
                } else {
                    &["pwsh"]
                },
            )?;
            vec![("pwsh", program.clone()), ("powershell", program)]
        }
        RuntimeKind::Lua => vec![(
            "lua",
            locate(
                &root,
                if cfg!(windows) {
                    &["lua.exe", "lua54.exe", "lua53.exe"]
                } else {
                    &["lua", "lua5.4", "lua5.3"]
                },
            )?,
        )],
    };
    let version = command_version(&programs[0].1).await?;
    let commands = programs
        .into_iter()
        .map(|(name, program)| {
            Ok((
                name.to_string(),
                program
                    .strip_prefix(&root)?
                    .to_string_lossy()
                    .replace('\\', "/"),
            ))
        })
        .collect::<Result<BTreeMap<_, _>>>()?;
    let env = if runtime == RuntimeKind::Uv && root.join("python").is_dir() {
        BTreeMap::from([
            (
                "UV_PYTHON_INSTALL_DIR".into(),
                paths.store(&root.join("python")),
            ),
            ("UV_CACHE_DIR".into(), paths.store(&root.join("cache"))),
            ("UV_PYTHON_INSTALL_BIN".into(), "0".into()),
        ])
    } else {
        BTreeMap::new()
    };
    Ok(ResourceSpec {
        key: format!(
            "environment:{}:{}",
            runtime.as_str(),
            paths.identity(&root.to_string_lossy())?
        ),
        name: name.trim().into(),
        data: ResourceData::Environment {
            runtime,
            root: paths.store(&root),
            version,
            commands,
            env,
        },
    })
}

pub async fn adopt_environment(
    store: &InstallationStore,
    runtime: RuntimeKind,
    name: &str,
    root: &str,
) -> Result<InstalledResource> {
    let root = store.paths.resolve(root)?;
    let spec = describe_environment(runtime, name, &root, &store.paths).await?;
    verify_resource(&spec, &store.paths).await?;
    store.adopt(spec).await
}

pub(super) async fn command_version(program: &Path) -> Result<String> {
    #[cfg(windows)]
    let mut command = if program.extension().is_some_and(|extension| {
        extension.to_string_lossy().eq_ignore_ascii_case("cmd")
            || extension.to_string_lossy().eq_ignore_ascii_case("bat")
    }) {
        let mut command = tokio::process::Command::new("cmd.exe");
        command.arg("/d").arg("/c").arg(program);
        command
    } else {
        tokio::process::Command::new(program)
    };
    #[cfg(not(windows))]
    let mut command = tokio::process::Command::new(program);
    let name = program
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    if name == "powershell" {
        command.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "$PSVersionTable.PSVersion.ToString()",
        ]);
    } else if name.starts_with("lua") {
        command.arg("-v");
    } else {
        command.arg("--version");
    }
    command.kill_on_drop(true);
    if let Some(parent) = program.parent() {
        let mut path = vec![parent.to_owned()];
        path.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        command.env("PATH", std::env::join_paths(path)?);
    }
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    let output = tokio::time::timeout(Duration::from_secs(15), command.output())
        .await
        .context("Environment probe timed out")??;
    if !output.status.success() {
        bail!(
            "{} --version failed: {}",
            program.display(),
            String::from_utf8_lossy(&output.stderr)
        )
    }
    // Lua 5.1/5.2 report their version on stderr, even on success.
    let version = String::from_utf8_lossy(if output.stdout.is_empty() {
        &output.stderr
    } else {
        &output.stdout
    })
    .trim()
    .to_owned();
    if version.is_empty() || version.len() > 1024 {
        bail!("Invalid runtime version output")
    }
    Ok(version)
}

pub(super) async fn verify_resource(spec: &ResourceSpec, paths: &PortablePaths) -> Result<()> {
    match &spec.data {
        ResourceData::Environment {
            runtime,
            root,
            version,
            commands,
            env,
        } => {
            let root = paths.resolve(root)?;
            if !root.is_dir() || version.trim().is_empty() {
                bail!("Environment root and version are required")
            }
            let required: &[&str] = match runtime {
                RuntimeKind::Node => &["node", "npm", "npx"],
                RuntimeKind::Python => &["python"],
                RuntimeKind::Uv => &["uv", "uvx"],
                RuntimeKind::PowerShell => &["pwsh"],
                RuntimeKind::Lua => &["lua"],
            };
            for required in required {
                if !commands.contains_key(*required) {
                    bail!("Environment is missing command {required}")
                }
            }
            for (name, relative) in commands {
                if !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
                    bail!("Invalid command name")
                }
                let program = root.join(paths::relative_path(relative)?);
                if !program.is_file() {
                    bail!("Environment command is missing: {}", program.display())
                }
                command_version(&program).await?;
            }
            for (key, value) in env {
                if key.is_empty() || key.contains(['=', '\0']) || value.contains('\0') {
                    bail!("Invalid environment variable")
                }
            }
        }
        ResourceData::BrowserExtension {
            browser,
            profile,
            extension_id,
            version,
            installation_method,
            location,
        } => {
            if !matches!(browser.as_str(), "chrome" | "edge" | "firefox")
                || profile.trim().is_empty()
                || extension_id.trim().is_empty()
                || version.trim().is_empty()
                || installation_method.trim().is_empty()
            {
                bail!(
                    "Browser extension descriptors require browser, profile, extensionId, version and installationMethod"
                )
            }
            if !paths.resolve(profile)?.is_dir() || !paths.resolve(location)?.exists() {
                bail!("Browser profile or verified extension location does not exist")
            }
        }
    }
    Ok(())
}

pub(super) fn normalize_resource(spec: &mut ResourceSpec, paths: &PortablePaths) -> Result<()> {
    match &mut spec.data {
        ResourceData::Environment { root, .. } => *root = paths.store(&paths.resolve(root)?),
        ResourceData::BrowserExtension {
            profile, location, ..
        } => {
            *profile = paths.store(&paths.resolve(profile)?);
            *location = paths.store(&paths.resolve(location)?);
        }
    }
    Ok(())
}

/// Resolve capabilities from explicit defaults. Never falls back to an unrelated
/// runtime from the host's PATH for a managed command.
pub async fn resolve_environment(
    pool: &sqlx::SqlitePool,
    data_home: PathBuf,
    exe_dir: PathBuf,
    program: PathBuf,
    env: BTreeMap<String, String>,
) -> Result<(PathBuf, BTreeMap<String, String>)> {
    let store = InstallationStore::new(pool.clone(), data_home, exe_dir);
    store.resolve_command(program, env).await
}

impl InstallationStore {
    pub async fn resolve_workspace_command(
        &self, program: PathBuf, env: BTreeMap<String,String>, workspace: &Path,
        library: &crate::runtimes::RuntimeLibrary,
    ) -> Result<(PathBuf,BTreeMap<String,String>)> {
        let name=program.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        let name=name.strip_suffix(".exe").or_else(||name.strip_suffix(".cmd")).unwrap_or(&name);
        let runtime=match name {"python"|"python3"=>Some(RuntimeKind::Python),"node"|"npm"|"npx"=>Some(RuntimeKind::Node),"uv"|"uvx"=>Some(RuntimeKind::Uv),_=>None};
        let defaults=self.defaults().await?;
        let env=library.environment(env)?;
        // Explicit paths and explicitly configured external environments remain deliberate overrides.
        if program.is_absolute() {
            ensure!(program.is_file(), "MCP executable does not exist: {}", program.display());
            return Ok((program,env));
        }
        if program.components().count() == 1 && runtime.is_some_and(|r|!defaults.contains_key(r.as_str())) {
            if runtime==Some(RuntimeKind::Python) { return library.python(workspace,env).await; }
            return Ok((library.command(name)?,env));
        }
        if runtime.is_none() { return Ok((program,env)); }
        self.resolve_command(program,env).await
    }
    /// Embedded interpreters still inherit selected auxiliary environments in
    /// PATH, but never require or launch an external interpreter installation.
    pub async fn resolve_interpreter(
        &self,
        interpreter: dolores_core::script::Interpreter,
        env: BTreeMap<String, String>,
    ) -> Result<(PathBuf, BTreeMap<String, String>)> {
        self.resolve_selected_command(
            interpreter.command().into(),
            interpreter.command(),
            interpreter.runtime(),
            env,
        )
        .await
    }

    pub async fn resolve_command(
        &self,
        program: PathBuf,
        env: BTreeMap<String, String>,
    ) -> Result<(PathBuf, BTreeMap<String, String>)> {
        let name = program
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        let name = [".exe", ".cmd", ".bat"]
            .iter()
            .find_map(|suffix| name.strip_suffix(suffix))
            .unwrap_or(&name);
        let name = match name {
            "lua5.3" | "lua5.4" => "lua",
            other => other,
        };
        let required = match name {
            "node" | "npm" | "npx" => Some(RuntimeKind::Node),
            "python" | "python3" | "pip" | "pip3" => Some(RuntimeKind::Python),
            "uv" | "uvx" => Some(RuntimeKind::Uv),
            "pwsh" | "powershell" => Some(RuntimeKind::PowerShell),
            "lua" | "lua5.3" | "lua5.4" => Some(RuntimeKind::Lua),
            _ => None,
        };
        self.resolve_selected_command(program, name, required, env)
            .await
    }

    async fn resolve_selected_command(
        &self,
        program: PathBuf,
        name: &str,
        required: Option<RuntimeKind>,
        mut env: BTreeMap<String, String>,
    ) -> Result<(PathBuf, BTreeMap<String, String>)> {
        let store = self;
        let defaults = store.defaults().await?;
        if let Some(runtime) = required
            && !defaults.contains_key(runtime.as_str())
        {
            bail!(
                "Select a default {} environment in Environments and installers before using this runtime",
                runtime.as_str()
            )
        }
        let mut resolved = program;
        let mut directories = Vec::new();
        // Resolve a fresh database snapshot per invocation. Prefer the requested
        // runtime's binaries over auxiliary defaults that happen to export aliases.
        let mut defaults: Vec<_> = defaults.into_iter().collect();
        defaults.sort_by_key(|(name, _)| required.is_none_or(|kind| kind.as_str() != name));
        for (runtime_name, id) in defaults {
            let resource = store.resource(&id).await?;
            if let ResourceData::Environment {
                runtime,
                root,
                commands,
                env: variables,
                ..
            } = resource.spec.data
            {
                let root = store.paths.resolve(&root)?;
                if runtime == RuntimeKind::Python && root.join("pyvenv.cfg").is_file() {
                    env.entry("VIRTUAL_ENV".into())
                        .or_insert_with(|| root.to_string_lossy().into_owned());
                }
                for path in commands.values() {
                    let full = root.join(paths::relative_path(path)?);
                    if let Some(parent) = full.parent()
                        && !directories.contains(&parent.to_owned())
                    {
                        directories.push(parent.to_owned());
                    }
                }
                for (key, value) in variables {
                    let value = if value.starts_with("${exe_dir}/") {
                        store.paths.resolve(&value)?.to_string_lossy().into_owned()
                    } else {
                        value
                    };
                    env.entry(key).or_insert(value);
                }
                if required == Some(runtime) {
                    let relative = commands.get(name).ok_or_else(|| {
                        anyhow::anyhow!(
                            "Default {runtime_name} environment does not provide {name}"
                        )
                    })?;
                    resolved = root.join(paths::relative_path(relative)?);
                    if !resolved.is_file() {
                        bail!(
                            "Default environment command is unavailable: {}",
                            resolved.display()
                        )
                    }
                }
            }
        }
        if !directories.is_empty() {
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
        }
        Ok((resolved, env))
    }
}
