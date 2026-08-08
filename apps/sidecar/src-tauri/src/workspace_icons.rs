use anyhow::{Context, anyhow, bail};
use base64::Engine;
use dolores_core::utils::paths::current_exe_dir;
use image::{DynamicImage, GenericImageView, ImageFormat, RgbaImage, imageops::FilterType};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use std::io::Cursor;
use std::path::{Path, PathBuf};

const ICON_SIZE: u32 = 32;
const MAX_SOURCE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_SOURCE_DIMENSION: u32 = 4096;
const MAX_STORED_ICON_BYTES: u64 = 256 * 1024;
const CUSTOM_ICON_PREFIX: &str = "custom:";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcquireWorkspaceIconRequest {
    source: String,
    value: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceIconCatalogEntry {
    value: String,
    label: String,
    data_url: String,
}

#[derive(Debug, Deserialize, Serialize)]
struct WorkspaceIconMetadata {
    label: String,
}

#[tauri::command]
pub async fn list_workspace_opener_icons() -> Result<Vec<WorkspaceIconCatalogEntry>, String> {
    tauri::async_runtime::spawn_blocking(list_workspace_opener_icons_sync)
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn acquire_workspace_opener_icon(
    request: AcquireWorkspaceIconRequest,
) -> Result<WorkspaceIconCatalogEntry, String> {
    tauri::async_runtime::spawn_blocking(move || acquire_workspace_opener_icon_sync(request))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

fn acquire_workspace_opener_icon_sync(
    request: AcquireWorkspaceIconRequest,
) -> anyhow::Result<WorkspaceIconCatalogEntry> {
    let value = request.value.trim();
    if value.is_empty() {
        bail!("Choose an icon file or configure a command first");
    }
    let path = match request.source.as_str() {
        "command" => resolve_command_path(value)?,
        "file" => resolve_configured_path(value)?,
        _ => bail!("Unsupported workspace icon source: {}", request.source),
    };
    let label = path
        .file_stem()
        .and_then(OsStr::to_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("Imported icon")
        .to_string();
    let png = icon_png_from_path(&path)?;
    persist_icon(&png, &label)
}

fn list_workspace_opener_icons_sync() -> anyhow::Result<Vec<WorkspaceIconCatalogEntry>> {
    let root = workspace_icon_root()?;
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Ok(Vec::new());
    };
    let mut icons = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(OsStr::to_str) != Some("png") {
            continue;
        }
        let Some(hash) = path.file_stem().and_then(OsStr::to_str) else {
            continue;
        };
        if hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            continue;
        }
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.file_type().is_symlink()
            || !metadata.is_file()
            || metadata.len() > MAX_STORED_ICON_BYTES
        {
            continue;
        }
        let Ok(data) = std::fs::read(&path) else {
            continue;
        };
        let label = read_icon_label(&root, hash).unwrap_or_else(|| "Imported icon".to_string());
        icons.push(catalog_entry(hash, label, &data));
    }
    icons.sort_by(|left, right| {
        left.label
            .to_ascii_lowercase()
            .cmp(&right.label.to_ascii_lowercase())
            .then_with(|| left.value.cmp(&right.value))
    });
    Ok(icons)
}

fn persist_icon(png: &[u8], label: &str) -> anyhow::Result<WorkspaceIconCatalogEntry> {
    let hash = Sha256::digest(png)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let root = workspace_icon_root()?;
    std::fs::create_dir_all(&root)
        .with_context(|| format!("failed to create icon directory: {}", root.display()))?;
    let png_path = root.join(format!("{hash}.png"));
    if !png_path.exists() {
        std::fs::write(&png_path, png)
            .with_context(|| format!("failed to save icon: {}", png_path.display()))?;
    }
    let metadata_path = root.join(format!("{hash}.json"));
    let mut stored_label = read_icon_label(&root, &hash).unwrap_or_else(|| label.to_string());
    if !metadata_path.exists() {
        let metadata = serde_json::to_vec_pretty(&WorkspaceIconMetadata {
            label: stored_label.clone(),
        })?;
        std::fs::write(&metadata_path, metadata).with_context(|| {
            format!("failed to save icon metadata: {}", metadata_path.display())
        })?;
    }
    if stored_label.trim().is_empty() {
        stored_label = "Imported icon".to_string();
    }
    Ok(catalog_entry(&hash, stored_label, png))
}

fn catalog_entry(hash: &str, label: String, png: &[u8]) -> WorkspaceIconCatalogEntry {
    WorkspaceIconCatalogEntry {
        value: format!("{CUSTOM_ICON_PREFIX}{hash}"),
        label,
        data_url: format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(png)
        ),
    }
}

fn read_icon_label(root: &Path, hash: &str) -> Option<String> {
    let metadata = std::fs::read(root.join(format!("{hash}.json"))).ok()?;
    let metadata: WorkspaceIconMetadata = serde_json::from_slice(&metadata).ok()?;
    let label = metadata.label.trim();
    (!label.is_empty()).then(|| label.to_string())
}

fn workspace_icon_root() -> anyhow::Result<PathBuf> {
    Ok(current_exe_dir()?
        .join("desktop-assets")
        .join("workspace-opener-icons"))
}

fn resolve_command_path(value: &str) -> anyhow::Result<PathBuf> {
    let value = unquote(value.trim());
    if Path::new(value).components().count() > 1 {
        let configured = resolve_configured_path(value)?;
        if let Some(path) = command_path_candidates(&configured)
            .into_iter()
            .find(|candidate| candidate.is_file())
        {
            return Ok(path);
        }
        bail!("Command executable was not found: {value}");
    }

    let path_environment = std::env::var_os("PATH");
    let search_dirs = std::iter::once(current_exe_dir()?).chain(
        path_environment
            .as_deref()
            .map(std::env::split_paths)
            .into_iter()
            .flatten(),
    );
    for directory in search_dirs {
        for candidate in command_path_candidates(&directory.join(value)) {
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    bail!("Command executable was not found: {value}")
}

fn command_path_candidates(path: &Path) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    #[cfg(windows)]
    if path.extension().is_none() {
        let extensions = std::env::var_os("PATHEXT")
            .and_then(|value| value.into_string().ok())
            .unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".to_string());
        candidates.extend(
            extensions
                .split(';')
                .map(str::trim)
                .filter(|extension| !extension.is_empty())
                .map(|extension| {
                    let mut candidate = path.as_os_str().to_os_string();
                    candidate.push(extension);
                    PathBuf::from(candidate)
                }),
        );
    }
    candidates.push(path.to_path_buf());
    candidates
}

fn resolve_configured_path(value: &str) -> anyhow::Result<PathBuf> {
    let value = unquote(value.trim());
    if let Some(rest) = value.strip_prefix("${exe_dir}") {
        let rest = rest.trim_start_matches(['/', '\\']);
        return Ok(current_exe_dir()?.join(rest));
    }
    let path = PathBuf::from(value);
    if path.is_absolute() {
        Ok(path)
    } else {
        Ok(current_exe_dir()?.join(path))
    }
}

fn unquote(value: &str) -> &str {
    if value.len() >= 2
        && ((value.starts_with('"') && value.ends_with('"'))
            || (value.starts_with('\'') && value.ends_with('\'')))
    {
        &value[1..value.len() - 1]
    } else {
        value
    }
}

fn icon_png_from_path(path: &Path) -> anyhow::Result<Vec<u8>> {
    if !path.is_file() {
        bail!("Icon source was not found: {}", path.display());
    }
    let extension = path
        .extension()
        .and_then(OsStr::to_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(extension.as_str(), "exe" | "dll") {
        return executable_icon_png(path);
    }
    image_icon_png(path).or_else(|image_error| {
        executable_icon_png(path).with_context(|| {
            format!(
                "{} could not be decoded as an image ({image_error})",
                path.display()
            )
        })
    })
}

fn image_icon_png(path: &Path) -> anyhow::Result<Vec<u8>> {
    let metadata = std::fs::metadata(path)?;
    if metadata.len() > MAX_SOURCE_BYTES {
        bail!("Icon files must be 8 MiB or smaller");
    }
    let data = std::fs::read(path)?;
    let image = image::load_from_memory(&data).context("Icon image could not be decoded")?;
    let (width, height) = image.dimensions();
    if width > MAX_SOURCE_DIMENSION || height > MAX_SOURCE_DIMENSION {
        bail!("Icon images must be at most 4096 by 4096 pixels");
    }
    normalized_icon_png(image)
}

fn normalized_icon_png(image: DynamicImage) -> anyhow::Result<Vec<u8>> {
    let resized = image
        .resize(ICON_SIZE, ICON_SIZE, FilterType::Lanczos3)
        .to_rgba8();
    let mut canvas = RgbaImage::new(ICON_SIZE, ICON_SIZE);
    let x = (ICON_SIZE - resized.width()) / 2;
    let y = (ICON_SIZE - resized.height()) / 2;
    image::imageops::overlay(&mut canvas, &resized, i64::from(x), i64::from(y));
    let mut output = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(canvas).write_to(&mut output, ImageFormat::Png)?;
    Ok(output.into_inner())
}

#[cfg(not(windows))]
fn executable_icon_png(path: &Path) -> anyhow::Result<Vec<u8>> {
    Err(anyhow!(
        "Application icon extraction is not supported on this platform: {}",
        path.display()
    ))
}

#[cfg(windows)]
fn executable_icon_png(path: &Path) -> anyhow::Result<Vec<u8>> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
        DeleteDC, DeleteObject, SelectObject,
    };
    use windows::Win32::UI::Shell::ExtractIconExW;
    use windows::Win32::UI::WindowsAndMessaging::{DI_NORMAL, DestroyIcon, DrawIconEx, HICON};
    use windows::core::PCWSTR;

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut icon = HICON::default();
    let extracted = unsafe { ExtractIconExW(PCWSTR(wide.as_ptr()), 0, Some(&mut icon), None, 1) };
    if extracted == 0 || icon.is_invalid() {
        bail!("No application icon was found in {}", path.display());
    }

    let result = (|| -> anyhow::Result<Vec<u8>> {
        let dc = unsafe { CreateCompatibleDC(None) };
        if dc.is_invalid() {
            bail!("Failed to create an icon drawing context");
        }
        let mut info = BITMAPINFO::default();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = ICON_SIZE as i32;
        info.bmiHeader.biHeight = -(ICON_SIZE as i32);
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB.0;
        let mut bits = std::ptr::null_mut();
        let bitmap = match unsafe {
            CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
        } {
            Ok(bitmap) => bitmap,
            Err(error) => {
                let _ = unsafe { DeleteDC(dc).ok() };
                return Err(error.into());
            }
        };
        if bitmap.is_invalid() || bits.is_null() {
            unsafe {
                let _ = DeleteObject(bitmap.into()).ok();
                let _ = DeleteDC(dc).ok();
            }
            bail!("Failed to allocate an icon bitmap");
        }
        let previous = unsafe { SelectObject(dc, bitmap.into()) };
        let draw_result = unsafe {
            DrawIconEx(
                dc,
                0,
                0,
                icon,
                ICON_SIZE as i32,
                ICON_SIZE as i32,
                0,
                None,
                DI_NORMAL,
            )
        };
        let bgra = unsafe {
            std::slice::from_raw_parts(bits.cast::<u8>(), (ICON_SIZE * ICON_SIZE * 4) as usize)
        };
        let mut rgba = bgra.to_vec();
        for pixel in rgba.chunks_exact_mut(4) {
            pixel.swap(0, 2);
            let alpha = pixel[3];
            if alpha > 0 && alpha < u8::MAX {
                for channel in &mut pixel[..3] {
                    *channel = ((u16::from(*channel) * 255) / u16::from(alpha)).min(255) as u8;
                }
            }
        }
        unsafe {
            SelectObject(dc, previous);
            let _ = DeleteObject(bitmap.into()).ok();
            let _ = DeleteDC(dc).ok();
        }
        draw_result?;
        let image = RgbaImage::from_raw(ICON_SIZE, ICON_SIZE, rgba)
            .ok_or_else(|| anyhow!("Failed to build the extracted icon image"))?;
        normalized_icon_png(DynamicImage::ImageRgba8(image))
    })();
    unsafe { DestroyIcon(icon)? };
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    #[test]
    fn normalizes_images_to_a_square_png() {
        let image =
            DynamicImage::ImageRgba8(RgbaImage::from_pixel(64, 32, Rgba([10, 20, 30, 255])));
        let png = normalized_icon_png(image).unwrap();
        let decoded = image::load_from_memory_with_format(&png, ImageFormat::Png).unwrap();
        assert_eq!(decoded.dimensions(), (ICON_SIZE, ICON_SIZE));
    }

    #[test]
    fn strips_matching_path_quotes() {
        assert_eq!(
            unquote("\"C:\\Program Files\\app.exe\""),
            "C:\\Program Files\\app.exe"
        );
        assert_eq!(unquote("app.exe"), "app.exe");
    }

    #[cfg(windows)]
    #[test]
    fn command_candidates_prefer_pathext_files_over_extensionless_files() {
        let candidates = command_path_candidates(Path::new("D:\\Programs\\zed\\bin\\zed"));
        let executable = candidates
            .iter()
            .position(|path| {
                path.extension()
                    .and_then(OsStr::to_str)
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
            })
            .expect("Windows PATHEXT should include .EXE");
        let extensionless = candidates
            .iter()
            .position(|path| path.extension().is_none())
            .expect("the extensionless fallback should remain available");

        assert!(executable < extensionless);
    }

    #[cfg(windows)]
    #[test]
    fn extracts_a_windows_system_application_icon() {
        let system_root = std::env::var_os("SystemRoot").expect("SystemRoot must be available");
        let command = PathBuf::from(system_root).join("System32").join("cmd.exe");

        let png = executable_icon_png(&command).expect("cmd.exe must expose an application icon");
        let decoded = image::load_from_memory_with_format(&png, ImageFormat::Png).unwrap();

        assert_eq!(decoded.dimensions(), (ICON_SIZE, ICON_SIZE));
        assert!(decoded.to_rgba8().pixels().any(|pixel| pixel[3] > 0));
    }
}
