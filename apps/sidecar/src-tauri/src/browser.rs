//! Prepare the shared native bridge once. Extensions configure MCP clients directly.
use anyhow::{Context, Result};
use dolores_browser_mcp::{config::default_data_dir, registration::register_host};
use sha2::{Digest, Sha256};
use std::{fs, io::Write, path::Path};

struct BrowserPackage {
    browser: &'static str,
    id: &'static str,
    filename: &'static str,
    bytes: &'static [u8],
}
include!(concat!(env!("OUT_DIR"), "/browser_assets.rs"));

pub fn prepare() -> Result<()> {
    let root = std::path::absolute(default_data_dir())?;
    let version: String = Sha256::digest(NATIVE_HOST_BYTES)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    // Versioned binaries allow an upgrade while a browser or MCP client still
    // holds the previous executable open, including on Windows.
    let binary = root.join("native").join(version).join(if cfg!(windows) {
        "dolores-browser-mcp.exe"
    } else {
        "dolores-browser-mcp"
    });
    write_asset(&binary, NATIVE_HOST_BYTES, true)?;
    for package in BROWSER_PACKAGES {
        write_asset(
            &root.join("extensions").join(package.filename),
            package.bytes,
            false,
        )?;
        register_host(package.browser, package.id, &binary, &root, None)
            .with_context(|| format!("Register {} native bridge", package.browser))?;
    }
    Ok(())
}

fn write_asset(path: &Path, bytes: &[u8], executable: bool) -> Result<()> {
    if fs::read(path).is_ok_and(|existing| existing == bytes) {
        return Ok(());
    }
    let parent = path.parent().context("Asset has no parent directory")?;
    fs::create_dir_all(parent)?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temporary
            .as_file()
            .set_permissions(fs::Permissions::from_mode(if executable {
                0o700
            } else {
                0o600
            }))?;
    }
    #[cfg(not(unix))]
    let _ = executable;
    temporary
        .persist(path)
        .with_context(|| format!("Prepare {}", path.display()))?;
    Ok(())
}
