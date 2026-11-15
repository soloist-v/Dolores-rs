//! Prepare immutable, target-specific runtime payloads before app packaging.
use crate::process::{Runner, Step};
use anyhow::{Context, Result, bail, ensure};
use reqwest::blocking::Client;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::Duration,
};

pub fn directory(root: &Path, target: &str) -> PathBuf {
    root.join("target/bundled-runtimes")
        .join(target)
        .join("runtimes")
}

pub fn prepare(root: &Path, target: &str, runner: &Runner<'_>, refresh: bool) -> Result<PathBuf> {
    let (os, arch, uv_target) = platform(target)?;
    let destination = directory(root, target);
    println!("\n==> Prepare bundled Python 3.13, uv and Node.js for {target}");
    if runner.dry_run {
        return Ok(destination);
    }
    fs::create_dir_all(destination.parent().unwrap())?;
    // Also serialize separate xtask invocations: never publish half a runtime.
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(destination.parent().unwrap().join("prepare.lock"))?;
    lock.lock()?;
    if !refresh && destination.is_dir() {
        verify(&destination, target)?;
        if runner.offline {
            return Ok(destination);
        }
        let client = Client::builder()
            .user_agent("Dolores-xtask")
            .timeout(Duration::from_secs(60))
            .build()?;
        let releases: Vec<Value> = client
            .get("https://nodejs.org/dist/index.json")
            .send()?
            .error_for_status()?
            .json()?;
        let latest = releases
            .iter()
            .find(|r| r["version"].as_str().is_some_and(|v| !v.contains('-')))
            .context("No stable Node release")?;
        let manifest: Value =
            serde_json::from_slice(&fs::read(destination.join("manifest.json"))?)?;
        if manifest["nodeVersion"] == latest["version"]
            && (os == "windows" || manifest["portableLaunchers"] == true)
            && manifest["commands"]["python"]
                .as_str()
                .is_some_and(|path| !path.contains("cpython-"))
        {
            return Ok(destination);
        }
    }
    ensure!(
        !runner.offline,
        "No verified runtime cache for {target}; prepare it online first"
    );
    let staging = tempfile::tempdir_in(destination.parent().unwrap())?;
    let payload = staging.path().join("runtimes");
    fs::create_dir(&payload)?;
    let uv_version =
        runner.output(&Step::new("Read build uv version", "uv", root).args(["--version"]))?;
    let uv_version = String::from_utf8(uv_version.stdout)?
        .split_whitespace()
        .nth(1)
        .context("Unexpected uv version")?
        .to_owned();
    let client = Client::builder()
        .user_agent("Dolores-xtask")
        .timeout(Duration::from_secs(600))
        .build()?;
    let release: Value = client
        .get(format!(
            "https://api.github.com/repos/astral-sh/uv/releases/tags/{uv_version}"
        ))
        .send()?
        .error_for_status()?
        .json()?;
    let uv_archive = format!(
        "uv-{uv_target}.{}",
        if os == "windows" { "zip" } else { "tar.gz" }
    );
    let asset = release["assets"]
        .as_array()
        .context("Missing uv release assets")?
        .iter()
        .find(|asset| asset["name"] == uv_archive)
        .context("No uv distribution for target")?;
    let uv_url = asset["browser_download_url"]
        .as_str()
        .context("Missing uv URL")?;
    let uv_sha = asset["digest"]
        .as_str()
        .and_then(|s| s.strip_prefix("sha256:"))
        .context("Missing uv SHA-256")?;
    let unpacked = staging.path().join("uv");
    download_unpack(&client, uv_url, uv_sha, &unpacked)?;
    let uv_name = if os == "windows" { "uv.exe" } else { "uv" };
    let uv_bin = find_file(&unpacked, uv_name)?.context("uv executable missing")?;
    copy_tree(uv_bin.parent().unwrap(), &payload.join("uv"))?;

    let output = runner.output(&Step::new("Select target Python 3.13", "uv", root).args([
        "python",
        "list",
        "3.13",
        "--only-downloads",
        "--all-platforms",
        "--all-arches",
        "--output-format",
        "json",
    ]))?;
    let candidates: Vec<Value> = serde_json::from_slice(&output.stdout)?;
    let python = candidates
        .iter()
        .find(|p| {
            p["os"] == os
                && p["arch"] == arch
                && p["implementation"] == "cpython"
                && p["variant"] == "default"
                && (os != "linux" || p["libc"] == "gnu")
                && p["version"].as_str().is_some_and(|v| {
                    v.starts_with("3.13.") && v.bytes().all(|b| b.is_ascii_digit() || b == b'.')
                })
        })
        .context("uv has no stable Python 3.13 download for this target")?;
    let key = python["key"]
        .as_str()
        .context("Missing Python download key")?;
    let python_root = staging.path().join("python-download");
    runner.run(
        &Step::new("Install target Python into runtime payload", "uv", root)
            .args([
                "--no-config",
                "python",
                "install",
                "--no-bin",
                "--no-registry",
                "--install-dir",
            ])
            .args([python_root.as_os_str()])
            .args([key])
            .env("UV_PYTHON_DOWNLOADS", "automatic"),
    )?;
    let downloaded_python = find_file(
        &python_root,
        if os == "windows" {
            "python.exe"
        } else {
            "python3.13"
        },
    )?
    .context("Python executable missing")?;
    let python_home = if os == "windows" {
        downloaded_python.parent().unwrap()
    } else {
        downloaded_python.parent().unwrap().parent().unwrap()
    };
    // A stable base path keeps workspace venvs valid across 3.13 patch updates.
    copy_tree(python_home, &payload.join("python"))?;
    // uv on a Unix build host may add a host-style alias even to a foreign
    // Windows distribution. It points into staging and is not a Windows command.
    if os == "windows" {
        let alias=payload.join("python/python");
        if fs::symlink_metadata(&alias).is_ok_and(|metadata|metadata.file_type().is_symlink()) {
            fs::remove_file(alias)?;
        }
    }
    let python_bin = payload
        .join("python")
        .join(downloaded_python.strip_prefix(python_home)?);

    let releases: Vec<Value> = client
        .get("https://nodejs.org/dist/index.json")
        .send()?
        .error_for_status()?
        .json()?;
    let node_platform = match os {
        "windows" => "win",
        "macos" => "darwin",
        _ => "linux",
    };
    let node_arch = if arch == "x86_64" { "x64" } else { "arm64" };
    let node_file = format!("{node_platform}-{node_arch}");
    let node = releases
        .iter()
        .find(|r| {
            r["version"].as_str().is_some_and(|v| !v.contains('-'))
                && r["files"].as_array().is_some_and(|files| {
                    files.iter().any(|f| {
                        f.as_str()
                            .is_some_and(|f| f == node_file || f == format!("{node_file}-zip"))
                    })
                })
        })
        .context("No stable Node.js release for target")?;
    let node_version = node["version"].as_str().context("Missing Node version")?;
    let node_archive = format!(
        "node-{node_version}-{node_file}.{}",
        if os == "windows" { "zip" } else { "tar.gz" }
    );
    let sums = client
        .get(format!(
            "https://nodejs.org/dist/{node_version}/SHASUMS256.txt"
        ))
        .send()?
        .error_for_status()?
        .text()?;
    let node_sha = sums
        .lines()
        .find_map(|line| {
            let mut parts = line.split_whitespace();
            let sum = parts.next()?;
            (parts.next()? == node_archive).then_some(sum)
        })
        .context("Missing Node.js distribution checksum")?;
    let unpacked = staging.path().join("node");
    let node_url = format!("https://nodejs.org/dist/{node_version}/{node_archive}");
    download_unpack(&client, &node_url, node_sha, &unpacked)?;
    let node_bin = find_file(&unpacked, if os == "windows" { "node.exe" } else { "node" })?
        .context("Node executable missing")?;
    let node_home = if os == "windows" {
        node_bin.parent().unwrap()
    } else {
        node_bin.parent().unwrap().parent().unwrap()
    };
    copy_tree(node_home, &payload.join("node"))?;
    if os != "windows" {
        // Tauri copies resource files individually, dereferencing symlinks.
        // npm's official aliases rely on Node resolving a symlink to npm-cli.js;
        // explicit relocatable launchers also work after resource packaging.
        for (name,entry) in [("npm","npm-cli.js"),("npx","npx-cli.js")] {
            let path=payload.join("node/bin").join(name);
            fs::remove_file(&path)?;
            fs::write(&path,format!("#!/bin/sh\nbasedir=$(CDPATH= cd \"$(dirname \"$0\")\" && pwd) || exit 1\nexec \"$basedir/node\" \"$basedir/../lib/node_modules/npm/bin/{entry}\" \"$@\"\n"))?;
            #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; fs::set_permissions(&path,fs::Permissions::from_mode(0o755))?; }
        }
    }
    materialize_links(&payload)?;
    let rel = |path: &Path| -> Result<String> {
        Ok(path
            .strip_prefix(&payload)?
            .to_string_lossy()
            .replace('\\', "/"))
    };
    let commands = BTreeMap::from([
        ("python", rel(&python_bin)?),
        ("uv", format!("uv/{uv_name}")),
        (
            "uvx",
            format!("uv/{}", if os == "windows" { "uvx.exe" } else { "uvx" }),
        ),
        (
            "node",
            format!(
                "node/{}",
                if os == "windows" {
                    "node.exe"
                } else {
                    "bin/node"
                }
            ),
        ),
        (
            "npm",
            format!(
                "node/{}",
                if os == "windows" {
                    "npm.cmd"
                } else {
                    "bin/npm"
                }
            ),
        ),
        (
            "npx",
            format!(
                "node/{}",
                if os == "windows" {
                    "npx.cmd"
                } else {
                    "bin/npx"
                }
            ),
        ),
    ]);
    let files = hashes(&payload)?;
    let manifest = json!({"schema":1,"target":target,"portableLaunchers":true,"pythonVersion":python["version"],"nodeVersion":node_version,"uvVersion":uv_version,
        "sources":{"python":python["url"],"uv":{"url":uv_url,"sha256":uv_sha},"node":{"url":node_url,"sha256":node_sha}},
        "commands":commands,"files":files});
    fs::write(
        payload.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    verify(&payload, target)?;
    replace_directory(&payload, &destination)?;
    println!(
        "Bundled Python {}, Node {node_version}, uv {uv_version}",
        python["version"]
    );
    Ok(destination)
}

pub fn platform(target: &str) -> Result<(&'static str, &'static str, String)> {
    let arch = match target.split('-').next() {
        Some("x86_64") => "x86_64",
        Some("aarch64") => "aarch64",
        _ => bail!("Unsupported runtime target: {target}"),
    };
    let (os, suffix) = if target.ends_with("pc-windows-msvc") {
        ("windows", "pc-windows-msvc")
    } else if target.ends_with("unknown-linux-gnu") {
        ("linux", "unknown-linux-gnu")
    } else if target.ends_with("apple-darwin") {
        ("macos", "apple-darwin")
    } else {
        bail!("Unsupported runtime target: {target}")
    };
    Ok((os, arch, format!("{arch}-{suffix}")))
}

fn download_unpack(client: &Client, url: &str, expected: &str, directory: &Path) -> Result<()> {
    ensure!(
        expected.len() == 64 && expected.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid SHA-256"
    );
    let mut file = tempfile::tempfile()?;
    let mut response = client.get(url).send()?.error_for_status()?;
    std::io::copy(
        &mut response.by_ref().take(512 * 1024 * 1024 + 1),
        &mut file,
    )?;
    ensure!(
        file.metadata()?.len() <= 512 * 1024 * 1024,
        "Distribution exceeds 512 MiB"
    );
    use std::io::{Seek, SeekFrom};
    file.seek(SeekFrom::Start(0))?;
    let actual = format!(
        "{:x}",
        Sha256::digest({
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            bytes
        })
    );
    ensure!(
        actual.eq_ignore_ascii_case(expected),
        "Distribution SHA-256 mismatch: {url}"
    );
    file.seek(SeekFrom::Start(0))?;
    fs::create_dir_all(directory)?;
    if url.ends_with(".zip") {
        zip::ZipArchive::new(file)?.extract(directory)?;
    } else {
        tar::Archive::new(flate2::read::GzDecoder::new(file)).unpack(directory)?;
    }
    Ok(())
}

fn find_file(root: &Path, name: &str) -> Result<Option<PathBuf>> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_name() == name && path.is_file() {
            return Ok(Some(path));
        }
        if entry.file_type()?.is_dir() {
            if let Some(path) = find_file(&path, name)? {
                return Ok(Some(path));
            }
        }
    }
    Ok(None)
}

fn materialize_links(root:&Path)->Result<()> {
    fn links(directory:&Path,items:&mut Vec<PathBuf>)->Result<()> {
        for entry in fs::read_dir(directory)? {
            let entry=entry?;
            if entry.file_type()?.is_symlink() { items.push(entry.path()); }
            else if entry.file_type()?.is_dir() { links(&entry.path(),items)?; }
        } Ok(())
    }
    let mut items=Vec::new();links(root,&mut items)?;
    let canonical=root.canonicalize()?;
    for link in items {
        let target=link.canonicalize()?;
        ensure!(target.starts_with(&canonical) && target.is_file(),"Runtime alias escapes its payload or is not a file: {}",link.display());
        let temporary=tempfile::NamedTempFile::new_in(link.parent().unwrap())?;
        fs::copy(target,temporary.path())?;
        fs::remove_file(&link)?;
        temporary.persist(&link)?;
    }
    Ok(())
}

pub fn copy_tree(source: &Path, destination: &Path) -> Result<()> {
    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let src = entry.path();
        let dst = destination.join(entry.file_name());
        if entry.file_type()?.is_symlink() {
            #[cfg(unix)]
            {
                if fs::symlink_metadata(&dst).is_ok() {
                    fs::remove_file(&dst)?;
                }
                std::os::unix::fs::symlink(fs::read_link(&src)?, dst)?;
            }
            #[cfg(not(unix))]
            {
                bail!("Unexpected symlink in Windows runtime: {}", src.display());
            }
        } else if entry.file_type()?.is_dir() {
            copy_tree(&src, &dst)?;
        } else {
            if fs::symlink_metadata(&dst).is_ok_and(|m| m.file_type().is_symlink()) {
                fs::remove_file(&dst)?;
            }
            fs::copy(src, dst)?;
        }
    }
    Ok(())
}

fn replace_directory(source: &Path, destination: &Path) -> Result<()> {
    let parent = destination
        .parent()
        .context("Runtime directory has no parent")?;
    let backup = tempfile::tempdir_in(parent)?;
    let previous = backup.path().join("previous");
    if destination.exists() {
        fs::rename(destination, &previous)
            .context("Cannot replace runtime directory; close applications using it first")?;
    }
    if let Err(error) = fs::rename(source, destination) {
        if previous.exists() {
            fs::rename(&previous, destination)
                .context("Cannot restore previous runtime payload")?;
        }
        return Err(error.into());
    }
    Ok(())
}

pub fn publish(source: &Path, destination: &Path, target: &str) -> Result<()> {
    verify(source, target)?;
    fs::create_dir_all(destination.parent().unwrap())?;
    let staging = tempfile::tempdir_in(destination.parent().unwrap())?;
    let payload = staging.path().join("runtimes");
    copy_tree(source, &payload)?;
    verify(&payload, target)?;
    replace_directory(&payload, destination)
}

fn hashes(root: &Path) -> Result<BTreeMap<String, String>> {
    fn walk(root: &Path, dir: &Path, result: &mut BTreeMap<String, String>) -> Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let p = entry.path();
            let relative = p.strip_prefix(root)?.to_string_lossy().replace('\\', "/");
            if relative == "manifest.json" {
                continue;
            }
            if entry.file_type()?.is_dir() {
                walk(root, &p, result)?;
            } else if entry.file_type()?.is_symlink() {
                result.insert(
                    relative,
                    format!("symlink:{}", fs::read_link(&p)?.to_string_lossy()),
                );
            } else {
                result.insert(relative, format!("{:x}", Sha256::digest(fs::read(p)?)));
            }
        }
        Ok(())
    }
    let mut result = BTreeMap::new();
    walk(root, root, &mut result)?;
    Ok(result)
}

pub fn verify(root: &Path, target: &str) -> Result<()> {
    let manifest: Value = serde_json::from_slice(&fs::read(root.join("manifest.json"))?)?;
    ensure!(
        manifest["schema"] == 1 && manifest["target"] == target,
        "Runtime manifest target mismatch"
    );
    ensure!(
        manifest["pythonVersion"]
            .as_str()
            .is_some_and(|v| v.starts_with("3.13.")),
        "Runtime requires Python 3.13"
    );
    let expected: BTreeMap<String, String> = serde_json::from_value(manifest["files"].clone())?;
    ensure!(
        !expected.is_empty() && hashes(root)? == expected,
        "Runtime payload changed; refresh the runtime cache"
    );
    let canonical=root.canonicalize()?;
    for (path, hash) in &expected {
        if hash.starts_with("symlink:") {
            let path=root.join(path);
            ensure!(!fs::read_link(&path)?.is_absolute() && path.canonicalize()?.starts_with(&canonical),
                "Runtime symlink must be relative and stay inside the bundle: {}",path.display());
        }
    }
    for path in manifest["commands"]
        .as_object()
        .context("Missing runtime commands")?
        .values()
    {
        let path = path.as_str().context("Invalid runtime command")?;
        ensure!(
            !Path::new(path).is_absolute()
                && !Path::new(path)
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir)),
            "Invalid runtime path"
        );
        ensure!(root.join(path).is_file(), "Runtime command missing: {path}");
    }
    Ok(())
}

#[cfg(test)]
pub fn test_bundle(root: &Path, target: &str) {
    fs::create_dir_all(root).unwrap();
    fs::write(root.join("python"), "fixture").unwrap();
    let files = hashes(root).unwrap();
    fs::write(root.join("manifest.json"),serde_json::to_vec(&json!({"schema":1,"target":target,"pythonVersion":"3.13.0","commands":{"python":"python"},"files":files})).unwrap()).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn targets_are_explicit_not_host_inferred() {
        assert_eq!(platform("x86_64-pc-windows-msvc").unwrap().0, "windows");
        assert_eq!(platform("aarch64-unknown-linux-gnu").unwrap().1, "aarch64");
        assert!(platform("aarch64-linux-android").is_err());
    }
    #[test]
    fn publishing_is_complete_and_rejects_tampered_cache_without_touching_previous_payload() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("cache");
        let destination = temp.path().join("dist/runtimes");
        test_bundle(&source, "x86_64-pc-windows-msvc");
        publish(&source, &destination, "x86_64-pc-windows-msvc").unwrap();
        fs::write(source.join("python"), "broken").unwrap();
        assert!(publish(&source, &destination, "x86_64-pc-windows-msvc").is_err());
        assert_eq!(
            fs::read_to_string(destination.join("python")).unwrap(),
            "fixture"
        );
        assert!(verify(&destination, "x86_64-unknown-linux-gnu").is_err());
    }
}
