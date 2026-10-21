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
    tauri_build::build();
}
