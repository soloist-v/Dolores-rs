//! Resolve the client `proc/` directory under the effective working directory.

use pfs_common::config::ClientConfig;
use std::path::Path;

/// Absolute canonical path string sent to the server as `proc_base`.
pub fn proc_base_absolute(cwd: &Path, config: &Option<ClientConfig>) -> anyhow::Result<String> {
    let rel = config
        .as_ref()
        .map(|c| c.proc_dir.as_str())
        .unwrap_or("./proc");
    let p = cwd.join(rel);
    std::fs::create_dir_all(&p)?;
    let abs = p.canonicalize().unwrap_or(p);
    let abs = normalize_windows_verbatim(abs);
    Ok(abs.to_string_lossy().into_owned())
}

#[cfg(windows)]
fn normalize_windows_verbatim(path: std::path::PathBuf) -> std::path::PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        std::path::PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        std::path::PathBuf::from(rest)
    } else {
        path
    }
}

#[cfg(not(windows))]
fn normalize_windows_verbatim(path: std::path::PathBuf) -> std::path::PathBuf {
    path
}
