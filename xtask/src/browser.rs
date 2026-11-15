use crate::{
    cli::BrowserArgs,
    process::{Runner, Step},
};
use anyhow::{Context, Result, ensure};
use std::{fs, io::Write, path::Path};
use zip::{ZipWriter, write::SimpleFileOptions};

pub fn run(root: &Path, args: &BrowserArgs, host: &str) -> Result<()> {
    let target = args.target.as_deref().unwrap_or(host);
    ensure!(
        !target.contains("android") && !target.contains("ios") && !target.contains("wasm"),
        "The browser native host requires a desktop target"
    );
    ensure!(
        target == host || target.ends_with("-windows-msvc"),
        "Only native desktop builds and Windows MSVC cross-compilation are configured"
    );
    let target_dir = root.join("target");
    let runner = Runner {
        container: args.container.as_deref(),
        target_dir: &target_dir,
        offline: args.offline,
        dry_run: args.dry_run,
    };
    let application = root.join("apps/browser-mcp");
    let npm = if host.contains("windows") {
        "npm.cmd"
    } else {
        "npm"
    };
    if !args.skip_install {
        let mut step = Step::new(
            "Install locked browser extension build dependencies",
            npm,
            &application,
        )
        .args(["ci"]);
        if args.offline {
            step = step.args(["--offline"]);
        }
        runner.run(&step)?;
    }
    runner.run(
        &Step::new("Check browser extension adapters", npm, &application).args(["run", "check"]),
    )?;
    let wasm_output = target_dir.join("browser-mcp/wasm");
    let mut wasm = Step::new("Build Rust browser engine as WASM", "wasm-pack", root)
        .args([
            "build",
            "apps/browser-mcp/wasm",
            "--target",
            "web",
            "--out-name",
            "dolores_browser_wasm",
            "--out-dir",
        ])
        .args([wasm_output.as_os_str()])
        .args([if args.debug { "--dev" } else { "--release" }, "--no-opt"]);
    if args.offline {
        wasm = wasm.args(["--mode", "no-install", "--offline"]);
    }
    if let Some(jobs) = args.jobs {
        wasm = wasm.args(["--jobs", &jobs.to_string()]);
    }
    runner.run(&wasm)?;
    let cross = target.ends_with("-windows-msvc") && !host.contains("windows");
    let mut build = Step::new("Build the native Rust browser MCP host", "cargo", root)
        .args(if cross {
            vec!["xwin", "build"]
        } else {
            vec!["build"]
        })
        .args(["-p", "dolores-browser-mcp", "--target", target]);
    if !args.debug {
        build = build.args(["--release"]);
    }
    if let Some(jobs) = args.jobs {
        build = build.args(["--jobs", &jobs.to_string()]);
    }
    runner.run(&build)?;
    let profile = if args.debug { "debug" } else { "release" };
    let output = root.join("dist/browser-mcp").join(target).join(profile);
    if args.dry_run {
        runner.run(
            &Step::new("Package browser extensions", "node", &application)
                .args(["scripts/build.mjs"])
                .args([
                    output.join("extensions").as_os_str(),
                    wasm_output.as_os_str(),
                ]),
        )?;
        println!(
            "Browser MCP executable, extensions and CRX packages: {}",
            output.display()
        );
        return Ok(());
    }
    let parent = output.parent().unwrap();
    fs::create_dir_all(parent)?;
    let staging = tempfile::Builder::new()
        .prefix(".browser-build-")
        .tempdir_in(parent)?;
    let key = crate::crx::SigningKey::load(root)?;
    let extension_output = staging.path().join("extensions");
    runner.run(
        &Step::new("Package browser extensions", "node", &application)
            .args(["scripts/build.mjs"])
            .args([extension_output.as_os_str(), wasm_output.as_os_str()])
            .env("DOLORES_BROWSER_PUBLIC_KEY", key.manifest_key()),
    )?;
    let binary_name = if target.contains("windows") {
        "dolores-browser-mcp.exe"
    } else {
        "dolores-browser-mcp"
    };
    let binary = staging.path().join(binary_name);
    fs::copy(
        target_dir.join(target).join(profile).join(binary_name),
        &binary,
    )
    .context("Compiled browser host was not found")?;
    let mut identities = serde_json::Map::new();
    for browser in ["chrome", "edge", "firefox"] {
        let mut extension = ZipWriter::new(fs::File::create(
            staging
                .path()
                .join(format!("dolores-browser-{browser}.zip")),
        )?);
        zip_directory(&mut extension, &extension_output.join(browser), "")?;
        extension.finish()?;
        let id = if browser == "firefox" {
            let manifest: serde_json::Value = serde_json::from_slice(&fs::read(
                extension_output.join(browser).join("manifest.json"),
            )?)?;
            manifest["browser_specific_settings"]["gecko"]["id"]
                .as_str()
                .context("Missing Firefox identity")?
                .to_owned()
        } else {
            let zip = fs::read(
                staging
                    .path()
                    .join(format!("dolores-browser-{browser}.zip")),
            )?;
            fs::write(
                staging
                    .path()
                    .join(format!("dolores-browser-{browser}.crx")),
                key.sign(&zip),
            )?;
            key.id()
        };
        identities.insert(browser.into(), id.into());
    }
    fs::write(
        staging.path().join("identity.json"),
        serde_json::to_vec_pretty(&identities)?,
    )?;
    if output.exists() {
        fs::remove_dir_all(&output)?;
    }
    fs::rename(staging.path(), &output)?;
    println!(
        "Browser MCP executable, extensions and CRX packages: {}",
        output.display()
    );
    Ok(())
}

fn zip_bytes(
    writer: &mut ZipWriter<fs::File>,
    name: &str,
    bytes: &[u8],
    executable: bool,
) -> Result<()> {
    writer.start_file(
        name,
        SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .compression_level(Some(1))
            .unix_permissions(if executable { 0o755 } else { 0o644 }),
    )?;
    writer.write_all(bytes)?;
    Ok(())
}
fn zip_directory(writer: &mut ZipWriter<fs::File>, directory: &Path, prefix: &str) -> Result<()> {
    let mut entries = fs::read_dir(directory)?.collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
        if entry.file_type()?.is_dir() {
            zip_directory(writer, &entry.path(), &format!("{name}/"))?;
        } else {
            zip_bytes(writer, &name, &fs::read(entry.path())?, false)?;
        }
    }
    Ok(())
}
