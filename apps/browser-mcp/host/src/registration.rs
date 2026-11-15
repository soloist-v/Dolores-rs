use crate::config::write_json;
use anyhow::{Context, Result, bail, ensure};
use dolores_browser::NATIVE_HOST_NAME;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub fn validate_extension_id(browser: &str, id: &str) -> Result<()> {
    match browser {
        "chrome" | "edge" => ensure!(
            id.len() == 32 && id.bytes().all(|ch| (b'a'..=b'p').contains(&ch)),
            "Chromium extension ID must be 32 characters in a..p"
        ),
        "firefox" => ensure!(
            !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control),
            "Invalid Firefox extension ID"
        ),
        _ => bail!("Browser must be chrome, edge or firefox"),
    }
    Ok(())
}

pub fn register_host(
    browser: &str,
    extension_id: &str,
    binary: &Path,
    directory: &Path,
    manifest_dir: Option<&Path>,
) -> Result<PathBuf> {
    validate_extension_id(browser, extension_id)?;
    let binary =
        std::fs::canonicalize(binary).context("Browser native host executable does not exist")?;
    let directory = std::path::absolute(directory)?;
    let manifest = native_manifest(browser, extension_id, &binary);
    let destination = manifest_dir
        .map(PathBuf::from)
        .unwrap_or_else(|| default_manifest_dir(browser, &directory));
    let path = destination.join(format!("{NATIVE_HOST_NAME}.json"));
    write_json(
        &binary.parent().unwrap().join("host-config.json"),
        &json!({"dataDir":directory}),
    )?;
    write_json(&path, &manifest)?;
    #[cfg(target_os = "linux")]
    if manifest_dir.is_none() {
        if let Some(home) = std::env::var_os("HOME") {
            for destination in additional_linux_manifest_dirs(browser, Path::new(&home)) {
                // Register only installed variants; do not create other browser profiles.
                if destination.parent().is_some_and(Path::is_dir) {
                    write_json(
                        &destination.join(format!("{NATIVE_HOST_NAME}.json")),
                        &manifest,
                    )?;
                }
            }
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let vendor = match browser {
            "chrome" => "Google\\Chrome",
            "edge" => "Microsoft\\Edge",
            _ => "Mozilla",
        };
        let key = format!("HKCU\\Software\\{vendor}\\NativeMessagingHosts\\{NATIVE_HOST_NAME}");
        let status = std::process::Command::new("reg.exe")
            .args(["ADD", &key, "/ve", "/t", "REG_SZ", "/d"])
            .arg(&path)
            .arg("/f")
            .creation_flags(0x08000000)
            .status()?;
        ensure!(
            status.success(),
            "Native messaging registry registration failed"
        );
    }
    Ok(path)
}

fn native_manifest(browser: &str, extension_id: &str, binary: &Path) -> Value {
    let mut manifest = json!({"name":NATIVE_HOST_NAME,"description":"Dolores Browser MCP native bridge","path":binary,"type":"stdio"});
    if browser == "firefox" {
        manifest["allowed_extensions"] = json!([extension_id]);
    } else {
        manifest["allowed_origins"] = json!([format!("chrome-extension://{extension_id}/")]);
    }
    manifest
}

fn default_manifest_dir(browser: &str, data: &Path) -> PathBuf {
    if cfg!(windows) {
        return data.join("native-manifests").join(browser);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| data.into());
    if cfg!(target_os = "macos") {
        return home
            .join("Library/Application Support")
            .join(match browser {
                "chrome" => "Google/Chrome/NativeMessagingHosts",
                "edge" => "Microsoft Edge/NativeMessagingHosts",
                _ => "Mozilla/NativeMessagingHosts",
            });
    }
    if browser == "firefox" {
        return home.join(".mozilla/native-messaging-hosts");
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"))
        .join(if browser == "edge" {
            "microsoft-edge"
        } else {
            "google-chrome"
        })
        .join("NativeMessagingHosts")
}

#[cfg(target_os = "linux")]
fn additional_linux_manifest_dirs(browser: &str, home: &Path) -> Vec<PathBuf> {
    let paths: &[&str] = match browser {
        "chrome" => &[
            ".config/chromium/NativeMessagingHosts",
            ".config/google-chrome-beta/NativeMessagingHosts",
            ".var/app/com.google.Chrome/config/google-chrome/NativeMessagingHosts",
            ".var/app/org.chromium.Chromium/config/chromium/NativeMessagingHosts",
        ],
        "edge" => &[".var/app/com.microsoft.Edge/config/microsoft-edge/NativeMessagingHosts"],
        _ => &[".var/app/org.mozilla.firefox/.mozilla/native-messaging-hosts"],
    };
    paths.iter().map(|path| home.join(path)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registration_limits_allowed_extensions_and_keeps_absolute_paths() {
        let value = native_manifest(
            "chrome",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            Path::new("/host with spaces"),
        );
        assert_eq!(
            value["allowed_origins"],
            json!(["chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/"])
        );
        assert_eq!(value["path"], "/host with spaces");
        assert!(value.get("allowed_extensions").is_none());
        assert!(validate_extension_id("edge", "../invalid").is_err());
        let value = native_manifest("firefox", "browser-mcp@dolores.app", Path::new("/host"));
        assert_eq!(
            value["allowed_extensions"],
            json!(["browser-mcp@dolores.app"])
        );
        assert!(value.get("allowed_origins").is_none());
    }
}
