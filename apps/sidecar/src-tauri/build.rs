use std::{env, fs, path::Path};
fn collect(root: &Path, path: &Path, entries: &mut Vec<String>) {
    if !path.exists() {
        return;
    }
    let mut children = fs::read_dir(path)
        .expect("read frontend assets")
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    children.sort();
    for path in children {
        if path.is_dir() {
            collect(root, &path, entries);
            continue;
        }
        let relative = path
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let mime = match path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("")
        {
            "html" => "text/html; charset=utf-8",
            "js" => "text/javascript; charset=utf-8",
            "css" => "text/css; charset=utf-8",
            "json" => "application/json",
            "svg" => "image/svg+xml",
            "png" => "image/png",
            "ico" => "image/x-icon",
            "woff" => "font/woff",
            "woff2" => "font/woff2",
            "ttf" => "font/ttf",
            _ => "application/octet-stream",
        };
        entries.push(format!(
            "WebAsset {{path:{relative:?},content_type:{mime:?},bytes:include_bytes!({:?})}}",
            path.canonicalize().unwrap()
        ));
    }
}
fn main() {
    println!("cargo:rustc-env=DOLORES_BUILD_TARGET={}", env::var("TARGET").unwrap());
    let root = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("../dist");
    println!("cargo:rerun-if-changed={}", root.display());
    let mut entries = Vec::new();
    collect(&root, &root, &mut entries);
    // Release builds always run the frontend build through Tauri's beforeBuildCommand.
    if entries.is_empty() && env::var("PROFILE").unwrap() == "release" {
        panic!("Build Sidecar frontend before compiling release assets");
    }
    fs::write(
        Path::new(&env::var("OUT_DIR").unwrap()).join("web_assets.rs"),
        format!(
            "static WEB_ASSETS: &[WebAsset] = &[{}];",
            entries.join(",\n")
        ),
    )
    .unwrap();
    embed_browser();
    tauri_build::build();
}

fn embed_browser() {
    let target = env::var("TARGET").unwrap();
    let profile = env::var("PROFILE").unwrap();
    let root = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap())
        .join("../../../dist/browser-mcp")
        .join(&target)
        .join(&profile);
    let mut packages = Vec::new();
    let mut binary = "&[]".to_owned();
    if !target.contains("android") && !target.contains("ios") {
        let host = root.join(if target.contains("windows") {
            "dolores-browser-mcp.exe"
        } else {
            "dolores-browser-mcp"
        });
        let identity = root.join("identity.json");
        for path in [&host, &identity] {
            println!("cargo:rerun-if-changed={}", path.display());
            assert!(
                path.is_file(),
                "Missing browser assets {}. Run cargo xtask browser --target {target}{} before compiling Sidecar, or use cargo xtask build.",
                path.display(),
                if profile == "debug" { " --debug" } else { "" }
            );
        }
        binary = format!("include_bytes!({:?})", host.canonicalize().unwrap());
        let identities: serde_json::Value =
            serde_json::from_slice(&fs::read(identity).unwrap()).unwrap();
        for browser in ["chrome", "edge", "firefox"] {
            let filename = format!(
                "dolores-browser-{browser}.{}",
                if browser == "firefox" { "zip" } else { "crx" }
            );
            let archive = root.join(&filename);
            println!("cargo:rerun-if-changed={}", archive.display());
            assert!(
                archive.is_file(),
                "Missing browser package {}",
                archive.display()
            );
            let id = identities[browser].as_str().expect("browser identity");
            packages.push(format!("BrowserPackage {{ browser: {browser:?}, id: {id:?}, filename: {filename:?}, bytes: include_bytes!({:?}) }}", archive.canonicalize().unwrap()));
        }
    }
    fs::write(Path::new(&env::var("OUT_DIR").unwrap()).join("browser_assets.rs"),
        format!("static NATIVE_HOST_BYTES: &[u8] = {binary};\nstatic BROWSER_PACKAGES: &[BrowserPackage] = &[{}];", packages.join(",\n"))).unwrap();
}
