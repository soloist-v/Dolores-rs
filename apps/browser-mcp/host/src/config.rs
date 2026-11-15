use anyhow::{Context, Result, ensure};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    net::SocketAddr,
    path::{Path, PathBuf},
};

pub fn default_data_dir() -> PathBuf {
    if let Some(path) = std::env::var_os("DOLORES_BROWSER_DATA_DIR") {
        return PathBuf::from(path);
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or(home)
            .join("Dolores/browser-mcp")
    } else if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Dolores/browser-mcp")
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"))
            .join("dolores/browser-mcp")
    }
}

pub fn native_data_dir() -> PathBuf {
    let config = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|parent| parent.join("host-config.json")));
    config
        .and_then(|path| std::fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|value| value["dataDir"].as_str().map(PathBuf::from))
        .unwrap_or_else(default_data_dir)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Discovery {
    pub protocol: u32,
    pub http_url: String,
    pub ws_url: String,
    pub token: String,
    pub pid: u32,
}

impl Discovery {
    pub fn read(directory: &Path) -> Result<Self> {
        let info: Self = serde_json::from_slice(&std::fs::read(directory.join("runtime.json"))?)?;
        ensure!(
            info.protocol == dolores_browser::PROTOCOL_VERSION && info.token.len() >= 32,
            "Invalid bridge discovery record"
        );
        for endpoint in [&info.http_url, &info.ws_url] {
            validate_loopback_url(endpoint)?;
        }
        Ok(info)
    }
}

pub fn validate_loopback_url(value: &str) -> Result<()> {
    let url = reqwest::Url::parse(value).context("Invalid local browser endpoint")?;
    let host = url.host_str().unwrap_or("").trim_matches(['[', ']']);
    let local = host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback());
    ensure!(
        local
            && matches!(url.scheme(), "ws" | "http")
            && url.username().is_empty()
            && url.password().is_none(),
        "Browser endpoints must use loopback HTTP/WS without URL credentials"
    );
    Ok(())
}

pub struct RuntimeLease {
    _lock: File,
    directory: PathBuf,
}
impl RuntimeLease {
    pub fn acquire(directory: &Path, address: SocketAddr) -> Result<Self> {
        ensure!(
            address.ip().is_loopback(),
            "The local browser bridge must bind a loopback address"
        );
        std::fs::create_dir_all(directory)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))?;
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("bridge.lock"))?;
        lock.try_lock_exclusive().context("A browser bridge already owns this data directory; connect to its HTTP MCP endpoint or use a different --data-dir")?;
        Ok(Self {
            _lock: lock,
            directory: directory.into(),
        })
    }
    pub fn publish(&self, discovery: &Discovery) -> Result<()> {
        write_json(&self.directory.join("runtime.json"), discovery)
    }
}
impl Drop for RuntimeLease {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.directory.join("runtime.json"));
    }
}

pub fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let parent = path.parent().context("File requires a parent directory")?;
    std::fs::create_dir_all(parent)?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer_pretty(temporary.as_file_mut(), value)?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remote_and_credentialled_endpoints_are_rejected() {
        for endpoint in [
            "ws://example.com/session",
            "ws://127.0.0.1.example.com/session",
            "ws://user@localhost/session",
            "file:///tmp/remote",
        ] {
            assert!(validate_loopback_url(endpoint).is_err());
        }
        for endpoint in [
            "ws://127.0.0.1:9222/session",
            "ws://[::1]:9222/session",
            "http://localhost:1234",
        ] {
            assert!(validate_loopback_url(endpoint).is_ok());
        }
    }
}
