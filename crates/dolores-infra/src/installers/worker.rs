use super::*;
use anyhow::{Context, Result, bail};
use brush_core::{builtins, extensions::DefaultShellExtensions as Extensions};
use serde::{Deserialize, Serialize};
use std::{
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WorkerRequest {
    pub plan: InstallPlan,
    pub package_root: PathBuf,
    pub job_dir: PathBuf,
    pub exe_dir: PathBuf,
    pub verify_only: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct WorkerOutcome {
    pub waiting: bool,
    pub message: String,
    pub result: Option<InstallerResult>,
}

/// Called by an app binary before its GUI/single-instance initialization. The
/// server remains a library; every desktop release embeds the worker entry point.
pub fn run_worker_if_requested() -> bool {
    let mut args = std::env::args_os();
    let _ = args.next();
    if args.next().as_deref() != Some(std::ffi::OsStr::new("--dolores-installer-worker")) {
        return false;
    }
    let result = (|| -> Result<()> {
        let path = std::env::var_os("DOLORES_INSTALLER_REQUEST")
            .context("Missing installer request file")?;
        if args.next().is_some() {
            bail!("Unexpected installer worker arguments")
        }
        let _lease = process::prepare_worker()?;
        let request: WorkerRequest = serde_json::from_slice(&std::fs::read(path)?)?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?;
        runtime.block_on(run(request))
    })();
    if let Err(error) = result {
        eprintln!("Installer worker: {error:#}");
        std::process::exit(1);
    }
    true
}

pub(super) async fn run(request: WorkerRequest) -> Result<()> {
    let gate = request.job_dir.join("start");
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        while !gate.is_file() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .context("Host did not attach the installer process scope")?;
    if package::tree_digest(&request.package_root)? != request.plan.package.digest {
        bail!("Pinned installer package was modified")
    }
    let waiting = request.job_dir.join("waiting.txt");
    if waiting.exists() {
        std::fs::remove_file(&waiting)?;
    }
    if !request.verify_only {
        run_script(&request, &request.plan.package.manifest.scripts.install).await?;
        if waiting.exists() {
            return outcome(&request, true, std::fs::read_to_string(waiting)?, None);
        }
    }
    run_script(&request, &request.plan.package.manifest.scripts.verify).await?;
    if waiting.exists() {
        return outcome(&request, true, std::fs::read_to_string(waiting)?, None);
    }
    let result = read_result(&request)?;
    store::validate_result(
        &request.plan,
        &result,
        &PortablePaths {
            exe_dir: request.exe_dir.clone(),
        },
    )?;
    for resource in &result.resources {
        environment::verify_resource(
            resource,
            &PortablePaths {
                exe_dir: request.exe_dir.clone(),
            },
        )
        .await?;
    }
    outcome(&request, false, "Verified".into(), Some(result))
}

fn outcome(
    request: &WorkerRequest,
    waiting: bool,
    message: String,
    result: Option<InstallerResult>,
) -> Result<()> {
    write_json(
        &request.job_dir.join("outcome.json"),
        &WorkerOutcome {
            waiting,
            message,
            result,
        },
    )
}

async fn run_script(request: &WorkerRequest, script: &str) -> Result<()> {
    let path = request.package_root.join(paths::relative_path(script)?);
    if std::fs::metadata(&path)?.len() > 2 * 1024 * 1024 {
        bail!("Installer script exceeds 2 MiB")
    }
    let source = std::fs::read_to_string(path)?;
    if source.len() > 2 * 1024 * 1024 {
        bail!("Installer script exceeds 2 MiB")
    }
    let mut commands = crate::execution::BrushBuiltins::new();
    commands.insert("dolores".into(), builtins::Registration {
        execute_func: execute_helper,
        content_func: |_, _, _| Ok("dolores result|wait|environment|verify|mkdir|copy|download|extract".into()),
        disabled: false, special_builtin: false, declaration_builtin: false,
    });
    let mut variables = std::collections::BTreeMap::from([
        (
            "DOLORES_JOB_DIR".into(),
            request.job_dir.to_string_lossy().into_owned(),
        ),
        (
            "DOLORES_PACKAGE_DIR".into(),
            request.package_root.to_string_lossy().into_owned(),
        ),
        (
            "DOLORES_RESULT_FILE".into(),
            request
                .job_dir
                .join("result.json")
                .to_string_lossy()
                .into_owned(),
        ),
        (
            "DOLORES_PLAN_FILE".into(),
            request
                .job_dir
                .join("request.json")
                .to_string_lossy()
                .into_owned(),
        ),
        ("DOLORES_HOST_OS".into(), std::env::consts::OS.into()),
        ("DOLORES_HOST_ARCH".into(), std::env::consts::ARCH.into()),
    ]);
    for (key, value) in &request.plan.inputs {
        variables.insert(
            format!(
                "DOLORES_INPUT_{}",
                key.to_uppercase().replace(['.', '-'], "_")
            ),
            value.clone(),
        );
    }
    let exit_code =
        crate::execution::run_brush(&source, &request.package_root, variables, commands).await?;
    if exit_code != 0 {
        bail!("Installer script {script} failed with exit code {exit_code}")
    }
    if package::tree_digest(&request.package_root)? != request.plan.package.digest {
        bail!("Installer script modified its immutable package")
    }
    Ok(())
}

fn execute_helper(
    context: brush_core::ExecutionContext<'_, Extensions>,
    args: Vec<brush_core::CommandArg>,
) -> builtins::BoxFuture<'_, Result<brush_core::ExecutionResult, brush_core::Error>> {
    Box::pin(async move {
        let args: Vec<String> = args.iter().skip(1).map(ToString::to_string).collect();
        let result = async {
            let (_, variable) = context
                .shell
                .env()
                .get("DOLORES_JOB_DIR")
                .context("Missing worker context")?;
            let directory = variable.value().to_cow_str(context.shell).into_owned();
            let request: WorkerRequest = serde_json::from_slice(&std::fs::read(
                Path::new(&directory).join("request.json"),
            )?)?;
            helper(&request, &args, context.shell.working_dir()).await
        }
        .await;
        match result {
            Ok(()) => Ok(brush_core::ExecutionResult::success()),
            Err(error) => {
                let _ = writeln!(context.stderr(), "dolores: {error:#}");
                Ok(brush_core::ExecutionResult::general_error())
            }
        }
    })
}

async fn helper(request: &WorkerRequest, args: &[String], cwd: &Path) -> Result<()> {
    let paths = PortablePaths {
        exe_dir: request.exe_dir.clone(),
    };
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["result", json] => {
            let result: InstallerResult = serde_json::from_str(json)?;
            store::validate_result(
                &request.plan,
                &result,
                &PortablePaths {
                    exe_dir: request.exe_dir.clone(),
                },
            )?;
            write_json(&request.job_dir.join("result.json"), &result)?;
        }
        ["wait", message] => std::fs::write(request.job_dir.join("waiting.txt"), message)?,
        ["environment", index, runtime, root, name] => {
            let runtime: RuntimeKind =
                serde_json::from_value(serde_json::Value::String((*runtime).into()))?;
            let spec =
                environment::describe_environment(runtime, name, &paths.resolve(root)?, &paths)
                    .await?;
            append_resource(request, index.parse()?, spec)?;
        }
        ["verify"] => {
            let result = read_result(request)?;
            store::validate_result(
                &request.plan,
                &result,
                &PortablePaths {
                    exe_dir: request.exe_dir.clone(),
                },
            )?;
            for resource in result.resources {
                environment::verify_resource(&resource, &paths).await?;
            }
        }
        ["mkdir", path] => std::fs::create_dir_all(cwd.join(path))?,
        ["copy", source, destination] => {
            std::fs::copy(cwd.join(source), cwd.join(destination))?;
        }
        ["extract", source, destination] => {
            let source = cwd.join(source);
            let destination = cwd.join(destination);
            std::fs::create_dir_all(&destination)?;
            tokio::task::spawn_blocking(move || archive::extract(&source, &destination)).await??;
        }
        ["download", url, destination, digest] => {
            use futures_util::StreamExt;
            let url = url::Url::parse(url)?;
            if url.scheme() != "https" {
                bail!("Downloads require HTTPS")
            }
            let mut stream = reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(600))
                .build()?
                .get(url)
                .send()
                .await?
                .error_for_status()?
                .bytes_stream();
            let destination = cwd.join(destination);
            if destination.exists() {
                bail!("Download destination already exists")
            }
            let mut file = tempfile::NamedTempFile::new_in(
                destination
                    .parent()
                    .context("Download destination has no parent")?,
            )?;
            let mut hash = blake3::Hasher::new();
            let mut size = 0;
            while let Some(chunk) = stream.next().await {
                let chunk = chunk?;
                size += chunk.len();
                if size > archive::MAX_ARCHIVE_BYTES {
                    bail!("Download exceeds 128 MiB")
                }
                file.write_all(&chunk)?;
                hash.update(&chunk);
            }
            if hash.finalize().to_hex().as_str() != *digest {
                bail!("Download BLAKE3 digest mismatch")
            }
            file.as_file().sync_all()?;
            file.persist_noclobber(destination)?;
        }
        _ => bail!("Unknown installer helper or invalid arguments"),
    }
    Ok(())
}

pub(super) fn append_resource(
    request: &WorkerRequest,
    index: usize,
    mut spec: ResourceSpec,
) -> Result<()> {
    let output = request
        .plan
        .outputs
        .get(index)
        .context("Output index is outside the installation plan")?;
    if output.kind() != spec.data.kind() {
        bail!("Resource kind differs from its output declaration")
    }
    spec.key = output.key.clone();
    let mut result = if request.job_dir.join("result.json").exists() {
        read_result(request)?
    } else {
        InstallerResult {
            protocol: 1,
            resources: vec![],
        }
    };
    if result.resources.iter().any(|item| item.key == spec.key) {
        bail!("Output already returned")
    }
    result.resources.push(spec);
    write_json(&request.job_dir.join("result.json"), &result)
}

pub(super) fn read_result(request: &WorkerRequest) -> Result<InstallerResult> {
    let path = request.job_dir.join("result.json");
    if std::fs::metadata(&path)?.len() > 2 * 1024 * 1024 {
        bail!("Installer result exceeds 2 MiB")
    }
    Ok(serde_json::from_slice(&std::fs::read(path)?)?)
}

pub(super) fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(path.parent().context("Missing parent")?)?;
    serde_json::to_writer(&mut file, value)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}
