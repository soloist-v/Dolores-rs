//! Keep binary image content out of JSON/text tool output. The conversation
//! codec persists this image in the session's managed files and Rig sends it
//! as actual image input on the next model request.
use super::*;
use base64::Engine;
use dolores_browser::{SCREENSHOT_MAX_BYTES, SCREENSHOT_MAX_PIXELS};
use rig_core::message::{ImageDetail, ImageMediaType, ToolResultContent};

pub(super) async fn output(
    mut value: Value,
    destination: Option<PathBuf>,
) -> Result<ToolOutput, ToolError> {
    let invalid = || ToolError::other("The browser host returned an invalid PNG screenshot");
    if value["mimeType"] != "image/png" {
        return Err(invalid());
    }
    let data = value
        .as_object_mut()
        .and_then(|value| value.remove("data"))
        .and_then(|data| data.as_str().map(str::to_owned))
        .ok_or_else(invalid)?;
    if data.len() > SCREENSHOT_MAX_BYTES.div_ceil(3) * 4 {
        return Err(ToolError::other("Screenshot PNG exceeds 8 MiB"));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&data)
        .map_err(|_| invalid())?;
    if bytes.len() > SCREENSHOT_MAX_BYTES
        || bytes.len() < 33
        || &bytes[..8] != b"\x89PNG\r\n\x1a\n"
        || bytes[8..12] != 13_u32.to_be_bytes()
        || &bytes[12..16] != b"IHDR"
    {
        return Err(invalid());
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
    if width == 0
        || height == 0
        || u64::from(width) * u64::from(height) > SCREENSHOT_MAX_PIXELS
        || value["width"].as_u64() != Some(u64::from(width))
        || value["height"].as_u64() != Some(u64::from(height))
    {
        return Err(invalid());
    }
    value["file_id"] = serde_json::json!(blake3::hash(&bytes).to_hex().as_str());
    if let Some(destination) = destination {
        let path = tokio::task::spawn_blocking(move || -> anyhow::Result<PathBuf> {
            use anyhow::Context;
            use std::io::Write;
            let parent = destination
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| std::path::Path::new("."));
            std::fs::create_dir_all(parent).with_context(|| {
                format!("Cannot create screenshot directory {}", parent.display())
            })?;
            let mut file = tempfile::NamedTempFile::new_in(parent)?;
            file.write_all(&bytes)?;
            file.as_file().sync_all()?;
            file.persist(&destination)
                .with_context(|| format!("Cannot save screenshot to {}", destination.display()))?;
            Ok(crate::tools::core::normalize_windows_verbatim_path(
                std::fs::canonicalize(destination)?,
            ))
        })
        .await
        .map_err(|error| ToolError::other(format!("Screenshot save worker failed: {error}")))??;
        value["path"] = serde_json::json!(path);
    }
    Ok(ToolOutput::Content(vec![
        ToolResultContent::json(value),
        ToolResultContent::image_base64(data, Some(ImageMediaType::PNG), Some(ImageDetail::Auto)),
    ]))
}
