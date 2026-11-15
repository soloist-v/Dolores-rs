use super::{paths::relative_path, *};
use anyhow::{Result, bail};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub fn platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
}

pub fn validate(root: &Path) -> Result<InstallerManifest> {
    if std::fs::metadata(root.join("manifest.yaml"))?.len() > 128 * 1024 {
        bail!("Installer manifest is too large")
    }
    let bytes = std::fs::read(root.join("manifest.yaml"))?;
    if bytes.len() > 128 * 1024 {
        bail!("Installer manifest is too large")
    }
    let manifest: InstallerManifest = serde_yaml::from_slice(&bytes)?;
    if manifest.protocol != 1
        || !identifier(&manifest.id)
        || !identifier(&manifest.version)
        || manifest.name.trim().is_empty()
    {
        bail!("Invalid installer protocol, id, version or name")
    }
    if manifest.outputs.is_empty() || manifest.outputs.len() > 32 {
        bail!("An installer must declare between 1 and 32 outputs")
    }
    if manifest.platforms.is_empty() {
        bail!("Declare supported OS-architecture platforms")
    }
    let mut names = BTreeSet::new();
    for (key, input) in &manifest.inputs {
        if !identifier(key) || !names.insert(key.to_uppercase().replace(['.', '-'], "_")) {
            bail!("Invalid or conflicting input name: {key}")
        }
        if matches!(input.kind, InputKind::Choice) && input.choices.is_empty() {
            bail!("Choice inputs require choices")
        }
        if matches!(input.kind, InputKind::StringList)
            && let Some(default) = &input.default
        {
            parse_string_list(default)?;
        }
    }
    for path in [&manifest.scripts.install, &manifest.scripts.verify]
        .into_iter()
        .chain(manifest.resources.iter())
        .chain(manifest.icon.iter())
    {
        let file = root.join(relative_path(path)?);
        if !file.is_file() {
            bail!("Declared installer file is missing: {path}")
        }
    }
    if let Some(icon) = &manifest.icon {
        if std::fs::metadata(root.join(icon))?.len() > 2 * 1024 * 1024 {
            bail!("Installer icon is too large")
        }
        if !matches!(
            Path::new(icon).extension().and_then(|s| s.to_str()),
            Some("png" | "jpg" | "webp")
        ) {
            bail!("Installer icons must be PNG, JPEG or WebP")
        }
    }
    Ok(manifest)
}

pub fn tree_digest(root: &Path) -> Result<String> {
    fn walk(
        root: &Path,
        dir: &Path,
        entries: &mut BTreeMap<String, std::path::PathBuf>,
    ) -> Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            if entry.file_type()?.is_symlink() {
                bail!("Installer packages cannot contain links")
            }
            if entry.file_type()?.is_dir() {
                walk(root, &entry.path(), entries)?;
            } else if entry.file_type()?.is_file() {
                entries.insert(
                    entry
                        .path()
                        .strip_prefix(root)?
                        .to_string_lossy()
                        .replace('\\', "/"),
                    entry.path(),
                );
            } else {
                bail!("Installer packages cannot contain special files")
            }
        }
        Ok(())
    }
    let mut entries = BTreeMap::new();
    walk(root, root, &mut entries)?;
    let mut hash = blake3::Hasher::new();
    use std::io::Read;
    let mut buffer = [0; 16384];
    for (name, path) in entries {
        hash.update(&(name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        hash.update(&std::fs::metadata(&path)?.len().to_le_bytes());
        let mut file = std::fs::File::open(path)?;
        loop {
            let count = file.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            hash.update(&buffer[..count]);
        }
    }
    Ok(hash.finalize().to_hex().to_string())
}

pub fn plan(
    package: InstallerPackage,
    values: BTreeMap<String, String>,
    paths: &PortablePaths,
) -> Result<InstallPlan> {
    let manifest = &package.manifest;
    if !manifest.platforms.contains(&platform()) {
        bail!("Installer does not support host {}", platform())
    }
    if values.keys().any(|key| !manifest.inputs.contains_key(key)) {
        bail!("Unknown installer input")
    }
    let mut inputs = BTreeMap::new();
    for (name, input) in &manifest.inputs {
        let value = values
            .get(name)
            .or(input.default.as_ref())
            .ok_or_else(|| anyhow::anyhow!("Input {name} is required"))?;
        if value.trim().is_empty() || value.len() > 8192 || value.contains('\0') {
            bail!("Invalid input {name}")
        }
        let value = match input.kind {
            InputKind::Directory => paths.identity(value)?,
            InputKind::Choice if !input.choices.contains(value) => {
                bail!("Invalid choice for {name}")
            }
            InputKind::StringList => {
                let items = parse_string_list(value)?;
                serde_json::to_string(&items)?
            }
            _ => value.clone(),
        };
        inputs.insert(name.clone(), value);
    }
    for program in &manifest.requires {
        if program != "dolores" && !command_exists(program) {
            bail!("Required host command is unavailable: {program}")
        }
    }
    let mut outputs = manifest.outputs.clone();
    let mut keys = BTreeSet::new();
    let mut identities = BTreeSet::new();
    for output in &mut outputs {
        output.key = render(&output.key, &inputs, paths)?;
        match &mut output.target {
            ResourceTarget::Environment { root, .. } => *root = render(root, &inputs, paths)?,
            ResourceTarget::BrowserExtension {
                browser,
                profile,
                extension_id,
            } => {
                *browser = render(browser, &inputs, paths)?;
                *profile = render(profile, &inputs, paths)?;
                *extension_id = render(extension_id, &inputs, paths)?;
            }
        }
        normalize_target(&mut output.target, paths)?;
        if output.key.trim().is_empty()
            || output.key.len() > 16384
            || !keys.insert(output.key.clone())
            || !identities.insert(identity(&output.target, paths)?)
        {
            bail!("Invalid or duplicate output key or resource identity")
        }
    }
    let now = chrono::Utc::now().timestamp();
    Ok(InstallPlan {
        id: uuid::Uuid::now_v7().to_string(),
        package,
        inputs,
        outputs,
        created_at: now,
        expires_at: now + 3600,
    })
}

fn render(value: &str, inputs: &BTreeMap<String, String>, paths: &PortablePaths) -> Result<String> {
    let mut result = String::new();
    let mut remaining = value;
    while let Some(start) = remaining.find("${") {
        result.push_str(&remaining[..start]);
        let template = &remaining[start + 2..];
        let end = template
            .find('}')
            .ok_or_else(|| anyhow::anyhow!("Unclosed installer template"))?;
        let name = &template[..end];
        let value = match name {
            "host.os" => std::env::consts::OS.to_owned(),
            "host.arch" => std::env::consts::ARCH.to_owned(),
            "exe_dir" => paths.exe_dir.to_string_lossy().into_owned(),
            _ => inputs
                .get(name.strip_prefix("input.").unwrap_or(""))
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("Unknown installer template: {name}"))?,
        };
        // Input values remain literal, even when they themselves contain ${...}.
        result.push_str(&value);
        remaining = &template[end + 1..];
    }
    result.push_str(remaining);
    Ok(result)
}

pub fn normalize_target(target: &mut ResourceTarget, paths: &PortablePaths) -> Result<()> {
    match target {
        ResourceTarget::Environment { root, .. } => *root = paths.identity(root)?,
        ResourceTarget::BrowserExtension {
            browser,
            profile,
            extension_id,
        } => {
            if !matches!(browser.as_str(), "chrome" | "edge" | "firefox")
                || extension_id.is_empty()
                || extension_id.len() > 256
            {
                bail!("Invalid browser extension identity")
            }
            *profile = paths.identity(profile)?;
        }
    }
    Ok(())
}

pub fn identity(target: &ResourceTarget, paths: &PortablePaths) -> Result<String> {
    let mut target = target.clone();
    normalize_target(&mut target, paths)?;
    match &mut target {
        ResourceTarget::Environment { root, .. } => *root = paths.store(Path::new(root)),
        ResourceTarget::BrowserExtension { profile, .. } => {
            *profile = paths.store(Path::new(profile))
        }
    }
    Ok(serde_json::to_string(&target)?)
}

fn command_exists(program: &str) -> bool {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).any(|path| {
        path.join(program).is_file()
            || cfg!(windows) && path.join(format!("{program}.exe")).is_file()
    })
}

/// Lists are transported as JSON, never split or evaluated as shell source.
pub(super) fn parse_string_list(source: &str) -> Result<Vec<String>> {
    let items: Vec<String> = serde_json::from_str(source)?;
    anyhow::ensure!(items.len() <= 64, "At most 64 list items are allowed");
    for item in &items {
        anyhow::ensure!(
            !item.trim().is_empty()
                && item == item.trim()
                && !item.contains(['\0', '\n', '\r'])
                && item.len() <= 2048,
            "Invalid list item"
        );
    }
    Ok(items)
}
